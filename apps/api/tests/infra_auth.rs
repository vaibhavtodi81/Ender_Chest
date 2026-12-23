mod common;

use axum::{
    Router,
    http::{Request, StatusCode},
    middleware,
    routing::post,
};
use newtonbotics_api::{
    auth::{
        csrf::csrf_guard,
        password::{hash_password, verify_password},
        tokens::generate_opaque_token,
    },
    mailer::{EmailMessage, Mailer, RecordingMailer},
};
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test]
async fn redis_session_revocation_rate_limit_and_argon2_work() {
    let app = common::spawn_test_app().await;
    let uid = Uuid::new_v4();
    let (_, h1) = generate_opaque_token();
    let (_, h2) = generate_opaque_token();
    let (_, h3) = generate_opaque_token();
    app.redis.put_user_session(&h1, uid, 3600).await.unwrap();
    app.redis.put_user_session(&h2, uid, 3600).await.unwrap();
    app.redis.put_user_session(&h3, uid, 3600).await.unwrap();
    app.redis.delete_user_session(&h3, uid).await.unwrap();
    assert_eq!(app.redis.get_user_session(&h3).await.unwrap(), None);
    assert_eq!(app.redis.get_user_session(&h1).await.unwrap(), Some(uid));
    app.redis.revoke_all_user_sessions(uid).await.unwrap();
    assert_eq!(app.redis.get_user_session(&h1).await.unwrap(), None);
    assert_eq!(app.redis.get_user_session(&h2).await.unwrap(), None);

    for _ in 0..10 {
        app.redis
            .check_rate_limit("login", "a@b.com", 10, 900)
            .await
            .unwrap();
    }
    let blocked = app
        .redis
        .check_rate_limit("login", "a@b.com", 10, 900)
        .await;
    assert_eq!(blocked.unwrap_err().code, "RATE_LIMITED");

    let hash = hash_password("correct horse battery staple").unwrap();
    assert!(verify_password("correct horse battery staple", &hash));
    assert!(!verify_password("wrong password", &hash));
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn single_use_ephemeral_and_cache_keys_work() {
    let app = common::spawn_test_app().await;
    app.redis
        .put_ephemeral_json("oauth:one", &serde_json::json!({"state":"x"}), 300)
        .await
        .unwrap();
    let first: Option<serde_json::Value> =
        app.redis.take_ephemeral_json("oauth:one").await.unwrap();
    let second: Option<serde_json::Value> =
        app.redis.take_ephemeral_json("oauth:one").await.unwrap();
    assert_eq!(first, Some(serde_json::json!({"state":"x"})));
    assert_eq!(second, None);

    app.redis
        .cache_set("catalog", &serde_json::json!({"components": 3}), Some(30))
        .await
        .unwrap();
    let cached: Option<serde_json::Value> = app.redis.cache_get("catalog").await.unwrap();
    assert_eq!(cached, Some(serde_json::json!({"components": 3})));
    app.redis.cache_del("catalog").await.unwrap();
    let missing: Option<serde_json::Value> = app.redis.cache_get("catalog").await.unwrap();
    assert_eq!(missing, None);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn recording_mailer_records_messages_for_integration_tests() {
    let mailer = RecordingMailer::default();
    mailer
        .send(EmailMessage {
            from: None,
            to: "member@example.test".into(),
            subject: "Verify your account".into(),
            text: "Open the link".into(),
            html: "<p>Open the link</p>".into(),
        })
        .await
        .unwrap();
    let messages = mailer.messages().await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].to, "member@example.test");
}

#[tokio::test]
async fn csrf_guard_requires_header_only_for_cookie_authenticated_mutations() {
    let app = Router::new()
        .route("/mutate", post(|| async { StatusCode::NO_CONTENT }))
        .layer(middleware::from_fn(csrf_guard));
    let blocked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mutate")
                .header("cookie", "nb_session=secret")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);

    let accepted = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mutate")
                .header("cookie", "nb_session=secret")
                .header("x-requested-with", "fetch")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn active_sessions_can_be_listed_and_remotely_revoked_by_device() {
    let app = common::spawn_test_app().await;
    let email = "sessions@nst.rishihood.edu.in";
    let user_id = Uuid::new_v4();
    let password_hash =
        newtonbotics_api::auth::password::hash_password("long password 123").unwrap();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, password_hash) \
         VALUES ($1, $2, true, 'Session User', 'MEMBER', 'ACTIVE', $3)",
    )
    .bind(user_id)
    .bind(email)
    .bind(password_hash)
    .execute(&app.pool)
    .await
    .unwrap();

    let login_mac = app
        .post_with_headers(
            "/api/auth/login",
            serde_json::json!({ "email": email, "password": "long password 123" }),
            &[(
                "user-agent",
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/120.0.0.0 Safari/537.36",
            )],
        )
        .await;
    assert_eq!(login_mac.status(), StatusCode::OK);
    let cookie_mac = login_mac.cookie("nb_session");

    let login_phone = app
        .post_with_headers(
            "/api/auth/login",
            serde_json::json!({ "email": email, "password": "long password 123" }),
            &[(
                "user-agent",
                "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 Safari/604.1",
            )],
        )
        .await;
    assert_eq!(login_phone.status(), StatusCode::OK);
    let cookie_phone = login_phone.cookie("nb_session");

    let list = app.get_with_cookie("/api/auth/sessions", &cookie_mac).await;
    assert_eq!(list.status(), StatusCode::OK);
    assert_eq!(list.header("cache-control"), Some("no-store"));
    let sessions = list.json()["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let current = sessions.iter().find(|s| s["current"] == true).unwrap();
    let other = sessions.iter().find(|s| s["current"] == false).unwrap();
    assert_eq!(current["device"], "Chrome on macOS");
    assert_eq!(other["device"], "Safari on iOS");

    let other_id = other["id"].as_str().unwrap();
    let revoked = app
        .delete_with_cookie(&format!("/api/auth/sessions/{other_id}"), &cookie_mac)
        .await;
    assert_eq!(revoked.status(), StatusCode::OK);
    assert_eq!(revoked.json()["revokedCurrent"], false);
    assert_eq!(
        app.get_with_cookie("/api/auth/me", &cookie_phone)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get_with_cookie("/api/auth/me", &cookie_mac)
            .await
            .status(),
        StatusCode::OK
    );

    let login_linux = app
        .post_with_headers(
            "/api/auth/login",
            serde_json::json!({ "email": email, "password": "long password 123" }),
            &[(
                "user-agent",
                "Mozilla/5.0 (X11; Linux x86_64) Firefox/122.0",
            )],
        )
        .await;
    let cookie_linux = login_linux.cookie("nb_session");
    let revoke_others = app
        .post_with_cookie(
            "/api/auth/sessions/revoke-others",
            serde_json::json!({}),
            Some(&cookie_mac),
        )
        .await;
    assert_eq!(revoke_others.status(), StatusCode::OK);
    assert_eq!(revoke_others.json()["revokedCount"], 1);
    assert_eq!(
        app.get_with_cookie("/api/auth/me", &cookie_linux)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get_with_cookie("/api/auth/me", &cookie_mac)
            .await
            .status(),
        StatusCode::OK
    );

    app.cleanup().await.unwrap();
}
