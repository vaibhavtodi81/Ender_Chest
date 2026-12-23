mod common;

use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn allowed_signup_addresses_receive_email_verification_links() {
    let app = common::spawn_test_app().await;

    for email in [
        "student@nst.rishihood.edu.in",
        "student@robotics.rishihood.edu.in",
        "student@lab.robotics.rishihood.edu.in",
    ] {
        let registered = app
            .post(
                "/api/auth/register",
                json!({ "email": email, "password": "correct horse battery staple" }),
            )
            .await;
        assert_eq!(registered.status(), StatusCode::CREATED, "{email}");

        let token = app
            .last_email_token_for(email, "/verify-email?token=")
            .await;
        assert!(!token.is_empty(), "verification email for {email}");
    }

    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn public_signup_rejects_base_domain_and_lookalike_domains() {
    let app = common::spawn_test_app().await;

    for email in [
        "student@rishihood.edu.in",
        "student@notrishihood.edu.in",
        "student@rishihood.edu.in.attacker.com",
        "student@gmail.com",
    ] {
        let response = app
            .post(
                "/api/auth/register",
                json!({ "email": email, "password": "correct horse battery staple" }),
            )
            .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{email}");
        assert_eq!(response.json()["error"]["code"], "EMAIL_DOMAIN_NOT_ALLOWED");
    }

    assert!(app.mailer.messages().await.is_empty());
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn magic_link_and_google_signup_reject_unapproved_domains() {
    let app = common::spawn_test_app().await;

    let magic = app
        .post(
            "/api/auth/magic-link",
            json!({ "email": "new.user@gmail.com" }),
        )
        .await;
    assert_eq!(magic.status(), StatusCode::FORBIDDEN);
    assert_eq!(magic.json()["error"]["code"], "EMAIL_DOMAIN_NOT_ALLOWED");

    app.stub_google_user("outside-sub", "new.google@gmail.com", true, "New User")
        .await;
    let google = app.complete_google_oauth().await;
    assert_eq!(google.status(), StatusCode::FOUND);
    assert!(
        google
            .location()
            .ends_with("/login?oauthError=EMAIL_DOMAIN_NOT_ALLOWED")
    );

    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn admin_invites_reject_unapproved_domains() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let invited = app
        .post_with_cookie(
            "/api/admin/users",
            json!({ "email": "new.user@gmail.com", "name": "New User", "role": "MEMBER" }),
            Some(&admin),
        )
        .await;
    assert_eq!(invited.status(), StatusCode::FORBIDDEN);
    assert_eq!(invited.json()["error"]["code"], "EMAIL_DOMAIN_NOT_ALLOWED");
    assert!(app.mailer.messages().await.is_empty());
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn invite_redemption_rejects_legacy_unapproved_domains() {
    let app = common::spawn_test_app().await;
    let user_id = uuid::Uuid::new_v4();
    let (token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
         VALUES ($1, 'legacy@gmail.com', false, 'Legacy Invite', 'USER', 'INVITED')",
    )
    .bind(user_id)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at) \
         VALUES ($1, 'INVITE', 'legacy@gmail.com', $2, $3, now() + interval '15 minutes')",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(user_id)
    .bind(token_hash)
    .execute(&app.pool)
    .await
    .unwrap();

    let response = app
        .post(
            "/api/auth/invite/redeem",
            json!({ "token": token, "newPassword": "correct horse battery staple" }),
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.json()["error"]["code"], "EMAIL_DOMAIN_NOT_ALLOWED");
    let account_status: String =
        sqlx::query_scalar("SELECT account_status::text FROM user_accounts WHERE id = $1")
            .bind(user_id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(account_status, "INVITED");

    app.cleanup().await.unwrap();
}
