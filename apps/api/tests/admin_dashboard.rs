mod common;

use axum::http::StatusCode;

async fn invite(app: &common::TestApp, admin: &str, email: &str) -> (String, uuid::Uuid) {
    let created = app
        .post_with_cookie(
            "/api/admin/users",
            serde_json::json!({ "email": email, "name": "Invited User", "role": "MEMBER" }),
            Some(admin),
        )
        .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    (
        app.last_email_token_for(email, "/auth/invite?token=").await,
        created.json()["id"].as_str().unwrap().parse().unwrap(),
    )
}

#[tokio::test]
async fn overview_settings_and_invite_lifecycle_are_admin_controlled() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let category = app.seed_category("MCU").await;
    app.seed_component(category, "ESP32", "RETURNABLE", "OPEN", 5, None)
        .await;
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) VALUES ($1, 'signup@nst.rishihood.edu.in', true, 'Signup', 'MEMBER', 'PENDING_APPROVAL')",
    )
    .bind(uuid::Uuid::new_v4())
    .execute(&app.pool)
    .await
    .expect("pending signup fixture is inserted");

    let overview = app.get_with_cookie("/api/admin/overview", &admin).await;
    assert_eq!(overview.status(), StatusCode::OK);
    assert_eq!(overview.json()["lowStock"].as_array().unwrap().len(), 1);
    assert_eq!(overview.json()["pendingSignups"], 1);
    assert!(
        app.redis
            .cache_get::<serde_json::Value>("admin:overview")
            .await
            .unwrap()
            .is_some()
    );

    let settings = app.get_with_cookie("/api/admin/settings", &admin).await;
    assert_eq!(settings.status(), StatusCode::OK);
    assert_eq!(settings.json()["defaultLoanDays"], 14);
    assert_eq!(
        app.patch_with_cookie(
            "/api/admin/settings",
            &admin,
            serde_json::json!({ "defaultLoanDays": 21 }),
        )
        .await
        .json(),
        &serde_json::json!({ "defaultLoanDays": 21 })
    );
    let refreshed = app.get_with_cookie("/api/admin/overview", &admin).await;
    assert!(
        refreshed.json()["recentActivity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["action"] == "SETTINGS_UPDATED")
    );
    assert_eq!(
        app.patch_with_cookie(
            "/api/admin/settings",
            &admin,
            serde_json::json!({ "defaultLoanDays": 0 }),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    let created = app
        .post_with_cookie(
            "/api/admin/users",
            serde_json::json!({ "email": "core@nst.rishihood.edu.in", "name": "Core", "role": "MEMBER" }),
            Some(&admin),
        )
        .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let invited_user_id: uuid::Uuid = created.json()["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        app.login_user_with_password("core@nst.rishihood.edu.in", "unused")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let (session_token, session_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&session_hash, invited_user_id, 3600)
        .await
        .expect("invited account test session is stored");
    let invited_cookie = format!("nb_session={session_token}");
    let admin_access = app
        .get_with_cookie("/api/admin/users", &invited_cookie)
        .await;
    assert_eq!(admin_access.status(), StatusCode::FORBIDDEN);
    assert_eq!(admin_access.json()["error"]["code"], "ACCOUNT_PENDING");
    assert_eq!(
        app.post_with_cookie(
            "/api/auth/passkey/register/start",
            serde_json::json!({}),
            Some(&invited_cookie),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.post(
            "/api/auth/passkey/login/start",
            serde_json::json!({ "email": "core@nst.rishihood.edu.in" }),
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let invite_token = app
        .last_email_token_for("core@nst.rishihood.edu.in", "/auth/invite?token=")
        .await;

    app.stub_google_user("invited-google", "core@nst.rishihood.edu.in", true, "Core")
        .await;
    let google = app.complete_google_oauth().await;
    assert_eq!(google.status(), StatusCode::FOUND);
    assert!(
        google
            .location()
            .ends_with("/login?oauthError=ACCOUNT_PENDING")
    );

    app.post(
        "/api/auth/magic-link",
        serde_json::json!({ "email": "core@nst.rishihood.edu.in" }),
    )
    .await;
    let magic_token = app
        .last_email_token_for("core@nst.rishihood.edu.in", "/auth/magic?token=")
        .await;
    let magic_redeem = app
        .post(
            "/api/auth/magic-link/redeem",
            serde_json::json!({ "token": magic_token }),
        )
        .await;
    assert_eq!(magic_redeem.status(), StatusCode::FORBIDDEN);
    assert_eq!(magic_redeem.json()["error"]["code"], "ACCOUNT_PENDING");

    let redeemed = app
        .post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": invite_token, "newPassword": "long secure password 123" }),
        )
        .await;
    assert_eq!(redeemed.status(), StatusCode::OK);
    assert_eq!(redeemed.json()["user"]["accountStatus"], "ACTIVE");
    assert_eq!(redeemed.json()["user"]["role"], "MEMBER");
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": invite_token, "newPassword": "replay password 456" }),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn invite_resend_cancel_expiry_binding_and_rate_limit_are_enforced() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;

    let (old_token, resend_user) = invite(&app, &admin, "resend@nst.rishihood.edu.in").await;
    let resent = app
        .post_with_cookie(
            &format!("/api/admin/users/{resend_user}/invite/resend"),
            serde_json::json!({}),
            Some(&admin),
        )
        .await;
    assert_eq!(resent.status(), StatusCode::OK);
    let current_token = app
        .last_email_token_for("resend@nst.rishihood.edu.in", "/auth/invite?token=")
        .await;
    assert_ne!(old_token, current_token);
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": old_token, "newPassword": "password 12345" }),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": current_token, "newPassword": "password 12345" }),
        )
        .await
        .status(),
        StatusCode::OK
    );

    let (cancel_token, cancel_user) = invite(&app, &admin, "cancel@nst.rishihood.edu.in").await;
    assert_eq!(
        app.post_with_cookie(
            &format!("/api/admin/users/{cancel_user}/invite/cancel"),
            serde_json::json!({}),
            Some(&admin),
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": cancel_token, "newPassword": "password 12345" }),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    let (expired_token, expired_user) = invite(&app, &admin, "expired@nst.rishihood.edu.in").await;
    sqlx::query(
        "UPDATE auth_tokens SET expires_at = now() - interval '1 second' WHERE user_id = $1 AND purpose = 'INVITE' AND used_at IS NULL",
    )
    .bind(expired_user)
    .execute(&app.pool)
    .await
    .expect("invite token can be expired for test");
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": expired_token, "newPassword": "password 12345" }),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    let (mismatched_token, mismatched_user) =
        invite(&app, &admin, "bound@nst.rishihood.edu.in").await;
    sqlx::query(
        "UPDATE auth_tokens SET email = 'different@nst.rishihood.edu.in' WHERE user_id = $1 AND purpose = 'INVITE' AND used_at IS NULL",
    )
    .bind(mismatched_user)
    .execute(&app.pool)
    .await
    .expect("invite token email can be changed for test");
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": mismatched_token, "newPassword": "password 12345" }),
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    let mut last_status = StatusCode::OK;
    for _ in 0..11 {
        last_status = app
            .post(
                "/api/auth/invite/redeem",
                serde_json::json!({ "token": "same-invalid-token", "newPassword": "password 12345" }),
            )
            .await
            .status();
    }
    assert_eq!(last_status, StatusCode::TOO_MANY_REQUESTS);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn dashboard_and_user_controls_require_admin_and_log_test_email() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let user = app.login_user_with_role("MEMBER").await;
    for path in [
        "/api/admin/overview",
        "/api/admin/settings",
        "/api/admin/users",
    ] {
        assert_eq!(
            app.get_with_cookie(path, &user).await.status(),
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    assert_eq!(
        app.post_with_cookie(
            "/api/admin/test-email",
            serde_json::json!({ "to": "check@nst.rishihood.edu.in" }),
            Some(&user),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let sent = app
        .post_with_cookie(
            "/api/admin/test-email",
            serde_json::json!({ "to": "check@nst.rishihood.edu.in" }),
            Some(&admin),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    assert_eq!(
        app.mailer.messages().await.last().unwrap().to,
        "check@nst.rishihood.edu.in"
    );
    let action_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_logs WHERE action = 'TEST_EMAIL_SENT'")
            .fetch_one(&app.pool)
            .await
            .expect("test-email audit row can be read");
    assert_eq!(action_count, 1);

    let (token, user_id) = invite(&app, &admin, "role-change@nst.rishihood.edu.in").await;
    let role_update = app
        .patch_with_cookie(
            &format!("/api/admin/users/{user_id}"),
            &admin,
            serde_json::json!({ "role": "ADMIN" }),
        )
        .await;
    assert_eq!(role_update.status(), StatusCode::OK);
    assert_eq!(role_update.json()["role"], "ADMIN");
    assert_eq!(
        app.post(
            "/api/auth/invite/redeem",
            serde_json::json!({ "token": token, "newPassword": "secure password 123" }),
        )
        .await
        .json()["user"]["role"],
        "ADMIN"
    );
    let login = app.post(
        "/api/auth/login",
        serde_json::json!({ "email": "role-change@nst.rishihood.edu.in", "password": "secure password 123" }),
    ).await;
    assert_eq!(login.status(), StatusCode::OK);
    assert_eq!(login.json()["user"]["role"], "ADMIN");
    app.cleanup().await.expect("test schema is removed");
}
