mod common;

use serde_json::json;

const PASSWORD: &str = "correct horse battery staple";

async fn register(app: &common::TestApp, email: &str, password: &str) {
    let response = app
        .post(
            "/api/auth/register",
            json!({ "email": email, "password": password }),
        )
        .await;
    assert_eq!(response.status(), 201);
}

#[tokio::test]
async fn pending_signup_keeps_the_password_bound_to_each_verification_link() {
    let app = common::spawn_test_app().await;
    register(&app, "pending@nst.rishihood.edu.in", PASSWORD).await;
    let first_token = app.last_email_token("/verify-email?token=").await;
    // A third party re-registers the same pending address with their own password.
    register(
        &app,
        "pending@nst.rishihood.edu.in",
        "attacker chosen password",
    )
    .await;

    let without_password = app
        .post("/api/auth/verify-email", json!({ "token": first_token }))
        .await;
    assert_eq!(without_password.status(), 400);
    assert_eq!(
        without_password.json()["error"]["code"],
        "PASSWORD_REQUIRED"
    );
    let wrong_password = app
        .post(
            "/api/auth/verify-email",
            json!({ "token": first_token, "password": "attacker chosen password" }),
        )
        .await;
    assert_eq!(wrong_password.status(), 401);

    let verified = app
        .post(
            "/api/auth/verify-email",
            json!({ "token": first_token, "password": PASSWORD }),
        )
        .await;
    assert_eq!(verified.status(), 200);
    let attacker_login = app
        .login_user_with_password("pending@nst.rishihood.edu.in", "attacker chosen password")
        .await;
    assert_eq!(attacker_login.status(), 401);
    let owner_login = app
        .login_user_with_password("pending@nst.rishihood.edu.in", PASSWORD)
        .await;
    assert_eq!(owner_login.status(), 200);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn unverified_account_has_no_usable_password_before_verification() {
    let app = common::spawn_test_app().await;
    register(&app, "early@nst.rishihood.edu.in", PASSWORD).await;
    let stored: Option<String> = sqlx::query_scalar(
        "SELECT password_hash FROM user_accounts WHERE email = 'early@nst.rishihood.edu.in'",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(stored.is_none());
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn login_is_limited_per_client_ip_across_different_emails() {
    let app = common::spawn_test_app().await;
    for attempt in 0..60 {
        let response = app
            .login_user_with_password(
                &format!("spray{attempt}@nst.rishihood.edu.in"),
                "wrong password",
            )
            .await;
        assert_eq!(response.status(), 401, "attempt {attempt}");
    }
    let blocked = app
        .login_user_with_password("spray-last@nst.rishihood.edu.in", "wrong password")
        .await;
    assert_eq!(blocked.status(), 429);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn forwarded_for_is_ignored_unless_the_proxy_is_trusted() {
    let app = common::spawn_test_app().await;
    for attempt in 0..10 {
        let forged = format!("10.0.0.{attempt}");
        let response = app
            .post_with_headers(
                "/api/auth/login",
                json!({ "email": "target@nst.rishihood.edu.in", "password": "wrong password" }),
                &[("x-forwarded-for", forged.as_str())],
            )
            .await;
        assert_eq!(response.status(), 401);
    }
    let eleventh = app
        .post_with_headers(
            "/api/auth/login",
            json!({ "email": "target@nst.rishihood.edu.in", "password": "wrong password" }),
            &[("x-forwarded-for", "10.9.9.9")],
        )
        .await;
    assert_eq!(eleventh.status(), 429);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn trusted_proxy_header_separates_clients_so_one_cannot_lock_out_another() {
    let app = common::spawn_test_app_with_config("test", |config| {
        config.trust_proxy_headers = true;
    })
    .await;
    for _ in 0..10 {
        let response = app
            .post_with_headers(
                "/api/auth/login",
                json!({ "email": "victim@nst.rishihood.edu.in", "password": "wrong password" }),
                &[("x-forwarded-for", "198.51.100.7")],
            )
            .await;
        assert_eq!(response.status(), 401);
    }
    let attacker_blocked = app
        .post_with_headers(
            "/api/auth/login",
            json!({ "email": "victim@nst.rishihood.edu.in", "password": "wrong password" }),
            &[("x-forwarded-for", "198.51.100.7")],
        )
        .await;
    assert_eq!(attacker_blocked.status(), 429);
    let other_client = app
        .post_with_headers(
            "/api/auth/login",
            json!({ "email": "victim@nst.rishihood.edu.in", "password": "wrong password" }),
            // A client-forged left-hand entry must not matter; the proxy appends the real peer.
            &[("x-forwarded-for", "198.51.100.7, 203.0.113.20")],
        )
        .await;
    assert_eq!(other_client.status(), 401);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn google_callback_requires_the_browser_that_started_the_flow() {
    let app = common::spawn_test_app().await;
    app.stub_google_user("sub-1", "oauth@nst.rishihood.edu.in", true, "Olive")
        .await;
    let start = app.get("/api/auth/google/start").await;
    let location = start.location();
    let state = url::Url::parse(&location)
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == "state")
        .map(|(_, value)| value.to_string())
        .unwrap();
    let binding = start.cookie("nb_oauth_state");
    let callback = format!("/api/auth/google/callback?code=test-code&state={state}");

    // Failures bounce back to the login page; they must never establish a session.
    let without_cookie = app.get(&callback).await;
    assert_eq!(without_cookie.status(), 302);
    assert!(
        without_cookie
            .location()
            .ends_with("/login?oauthError=INVALID_TOKEN")
    );
    let wrong_cookie = app
        .get_with_cookie(&callback, "nb_oauth_state=not-the-binding")
        .await;
    assert_eq!(wrong_cookie.status(), 302);
    assert!(
        wrong_cookie
            .location()
            .ends_with("/login?oauthError=INVALID_TOKEN")
    );

    let bound = app.get_with_cookie(&callback, &binding).await;
    assert_eq!(bound.status(), 302);
    assert!(bound.cookie("nb_session").starts_with("nb_session="));
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn smtp_outage_does_not_fail_requests_that_already_committed() {
    let app = common::spawn_test_app_with_failing_mailer().await;
    let registered = app
        .post(
            "/api/auth/register",
            json!({ "email": "down@nst.rishihood.edu.in", "password": PASSWORD }),
        )
        .await;
    assert_eq!(registered.status(), 201);
    let forgot = app
        .post(
            "/api/auth/forgot-password",
            json!({ "email": "down@nst.rishihood.edu.in" }),
        )
        .await;
    assert_eq!(forgot.status(), 200);

    let admin = app.login_seeded_admin().await;
    let invited = app
        .post_with_cookie(
            "/api/admin/users",
            json!({ "email": "invitee@nst.rishihood.edu.in", "name": "Invitee", "role": "MEMBER" }),
            Some(&admin),
        )
        .await;
    assert_eq!(invited.status(), 201);
    assert_eq!(invited.json()["emailSent"], false);
    app.cleanup().await.unwrap();
}
