#![allow(dead_code)] // Shared fixture helpers are used by different integration-test binaries.

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request},
};
use http_body_util::BodyExt;
use newtonbotics_api::{
    AppState,
    auth::{
        oauth::{GoogleOAuthClient, GoogleUserInfo},
        passkey::build_webauthn,
    },
    build_router,
    cache::RedisStore,
    config::Config,
    mailer::RecordingMailer,
};
use redis::Client;
use serde_json::Value;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{str::FromStr, sync::Arc};
use tokio::sync::Mutex;
use tower::ServiceExt;

pub struct TestApp {
    router: Router,
    pub pool: PgPool,
    admin_pool: PgPool,
    schema: String,
    pub redis: RedisStore,
    pub mailer: RecordingMailer,
    pub redis_prefix: String,
    google_stub: StubGoogleOAuth,
    cookie_jar: std::sync::Mutex<String>,
}

#[derive(Clone, Default)]
struct StubGoogleOAuth {
    user: Arc<Mutex<Option<GoogleUserInfo>>>,
}

#[async_trait::async_trait]
impl GoogleOAuthClient for StubGoogleOAuth {
    fn authorization_url(
        &self,
        state: &str,
        challenge: &str,
        nonce: &str,
    ) -> Result<String, newtonbotics_api::error::AppError> {
        Ok(format!(
            "https://google.example.test/auth?state={state}&code_challenge={challenge}&nonce={nonce}"
        ))
    }

    async fn exchange_and_verify_id_token(
        &self,
        _code: &str,
        _pkce_verifier: &str,
        _expected_nonce: &str,
    ) -> Result<GoogleUserInfo, newtonbotics_api::error::AppError> {
        self.user.lock().await.clone().ok_or_else(|| {
            newtonbotics_api::error::AppError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "INVALID_TOKEN",
                "Google sign-in could not be verified",
            )
        })
    }
}

pub struct TestResponse {
    pub status: axum::http::StatusCode,
    pub json: Value,
    headers: HeaderMap,
    body: Vec<u8>,
}

pub async fn spawn_test_app() -> TestApp {
    spawn_test_app_with_env("test").await
}

pub async fn spawn_test_app_with_env(app_env: &str) -> TestApp {
    spawn_test_app_with_config(app_env, |_| {}).await
}

pub async fn spawn_test_app_with_config(app_env: &str, tweak: impl FnOnce(&mut Config)) -> TestApp {
    spawn_test_app_inner(app_env, tweak, RecordingMailer::default()).await
}

pub async fn spawn_test_app_with_failing_mailer() -> TestApp {
    spawn_test_app_inner("test", |_| {}, RecordingMailer::failing()).await
}

async fn spawn_test_app_inner(
    app_env: &str,
    tweak: impl FnOnce(&mut Config),
    mailer: RecordingMailer,
) -> TestApp {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://newton:newton@127.0.0.1:5432/newtonbotics".into());
    let redis_url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let admin_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
        .expect("PostgreSQL test service is available");
    let schema = format!("test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA \"{schema}\""))
        .execute(&admin_pool)
        .await
        .expect("isolated PostgreSQL test schema can be created");
    let options = PgConnectOptions::from_str(&database_url)
        .expect("PostgreSQL test URL is valid")
        .options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .expect("isolated PostgreSQL test pool is available");
    newtonbotics_api::db::migrate_pool(&pool)
        .await
        .expect("isolated PostgreSQL test schema is migrated");
    let manager = Client::open(redis_url.as_str())
        .expect("Redis URL is valid")
        .get_connection_manager()
        .await
        .expect("Redis test service is available");
    let redis_prefix = format!("test:{}", uuid::Uuid::new_v4().simple());
    let redis = RedisStore::with_prefix(manager, redis_prefix.clone());
    let google_stub = StubGoogleOAuth::default();
    let webauthn =
        Arc::new(build_webauthn("http://localhost:5173").expect("WebAuthn test RP is valid"));
    let mut config = Config {
        database_url: database_url.clone(),
        redis_url: redis_url.clone(),
        app_base_url: "http://localhost:5173".into(),
        app_env: app_env.into(),
        port: 0,
        static_dir: "apps/web/dist".into(),
        trust_proxy_headers: false,
        google_client_id: String::new(),
        google_client_secret: String::new(),
        smtp_host: "smtp.gmail.com".into(),
        smtp_port: 465,
        smtp_user: String::new(),
        smtp_pass: String::new(),
        smtp_from: String::new(),
        welcome_email_from: String::new(),
        brevo_api_key: String::new(),
        bootstrap_admin_email: String::new(),
        bootstrap_admin_name: "Lab Admin".into(),
    };
    tweak(&mut config);
    let router = build_router(AppState {
        config,
        pool: pool.clone(),
        redis: redis.clone(),
        mailer: Arc::new(mailer.clone()),
        google_oauth: Arc::new(google_stub.clone()),
        webauthn,
    });
    TestApp {
        router,
        pool,
        admin_pool,
        schema,
        redis,
        mailer,
        redis_prefix,
        google_stub,
        cookie_jar: std::sync::Mutex::new(String::new()),
    }
}

impl TestApp {
    pub fn redis_key(&self, suffix: &str) -> String {
        format!("{}:{suffix}", self.redis_prefix)
    }

    pub async fn post(&self, path: &str, json: Value) -> TestResponse {
        self.post_with_cookie(path, json, None).await
    }

    pub async fn post_with_cookie(
        &self,
        path: &str,
        json: Value,
        cookie: Option<&str>,
    ) -> TestResponse {
        let mut builder = Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json")
            .header("x-requested-with", "fetch");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        let request = builder
            .body(Body::from(
                serde_json::to_vec(&json).expect("JSON serializes"),
            ))
            .expect("test request is valid");
        self.send(request).await
    }

    pub async fn post_with_headers(
        &self,
        path: &str,
        json: Value,
        headers: &[(&str, &str)],
    ) -> TestResponse {
        let mut builder = Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json")
            .header("x-requested-with", "fetch");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(Body::from(
                serde_json::to_vec(&json).expect("JSON serializes"),
            ))
            .expect("test request is valid");
        self.send(request).await
    }

    pub async fn get_with_headers(&self, path: &str, headers: &[(&str, &str)]) -> TestResponse {
        let mut builder = Request::builder().method("GET").uri(path);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(Body::empty()).expect("test request is valid");
        self.send(request).await
    }

    pub async fn get_with_cookie(&self, path: &str, cookie: &str) -> TestResponse {
        let request = Request::builder()
            .method("GET")
            .uri(path)
            .header("cookie", cookie)
            .body(Body::empty())
            .expect("test request is valid");
        self.send(request).await
    }

    pub async fn delete_with_cookie(&self, path: &str, cookie: &str) -> TestResponse {
        let request = Request::builder()
            .method("DELETE")
            .uri(path)
            .header("cookie", cookie)
            .header("x-requested-with", "fetch")
            .body(Body::empty())
            .expect("test request is valid");
        self.send(request).await
    }

    pub async fn upload_image(
        &self,
        path: &str,
        cookie: &str,
        mime_type: &str,
        bytes: &[u8],
    ) -> TestResponse {
        let boundary = "newtonbotics-test-boundary";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"upload\"\r\nContent-Type: {mime_type}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let request = Request::builder()
            .method("POST")
            .uri(path)
            .header("cookie", cookie)
            .header("x-requested-with", "fetch")
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .expect("multipart test request is valid");
        self.send(request).await
    }

    pub async fn patch_with_cookie(&self, path: &str, cookie: &str, json: Value) -> TestResponse {
        let request = Request::builder()
            .method("PATCH")
            .uri(path)
            .header("cookie", cookie)
            .header("content-type", "application/json")
            .header("x-requested-with", "fetch")
            .body(Body::from(
                serde_json::to_vec(&json).expect("JSON serializes"),
            ))
            .expect("test request is valid");
        self.send(request).await
    }

    pub async fn get_with_jar(&self, path: &str) -> TestResponse {
        let cookie = self
            .cookie_jar
            .lock()
            .expect("cookie jar lock is available")
            .clone();
        self.get_with_cookie(path, &cookie).await
    }

    pub async fn stub_google_user(&self, sub: &str, email: &str, email_verified: bool, name: &str) {
        *self.google_stub.user.lock().await = Some(GoogleUserInfo {
            sub: sub.to_owned(),
            email: email.to_owned(),
            email_verified,
            name: name.to_owned(),
        });
    }

    pub async fn complete_google_oauth(&self) -> TestResponse {
        let start = self.get("/api/auth/google/start").await;
        let location = start.location();
        let authorization = url::Url::parse(&location).expect("stub authorization URL is valid");
        let state = authorization
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map(|(_, value)| value.to_string())
            .expect("Google authorization URL has state");
        let binding = start.cookie("nb_oauth_state");
        self.get_with_cookie(
            &format!("/api/auth/google/callback?code=test-code&state={state}"),
            &binding,
        )
        .await
    }

    pub async fn seed_active_user_session(&self, email: &str, name: &str) -> String {
        let user_id = uuid::Uuid::new_v4();
        sqlx::query(
            "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
             VALUES ($1, $2, true, $3, 'MEMBER', 'ACTIVE')",
        )
        .bind(user_id)
        .bind(email.to_lowercase())
        .bind(name)
        .execute(&self.pool)
        .await
        .expect("active user fixture can be inserted");
        let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
        self.redis
            .put_user_session(&token_hash, user_id, 3600)
            .await
            .expect("active user fixture session can be stored");
        format!("nb_session={raw_token}")
    }

    pub async fn oauth_login_new_user(&self, sub: &str, email: &str, name: &str) -> String {
        self.stub_google_user(sub, email, true, name).await;
        self.complete_google_oauth().await.cookie("nb_session")
    }

    pub async fn login_seeded_admin(&self) -> String {
        let user_id = self.seed_admin_user("admin@club.edu", "Lab Admin").await;
        let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
        self.redis
            .put_user_session(&token_hash, user_id, 3600)
            .await
            .expect("admin fixture session can be stored");
        format!("nb_session={raw_token}")
    }

    pub async fn login_user_with_role(&self, role: &str) -> String {
        let user_id = uuid::Uuid::new_v4();
        let email = format!("{}-{}@club.edu", role.to_lowercase(), user_id.simple());
        sqlx::query(
            "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
             VALUES ($1, $2, true, 'Test user', $3::user_role, 'ACTIVE')",
        )
        .bind(user_id)
        .bind(email)
        .bind(role)
        .execute(&self.pool)
        .await
        .expect("role fixture account can be inserted");
        let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
        self.redis
            .put_user_session(&token_hash, user_id, 3600)
            .await
            .expect("role fixture session can be stored");
        format!("nb_session={raw_token}")
    }

    pub async fn last_email_token(&self, link_prefix: &str) -> String {
        self.wait_for_mail(|message| {
            format!("{}\n{}", message.text, message.html).contains(link_prefix)
        })
        .await;
        let messages = self.mailer.messages().await;
        let message = messages.last().expect("an email was sent");
        let body = format!("{}\n{}", message.text, message.html);
        let start = body
            .find(link_prefix)
            .expect("email contains the expected link")
            + link_prefix.len();
        body[start..]
            .split(|character: char| {
                character.is_whitespace()
                    || character == '&'
                    || character == '<'
                    || character == '"'
            })
            .next()
            .filter(|token| !token.is_empty())
            .expect("email link contains a token")
            .to_owned()
    }

    pub async fn last_email_token_for(&self, email: &str, link_prefix: &str) -> String {
        self.wait_for_mail(|message| {
            message.to == email
                && format!("{}\n{}", message.text, message.html).contains(link_prefix)
        })
        .await;
        let messages = self.mailer.messages().await;
        let message = messages
            .iter()
            .rev()
            .find(|message| message.to == email)
            .expect("an email was sent to the expected address");
        let body = format!("{}\n{}", message.text, message.html);
        let start = body
            .find(link_prefix)
            .expect("email contains the expected link")
            + link_prefix.len();
        body[start..]
            .split(|character: char| {
                character.is_whitespace()
                    || character == '&'
                    || character == '<'
                    || character == '"'
            })
            .next()
            .filter(|token| !token.is_empty())
            .expect("email link contains a token")
            .to_owned()
    }

    /// Token emails are sent in the background after the response, so tests wait briefly for them.
    pub async fn wait_for_mail(
        &self,
        matches: impl Fn(&newtonbotics_api::mailer::EmailMessage) -> bool,
    ) {
        // Let a just-spawned background send run before looking.
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        for _ in 0..100 {
            if self.mailer.messages().await.iter().any(&matches) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    pub async fn login_user_with_password(&self, email: &str, password: &str) -> TestResponse {
        self.post(
            "/api/auth/login",
            serde_json::json!({ "email": email, "password": password }),
        )
        .await
    }

    async fn send(&self, request: Request<Body>) -> TestResponse {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("router response is valid");
        let status = response.status();
        let headers = response.headers().clone();
        if let Some(cookie) = headers
            .get(axum::http::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
        {
            let pair = cookie.split(';').next().unwrap_or_default().to_owned();
            if pair.starts_with("nb_session=") {
                *self
                    .cookie_jar
                    .lock()
                    .expect("cookie jar lock is available") = pair;
            }
        }
        let body = response
            .into_body()
            .collect()
            .await
            .expect("response body can be collected")
            .to_bytes();
        let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
        TestResponse {
            status,
            json,
            headers,
            body: body.to_vec(),
        }
    }

    pub async fn seed_member(
        &self,
        name: &str,
        student_id: &str,
        email: Option<&str>,
    ) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, name, student_id, email) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(name)
            .bind(student_id)
            .bind(email)
            .execute(&self.pool)
            .await
            .expect("member fixture can be inserted");
        id
    }

    pub async fn seed_category(&self, name: &str) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        sqlx::query("INSERT INTO categories (id, name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&self.pool)
            .await
            .expect("category fixture can be inserted");
        id
    }

    pub async fn seed_component(
        &self,
        category_id: uuid::Uuid,
        name: &str,
        tracking_mode: &str,
        storage_type: &str,
        low_stock_threshold: i32,
        consumption_threshold: Option<i32>,
    ) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        sqlx::query(
            "INSERT INTO components (id, category_id, name, description, location, unit, tracking_mode, storage_type, low_stock_threshold, consumption_threshold) \
             VALUES ($1, $2, $3, '', 'Cab A', 'pieces', $4::tracking_mode, $5::storage_type, $6, $7)",
        )
        .bind(id).bind(category_id).bind(name).bind(tracking_mode).bind(storage_type)
        .bind(low_stock_threshold).bind(consumption_threshold).execute(&self.pool).await
        .expect("component fixture can be inserted");
        id
    }

    pub async fn seed_admin_user(&self, email: &str, name: &str) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        sqlx::query(
            "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
             VALUES ($1, $2, true, $3, 'ADMIN', 'ACTIVE')",
        )
        .bind(id)
        .bind(email)
        .bind(name)
        .execute(&self.pool)
        .await
        .expect("admin fixture can be inserted");
        id
    }

    pub async fn seed_checkout(&self, member_id: uuid::Uuid) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        let reference = format!("CHK-{}", &id.simple().to_string()[..12]);
        sqlx::query(
            "INSERT INTO checkouts (id, reference, member_id, status, due_at) \
             VALUES ($1, $2, $3, 'OPEN', now() + interval '14 days')",
        )
        .bind(id)
        .bind(reference)
        .bind(member_id)
        .execute(&self.pool)
        .await
        .expect("checkout fixture can be inserted");
        id
    }

    pub async fn seed_component_with_stock(
        &self,
        category_id: uuid::Uuid,
        name: &str,
        quantity: i32,
    ) -> uuid::Uuid {
        let component_id = self
            .seed_component(category_id, name, "RETURNABLE", "OPEN", 0, None)
            .await;
        let mut tx = self.pool.begin().await.expect("fixture transaction begins");
        sqlx::query(
            "INSERT INTO inventory_balances (component_id, available, borrowed, damaged, other_unavailable, owned) \
             VALUES ($1, $2, 0, 0, 0, $2)",
        )
        .bind(component_id).bind(quantity).execute(&mut *tx).await
        .expect("stock balance fixture can be inserted");
        sqlx::query(
            "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, borrowed_delta, damaged_delta, other_unavailable_delta, owned_delta, actor_type, actor_id, reason) \
             VALUES ($1, $2, 'RECEIVE', $3, 0, 0, 0, $3, 'TEST_FIXTURE', 'test', 'seeded test stock')",
        )
        .bind(uuid::Uuid::new_v4()).bind(component_id).bind(quantity).execute(&mut *tx).await
        .expect("stock receipt fixture can be journaled");
        tx.commit().await.expect("fixture transaction commits");
        component_id
    }

    pub async fn cleanup(self) -> Result<(), Box<dyn std::error::Error>> {
        let Self {
            router,
            pool,
            admin_pool,
            schema,
            redis,
            ..
        } = self;
        drop(router);
        pool.close().await;
        redis.clear_namespace().await?;
        sqlx::query(&format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE"))
            .execute(&admin_pool)
            .await?;
        admin_pool.close().await;
        Ok(())
    }

    pub async fn get(&self, path: &str) -> TestResponse {
        let request = Request::builder()
            .method("GET")
            .uri(path)
            .body(Body::empty())
            .expect("test request is valid");
        self.send(request).await
    }
}

impl TestResponse {
    pub fn status(&self) -> axum::http::StatusCode {
        self.status
    }

    pub fn json(&self) -> &Value {
        &self.json
    }

    pub fn cookie(&self, name: &str) -> String {
        self.headers
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .filter_map(|header| header.to_str().ok())
            .find_map(|header| {
                let pair = header.split(';').next()?;
                pair.starts_with(&format!("{name}="))
                    .then(|| pair.to_owned())
            })
            .expect("response sets the requested cookie")
    }

    pub fn location(&self) -> String {
        self.headers
            .get(axum::http::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .expect("response has a Location header")
            .to_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.body
    }
}
