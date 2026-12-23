mod common;

use serde_json::json;

#[tokio::test]
async fn onboarding_reject_resubmit_and_approve_as_new_member() {
    let app = common::spawn_test_app().await;
    app.seed_member(
        "Existing member",
        "TYPO-1",
        Some("existing@nst.rishihood.edu.in"),
    )
    .await;
    let mut user_cookie = app
        .oauth_login_new_user("new-sub", "new@nst.rishihood.edu.in", "New User")
        .await;
    let blocked = app
        .post_with_cookie(
            "/api/auth/change-password",
            json!({ "newPassword": "first password 123" }),
            Some(&user_cookie),
        )
        .await;
    assert_eq!(blocked.status(), 403);

    let submitted = app
        .post_with_cookie(
            "/api/onboarding",
            json!({ "name": "New User", "studentId": "TYPO-1" }),
            Some(&user_cookie),
        )
        .await;
    assert_eq!(submitted.status(), 200, "{:?}", submitted.json());
    assert_eq!(submitted.json()["accountStatus"], "PENDING_APPROVAL");
    app.post_with_cookie("/api/auth/logout", json!({}), Some(&user_cookie))
        .await;
    app.stub_google_user("new-sub", "new@nst.rishihood.edu.in", true, "New User")
        .await;
    let returning_user = app.complete_google_oauth().await;
    assert_eq!(returning_user.status(), 302);
    assert_eq!(returning_user.location(), "/pending");
    user_cookie = returning_user.cookie("nb_session");
    assert_eq!(
        app.get_with_cookie("/api/auth/me", &user_cookie)
            .await
            .json()["user"]["accountStatus"],
        "PENDING_APPROVAL"
    );
    let admin_cookie = app.login_seeded_admin().await;
    let signups = app
        .get_with_cookie("/api/admin/signups?status=PENDING_APPROVAL", &admin_cookie)
        .await;
    assert_eq!(signups.status(), 200);
    let signup = &signups.json()["signups"][0];
    assert_eq!(signup["conflictingMember"]["studentId"], "TYPO-1");
    let user_id = signup["id"].as_str().unwrap();

    let rejected = app
        .post_with_cookie(
            &format!("/api/admin/signups/{user_id}/reject"),
            json!({ "reason": "Wrong student ID" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(rejected.status(), 200, "{:?}", rejected.json());
    let me = app.get_with_cookie("/api/auth/me", &user_cookie).await;
    assert_eq!(me.json()["user"]["accountStatus"], "REJECTED");
    assert_eq!(me.json()["user"]["rejectionReason"], "Wrong student ID");

    let resubmitted = app
        .post_with_cookie(
            "/api/onboarding",
            json!({ "name": "New User", "studentId": "NB-55" }),
            Some(&user_cookie),
        )
        .await;
    assert_eq!(resubmitted.status(), 200);
    assert_eq!(resubmitted.json()["accountStatus"], "PENDING_APPROVAL");
    let resubmitted_me = app.get_with_cookie("/api/auth/me", &user_cookie).await;
    assert_eq!(resubmitted_me.json()["user"]["pendingStudentId"], "NB-55");
    assert_eq!(
        resubmitted_me.json()["user"]["rejectionReason"],
        serde_json::Value::Null
    );
    let approved = app
        .post_with_cookie(
            &format!("/api/admin/signups/{user_id}/approve"),
            json!({ "mode": "create_new" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(approved.status(), 200, "{:?}", approved.json());
    assert_eq!(approved.json()["accountStatus"], "ACTIVE");
    assert!(approved.json()["memberId"].is_string());
    let active = app.get_with_cookie("/api/auth/me", &user_cookie).await;
    assert_eq!(active.json()["user"]["accountStatus"], "ACTIVE");
    assert_eq!(active.json()["member"]["studentId"], "NB-55");
    assert_eq!(
        app.get_with_cookie("/api/admin/signups?status=PENDING_APPROVAL", &user_cookie)
            .await
            .status(),
        403
    );

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action IN ('SIGNUP_APPROVED', 'SIGNUP_REJECTED')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 2);
    assert_eq!(app.mailer.messages().await.len(), 1);
    let newly_active = app
        .post_with_cookie(
            "/api/auth/change-password",
            json!({ "newPassword": "first password 123" }),
            Some(&user_cookie),
        )
        .await;
    assert_eq!(newly_active.status(), 200);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn approval_routes_require_admin_and_never_implicitly_link_conflicting_members() {
    let app = common::spawn_test_app().await;
    let user_cookie = app
        .oauth_login_new_user("new-sub-2", "another@nst.rishihood.edu.in", "Another User")
        .await;
    let non_admin_list = app
        .get_with_cookie("/api/admin/signups?status=PENDING_APPROVAL", &user_cookie)
        .await;
    assert_eq!(non_admin_list.status(), 403);
    let onboarding = app
        .post_with_cookie(
            "/api/onboarding",
            json!({ "name": "Another User", "studentId": "NB-56" }),
            Some(&user_cookie),
        )
        .await;
    assert_eq!(onboarding.status(), 200);
    let account_member_id: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT member_id FROM user_accounts WHERE email = 'another@nst.rishihood.edu.in'",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(account_member_id, None);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn linking_requires_admin_choice_matching_active_unlinked_member() {
    let app = common::spawn_test_app().await;
    let member_id = app.seed_member("Desk-enrolled member", "NB-57", None).await;
    let user_cookie = app
        .oauth_login_new_user(
            "new-sub-3",
            "desk-member@nst.rishihood.edu.in",
            "Desk member",
        )
        .await;
    let submitted = app
        .post_with_cookie(
            "/api/onboarding",
            json!({ "name": "Desk member", "studentId": "NB-57" }),
            Some(&user_cookie),
        )
        .await;
    assert_eq!(submitted.status(), 200);
    let admin_cookie = app.login_seeded_admin().await;
    let signup_id: String = sqlx::query_scalar(
        "SELECT id::text FROM user_accounts WHERE email = 'desk-member@nst.rishihood.edu.in'",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let implicit_create = app
        .post_with_cookie(
            &format!("/api/admin/signups/{signup_id}/approve"),
            json!({ "mode": "create_new" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(implicit_create.status(), 409);
    let linked = app
        .post_with_cookie(
            &format!("/api/admin/signups/{signup_id}/approve"),
            json!({ "mode": "link_existing", "existingMemberId": member_id }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(linked.status(), 200, "{:?}", linked.json());
    let member_email: Option<String> =
        sqlx::query_scalar("SELECT email FROM members WHERE id = $1")
            .bind(member_id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(
        member_email.as_deref(),
        Some("desk-member@nst.rishihood.edu.in")
    );
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn approving_google_oauth_signup_skips_confirmation_email() {
    let app = common::spawn_test_app().await;
    let user_id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, google_sub, name, role, account_status, pending_name, pending_student_id) \
         VALUES ($1, 'google-user@nst.rishihood.edu.in', true, 'google-sub-123', 'Google User', 'MEMBER', 'PENDING_APPROVAL', 'Google User', '2026G001')",
    )
    .bind(user_id)
    .execute(&app.pool)
    .await
    .unwrap();

    let admin_cookie = app.login_seeded_admin().await;
    let approved = app
        .post_with_cookie(
            &format!("/api/admin/signups/{user_id}/approve"),
            json!({ "mode": "create_new" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(approved.status(), 200, "{:?}", approved.json());
    assert_eq!(approved.json()["accountStatus"], "ACTIVE");
    assert_eq!(approved.json()["emailSent"], false);
    assert!(app.mailer.messages().await.is_empty());
    app.cleanup().await.unwrap();
}
