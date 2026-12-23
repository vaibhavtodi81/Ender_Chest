mod common;

use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn device_authorization_and_kiosk_endpoints_are_removed() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Dev Sam", "NB-DEV", None).await;
    let admin = app.login_seeded_admin().await;

    assert_eq!(
        app.get("/api/kiosk/status").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get_with_cookie("/api/admin/kiosk-devices", &admin)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post_with_cookie(
            "/api/admin/kiosk-devices",
            json!({ "label": "Lab PC" }),
            Some(&admin),
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post(
            "/api/kiosk/identify",
            json!({ "identifier": "04AABBCC", "mode": "card" }),
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post(
            "/api/kiosk/simulate-tap",
            json!({ "identifier": "04AABBCC" }),
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post("/api/kiosk/session/end", json!({})).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.post_with_cookie(
            &format!("/api/admin/members/{member}/cards"),
            json!({ "identifier": "04AABBCC" }),
            Some(&admin),
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn signed_in_member_can_checkout_from_any_browser_without_device_cookie() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Sam", "NB-40", Some("sam@club.edu")).await;
    let category = app.seed_category("Sensors").await;
    let component = app.seed_component_with_stock(category, "IMU", 2).await;

    let user_id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, 'sam@club.edu', true, 'Sam', 'MEMBER', 'ACTIVE', $2)",
    )
    .bind(user_id)
    .bind(member)
    .execute(&app.pool)
    .await
    .unwrap();
    let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&token_hash, user_id, 3600)
        .await
        .unwrap();
    let member_cookie = format!("nb_session={raw_token}");

    let unauth = app
        .post(
            "/api/checkouts",
            json!({
                "lines": [{ "componentId": component, "quantity": 1 }],
                "idempotencyKey": "unauth-checkout",
            }),
        )
        .await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .post_with_cookie(
            "/api/checkouts",
            json!({
                "lines": [{ "componentId": component, "quantity": 1 }],
                "idempotencyKey": "any-browser-checkout",
            }),
            Some(&member_cookie),
        )
        .await;
    assert_eq!(ok.status(), StatusCode::CREATED, "{:?}", ok.json());
    app.cleanup().await.expect("test schema is removed");
}
