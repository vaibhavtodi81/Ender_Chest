mod common;

use axum::http::StatusCode;

#[tokio::test]
async fn member_crud_works() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let created = app
        .post_with_cookie(
            "/api/admin/members",
            serde_json::json!({
                "name": "Maya Rao",
                "studentId": " NB-30 ",
                "email": " Maya@Club.edu "
            }),
            Some(&admin),
        )
        .await;
    assert_eq!(created.status(), StatusCode::CREATED);
    assert_eq!(created.json()["studentId"], "NB-30");
    assert_eq!(created.json()["email"], "maya@club.edu");
    let member_id = created.json()["id"].as_str().unwrap();

    let duplicate = app
        .post_with_cookie(
            "/api/admin/members",
            serde_json::json!({ "name": "Another Maya", "studentId": "NB-30", "email": "other@club.edu" }),
            Some(&admin),
        )
        .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);

    let detail = app
        .get_with_cookie(&format!("/api/admin/members/{member_id}"), &admin)
        .await;
    assert_eq!(detail.status(), StatusCode::OK);
    assert_eq!(detail.json()["member"]["name"], "Maya Rao");
    assert!(detail.json().get("cards").is_none());

    let patched = app
        .patch_with_cookie(
            &format!("/api/admin/members/{member_id}"),
            &admin,
            serde_json::json!({ "name": "Maya R." }),
        )
        .await;
    assert_eq!(patched.status(), StatusCode::OK);
    assert_eq!(patched.json()["name"], "Maya R.");
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn deactivation_waits_for_open_loans_and_pending_locked_returns_then_revokes_access() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let member = app
        .seed_member("Maya", "NB-31", Some("maya31@club.edu"))
        .await;
    let account_id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, 'maya31@club.edu', true, 'Maya', 'MEMBER', 'ACTIVE', $2)",
    )
    .bind(account_id)
    .bind(member)
    .execute(&app.pool)
    .await
    .expect("member login fixture is inserted");
    let (session_token, session_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&session_hash, account_id, 3600)
        .await
        .expect("member session is stored");
    let user_cookie = format!("nb_session={session_token}");

    let category = app.seed_category("Motors").await;
    let open_component = app
        .seed_component(category, "BLDC", "RETURNABLE", "OPEN", 1, None)
        .await;
    let open_checkout = app.seed_checkout(member).await;
    let open_item = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(open_item)
    .bind(open_checkout)
    .bind(open_component)
    .execute(&app.pool)
    .await
    .expect("open loan line is inserted");
    let deactivate_path = format!("/api/admin/members/{member}/deactivate");
    assert_eq!(
        app.post_with_cookie(&deactivate_path, serde_json::json!({}), Some(&admin))
            .await
            .status(),
        StatusCode::CONFLICT
    );

    let locked_component = app
        .seed_component(category, "Camera", "RETURNABLE", "LOCKED", 1, None)
        .await;
    let locked_checkout = app.seed_checkout(member).await;
    let locked_item = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(locked_item)
    .bind(locked_checkout)
    .bind(locked_component)
    .execute(&app.pool)
    .await
    .expect("locked loan line is inserted");
    let pending_return = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO return_entries (id, reference, checkout_item_id, working_quantity, submitted_by_actor) VALUES ($1, 'RET-LOCKED-1', $2, 1, 'MEMBER')",
    )
    .bind(pending_return)
    .bind(locked_item)
    .execute(&app.pool)
    .await
    .expect("pending locked return is inserted");
    sqlx::query("UPDATE checkouts SET status = 'CLOSED', closed_at = now() WHERE id = $1")
        .bind(open_checkout)
        .execute(&app.pool)
        .await
        .expect("open loan checkout is closed");
    sqlx::query("UPDATE checkout_items SET returned_working_quantity = 1 WHERE id = $1")
        .bind(open_item)
        .execute(&app.pool)
        .await
        .expect("open loan is settled");
    assert_eq!(
        app.post_with_cookie(&deactivate_path, serde_json::json!({}), Some(&admin))
            .await
            .status(),
        StatusCode::CONFLICT
    );

    sqlx::query("UPDATE return_entries SET status = 'REJECTED', decided_at = now() WHERE id = $1")
        .bind(pending_return)
        .execute(&app.pool)
        .await
        .expect("pending return is settled");
    sqlx::query("UPDATE checkouts SET status = 'CLOSED', closed_at = now() WHERE id = $1")
        .bind(locked_checkout)
        .execute(&app.pool)
        .await
        .expect("locked checkout is closed");
    sqlx::query("UPDATE checkout_items SET returned_working_quantity = 1 WHERE id = $1")
        .bind(locked_item)
        .execute(&app.pool)
        .await
        .expect("locked loan is settled");
    let request_id = uuid::Uuid::new_v4();
    sqlx::query("INSERT INTO requests (id, reference, member_id) VALUES ($1, 'REQ-DEACT-1', $2)")
        .bind(request_id)
        .bind(member)
        .execute(&app.pool)
        .await
        .expect("pending request is inserted");
    sqlx::query(
        "INSERT INTO request_items (id, request_id, component_id, quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(request_id)
    .bind(locked_component)
    .execute(&app.pool)
    .await
    .expect("pending locked request line is inserted");

    let deactivated = app
        .post_with_cookie(&deactivate_path, serde_json::json!({}), Some(&admin))
        .await;
    assert_eq!(deactivated.status(), StatusCode::OK);
    assert_eq!(
        app.get_with_cookie("/api/auth/me", &user_cookie)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let member_status: String =
        sqlx::query_scalar("SELECT status::text FROM members WHERE id = $1")
            .bind(member)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    let account_status: String =
        sqlx::query_scalar("SELECT account_status::text FROM user_accounts WHERE id = $1")
            .bind(account_id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    let request_status: String =
        sqlx::query_scalar("SELECT status::text FROM requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(member_status, "INACTIVE");
    assert_eq!(account_status, "DISABLED");
    assert_eq!(request_status, "CANCELLED");
    assert!(
        app.redis
            .get_user_session(&session_hash)
            .await
            .unwrap()
            .is_none()
    );
    app.cleanup().await.expect("test schema is removed");
}
