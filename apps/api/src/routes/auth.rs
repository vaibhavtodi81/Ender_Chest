use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{
    AppState,
    auth::{
        password::{hash_password_async, verify_password_constant_time},
        sessions::{require_active_auth, require_auth, session_token_hash},
        throttle::{ClientIp, enforce},
        tokens::{generate_opaque_token, hash_token},
    },
    cache::SessionMetadata,
    error::AppError,
    mailer::EmailMessage,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/register", post(register))
        .route("/api/auth/verify-email", post(verify_email))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
        .route("/api/auth/sessions", get(list_sessions))
        .route("/api/auth/sessions/{id}", delete(revoke_session))
        .route(
            "/api/auth/sessions/revoke-others",
            post(revoke_other_sessions),
        )
        .route("/api/auth/magic-link", post(magic_link))
        .route("/api/auth/magic-link/redeem", post(redeem_magic_link))
        .route("/api/auth/forgot-password", post(forgot_password))
        .route("/api/auth/reset-password", post(reset_password))
        .route("/api/auth/invite/redeem", post(redeem_invite))
        .route("/api/auth/change-password", post(change_password))
        .route("/api/auth/google/start", get(google_start))
        .route("/api/auth/google/callback", get(google_callback))
        .route(
            "/api/auth/passkey/register/start",
            post(crate::auth::passkey::register_start),
        )
        .route(
            "/api/auth/passkey/register/finish",
            post(crate::auth::passkey::register_finish),
        )
        .route(
            "/api/auth/passkey/login/start",
            post(crate::auth::passkey::login_start),
        )
        .route(
            "/api/auth/passkey/login/finish",
            post(crate::auth::passkey::login_finish),
        )
        .route(
            "/api/auth/passkey/{id}",
            delete(crate::auth::passkey::delete).patch(crate::auth::passkey::rename),
        )
}

#[derive(Serialize, Deserialize)]
struct OAuthState {
    pkce_verifier: String,
    nonce: String,
}

#[derive(Deserialize)]
struct GoogleStartQuery {
    from: Option<String>,
}

#[derive(Deserialize)]
struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Cookie that ties an OAuth round trip to the browser that started it (login-CSRF defence).
const OAUTH_BINDING_COOKIE: &str = "nb_oauth_state";
const OAUTH_ORIGIN_COOKIE: &str = "nb_oauth_origin";

fn oauth_binding(raw_state: &str) -> String {
    hash_token(raw_state)
}

async fn google_start(
    State(state): State<AppState>,
    ip: ClientIp,
    Query(query): Query<GoogleStartQuery>,
) -> Result<Response, AppError> {
    enforce(&state, &ip, "google-start", None, 0).await?;
    let (raw_state, _) = generate_opaque_token();
    let (challenge, verifier) = crate::auth::oauth::create_pkce_pair();
    let (nonce, _) = generate_opaque_token();
    let authorization_url = state
        .google_oauth
        .authorization_url(&raw_state, &challenge, &nonce)?;
    state
        .redis
        .put_ephemeral_json(
            &format!("oauth:{raw_state}"),
            &OAuthState {
                pkce_verifier: verifier,
                nonce,
            },
            600,
        )
        .await
        .map_err(|_| AppError::unavailable("OAuth state store is unavailable"))?;
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    response
        .headers_mut()
        .insert(header::LOCATION, header_value(&authorization_url)?);
    let secure = if state.config.app_env == "production" {
        "; Secure"
    } else {
        ""
    };
    response.headers_mut().append(
        header::SET_COOKIE,
        header_value(&format!(
            "{OAUTH_BINDING_COOKIE}={}; Path=/api/auth/google; HttpOnly; SameSite=Lax; Max-Age=600{secure}",
            oauth_binding(&raw_state)
        ))?,
    );
    let origin_path = if matches!(query.from.as_deref(), Some("register" | "/register")) {
        "/register"
    } else {
        "/login"
    };
    response.headers_mut().append(
        header::SET_COOKIE,
        header_value(&format!(
            "{OAUTH_ORIGIN_COOKIE}={origin_path}; Path=/api/auth/google; HttpOnly; SameSite=Lax; Max-Age=600{secure}"
        ))?,
    );
    Ok(response)
}

fn clear_oauth_binding_cookie() -> &'static str {
    "nb_oauth_state=; Path=/api/auth/google; HttpOnly; SameSite=Lax; Max-Age=0"
}

fn clear_oauth_origin_cookie() -> &'static str {
    "nb_oauth_origin=; Path=/api/auth/google; HttpOnly; SameSite=Lax; Max-Age=0"
}

async fn google_callback(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    Query(query): Query<OAuthCallbackQuery>,
) -> Result<Response, AppError> {
    match finish_google_callback(&state, &ip, &headers, query).await {
        Ok(response) => Ok(response),
        Err(error) => {
            let origin_path =
                match crate::auth::sessions::cookie_value(&headers, OAUTH_ORIGIN_COOKIE).as_deref()
                {
                    Some("/register") => "/register",
                    _ => "/login",
                };
            google_error_redirect(&state, origin_path, error.code)
        }
    }
}

async fn finish_google_callback(
    state: &AppState,
    ip: &ClientIp,
    headers: &HeaderMap,
    query: OAuthCallbackQuery,
) -> Result<Response, AppError> {
    if query.error.is_some() {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "OAUTH_DENIED",
            "Google sign-in was cancelled",
        ));
    }
    let raw_state = query.state.ok_or_else(|| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_TOKEN",
            "Google sign-in state is missing",
        )
    })?;
    let code = query.code.ok_or_else(|| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_TOKEN",
            "Google authorization code is missing",
        )
    })?;
    let bound = crate::auth::sessions::cookie_value(headers, OAUTH_BINDING_COOKIE)
        .is_some_and(|value| value == oauth_binding(&raw_state));
    if !bound {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_TOKEN",
            "Google sign-in must finish in the browser that started it",
        ));
    }
    let ceremony: OAuthState = state
        .redis
        .take_ephemeral_json(&format!("oauth:{raw_state}"))
        .await
        .map_err(|_| AppError::unavailable("OAuth state store is unavailable"))?
        .ok_or_else(|| {
            AppError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_TOKEN",
                "Google sign-in state is invalid or expired",
            )
        })?;
    let google_user = state
        .google_oauth
        .exchange_and_verify_id_token(&code, &ceremony.pkce_verifier, &ceremony.nonce)
        .await?;
    if !google_user.email_verified {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "EMAIL_UNVERIFIED",
            "Google did not verify this email address",
        ));
    }
    let email = normalize_email(&google_user.email)?;
    let user_id = link_google_account(state, &google_user.sub, &email, &google_user.name).await?;
    let (user, cookie) = create_session(state, user_id, headers, &ip.0).await?;
    let destination = match user.account_status.as_str() {
        "ACTIVE" if user.role == "ADMIN" => "/admin",
        "ACTIVE" if user.member_id.is_some() => "/my",
        "ACTIVE" => "/profile",
        "PENDING_APPROVAL" => "/pending",
        _ => "/onboarding",
    };
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    response
        .headers_mut()
        .insert(header::LOCATION, HeaderValue::from_static(destination));
    response
        .headers_mut()
        .insert(header::SET_COOKIE, header_value(&cookie)?);
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_static(clear_oauth_binding_cookie()),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_static(clear_oauth_origin_cookie()),
    );
    Ok(response)
}

fn google_error_redirect(
    state: &AppState,
    origin_path: &str,
    error_code: &str,
) -> Result<Response, AppError> {
    let public_code = match error_code {
        "OAUTH_DENIED"
        | "EMAIL_UNVERIFIED"
        | "EMAIL_DOMAIN_NOT_ALLOWED"
        | "ACCOUNT_PENDING"
        | "STATE_CONFLICT"
        | "INVALID_TOKEN" => error_code,
        _ => "OAUTH_FAILED",
    };
    let location = format!(
        "{}{origin_path}?oauthError={public_code}",
        state.config.app_base_url.trim_end_matches('/')
    );
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    response
        .headers_mut()
        .insert(header::LOCATION, header_value(&location)?);
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_static(clear_oauth_binding_cookie()),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_static(clear_oauth_origin_cookie()),
    );
    Ok(response)
}

async fn link_google_account(
    state: &AppState,
    google_sub: &str,
    email: &str,
    google_name: &str,
) -> Result<Uuid, AppError> {
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let linked: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, account_status::text FROM user_accounts WHERE google_sub = $1 FOR UPDATE",
    )
    .bind(google_sub)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    if let Some((id, status)) = linked {
        ensure_oauth_status_allowed(&status)?;
        let conflicting: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM user_accounts WHERE email = $1 AND id <> $2")
                .bind(email)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_unavailable)?;
        if conflicting.is_some() {
            return Err(oauth_account_conflict());
        }
        sqlx::query("UPDATE user_accounts SET email = $2, email_verified = true, updated_at = now() WHERE id = $1")
            .bind(id).bind(email).execute(&mut *tx).await.map_err(db_unavailable)?;
        tx.commit().await.map_err(db_unavailable)?;
        return Ok(id);
    }

    // An unverified password signup does not own the address. Remove it before linking the
    // verified Google identity so the squatter's password and tokens cannot survive.
    sqlx::query("DELETE FROM user_accounts WHERE email = $1 AND email_verified = false AND account_status = 'UNVERIFIED'")
        .bind(email).execute(&mut *tx).await.map_err(db_unavailable)?;

    let existing_status: Option<String> = sqlx::query_scalar(
        "SELECT account_status::text FROM user_accounts WHERE email = $1 FOR UPDATE",
    )
    .bind(email)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    match existing_status.as_deref() {
        Some("INVITED") => return Err(account_pending()),
        Some("DISABLED") => return Err(forbidden("This account is disabled")),
        _ => {}
    }

    let account: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT id, account_status::text, google_sub FROM user_accounts WHERE email = $1 AND email_verified = true FOR UPDATE",
    ).bind(email).fetch_optional(&mut *tx).await.map_err(db_unavailable)?;
    if let Some((id, status, existing_sub)) = account {
        ensure_oauth_status_allowed(&status)?;
        if existing_sub.as_deref().is_some_and(|sub| sub != google_sub) {
            return Err(oauth_account_conflict());
        }
        sqlx::query("UPDATE user_accounts SET google_sub = $2, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(google_sub)
            .execute(&mut *tx)
            .await
            .map_err(db_unavailable)?;
        tx.commit().await.map_err(db_unavailable)?;
        return Ok(id);
    }

    let member: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT m.id, m.name FROM members m WHERE m.email = $1 AND m.status = 'ACTIVE' \
         AND NOT EXISTS (SELECT 1 FROM user_accounts ua WHERE ua.member_id = m.id)",
    )
    .bind(email)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    let id = Uuid::new_v4();
    let status = if member.is_some() {
        "ACTIVE"
    } else {
        "ONBOARDING"
    };
    let name = member
        .as_ref()
        .map(|(_, name)| name.as_str())
        .unwrap_or(google_name);
    let member_id = member.as_ref().map(|(member_id, _)| *member_id);
    ensure_signup_email_domain(email)?;
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, google_sub, member_id) \
         VALUES ($1, $2, true, $3, 'MEMBER', $4::account_status, $5, $6)",
    ).bind(id).bind(email).bind(name).bind(status).bind(google_sub).bind(member_id)
        .execute(&mut *tx).await.map_err(db_unavailable)?;
    tx.commit().await.map_err(db_unavailable)?;
    Ok(id)
}

fn ensure_oauth_status_allowed(status: &str) -> Result<(), AppError> {
    match status {
        "ACTIVE" | "ONBOARDING" | "PENDING_APPROVAL" | "REJECTED" => Ok(()),
        "INVITED" => Err(AppError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_PENDING",
            "This account is waiting for administrator action",
        )),
        _ => Err(AppError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "This account cannot sign in",
        )),
    }
}

fn oauth_account_conflict() -> AppError {
    AppError::new(
        StatusCode::CONFLICT,
        "STATE_CONFLICT",
        "This Google identity is already linked to another account",
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterBody {
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct TokenBody {
    token: String,
}

#[derive(Deserialize)]
struct VerifyEmailBody {
    token: String,
    password: Option<String>,
}

#[derive(Deserialize)]
struct LoginBody {
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct EmailBody {
    email: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetPasswordBody {
    token: String,
    new_password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InviteRedeemBody {
    token: String,
    new_password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangePasswordBody {
    current_password: Option<String>,
    new_password: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicUser {
    id: Uuid,
    email: String,
    name: String,
    role: String,
    account_status: String,
    member_id: Option<Uuid>,
    pending_name: Option<String>,
    pending_student_id: Option<String>,
    rejection_reason: Option<String>,
}

type UserRow = (
    Uuid,
    String,
    String,
    String,
    String,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn register(
    State(state): State<AppState>,
    ip: ClientIp,
    body: Result<Json<RegisterBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let email = normalize_email(&body.email)?;
    ensure_signup_email_domain(&email)?;
    enforce(&state, &ip, "register", Some(&email), 10).await?;
    validate_password(&body.password)?;
    let password_hash = hash_password_async(&body.password).await?;
    let (raw_token, token_hash) = generate_opaque_token();

    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let existing = sqlx::query_as::<_, (Uuid, String, bool)>(
        "SELECT id, account_status::text, email_verified FROM user_accounts WHERE email = $1 FOR UPDATE",
    )
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;

    let user_id = match existing {
        None => {
            let id = Uuid::new_v4();
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
                 VALUES ($1, $2, false, '', 'MEMBER', 'UNVERIFIED') \
                 ON CONFLICT (email) DO NOTHING RETURNING id",
            )
            .bind(id)
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_unavailable)?
        }
        Some((id, status, false)) if status == "UNVERIFIED" => Some(id),
        _ => None,
    };

    if let Some(user_id) = user_id {
        sqlx::query(
            "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at, password_hash) \
             VALUES ($1, 'EMAIL_VERIFY', $2, $3, $4, now() + interval '15 minutes', $5)",
        )
        .bind(Uuid::new_v4())
        .bind(&email)
        .bind(user_id)
        .bind(&token_hash)
        .bind(&password_hash)
        .execute(&mut *tx)
        .await
        .map_err(db_unavailable)?;
    }
    tx.commit().await.map_err(db_unavailable)?;

    if user_id.is_some() {
        queue_token_email(
            &state,
            &email,
            "Verify your NewtonBotics account",
            "/verify-email?token=",
            &raw_token,
            "Verify your email address",
        );
    }
    Ok((StatusCode::CREATED, Json(json!({ "ok": true }))))
}

async fn verify_email(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    body: Result<Json<VerifyEmailBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    enforce(&state, &ip, "verify-email", None, 0).await?;
    let token_hash = hash_token(&body.token);
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let (token_id, email, user_id) = lock_token(&mut tx, &token_hash, "EMAIL_VERIFY").await?;
    ensure_signup_email_domain(&email)?;
    let user_id = user_id.ok_or_else(invalid_token)?;
    let bound_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM auth_tokens WHERE id = $1")
            .bind(token_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_unavailable)?;
    if let Some(bound) = bound_hash.as_deref() {
        let Some(password) = body.password.as_deref() else {
            return Err(AppError::new(
                StatusCode::BAD_REQUEST,
                "PASSWORD_REQUIRED",
                "Enter the password you chose when registering",
            ));
        };
        if !verify_password_constant_time(password, Some(bound)).await {
            return Err(invalid_credentials());
        }
    }
    let account = sqlx::query_as::<_, (String, Option<Uuid>)>(
        "SELECT account_status::text, member_id FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?
    .ok_or_else(invalid_token)?;
    if account.0 == "DISABLED" {
        return Err(forbidden("This account is disabled"));
    }
    let matching_member: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.id FROM members m WHERE m.email = $1 AND m.status = 'ACTIVE' \
         AND NOT EXISTS (SELECT 1 FROM user_accounts ua WHERE ua.member_id = m.id AND ua.id <> $2)",
    )
    .bind(&email)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    let member_id = account.1.or(matching_member);
    let new_password_hash = if account.0 == "UNVERIFIED" {
        bound_hash
    } else {
        None
    };
    let account_status = if account.0 == "UNVERIFIED" {
        if member_id.is_some() {
            "ACTIVE"
        } else {
            "ONBOARDING"
        }
    } else {
        &account.0
    };
    sqlx::query(
        "UPDATE user_accounts SET email_verified = true, member_id = COALESCE(member_id, $2), \
         account_status = $3::account_status, password_hash = COALESCE($4, password_hash), \
         updated_at = now() WHERE id = $1",
    )
    .bind(user_id)
    .bind(matching_member)
    .bind(account_status)
    .bind(new_password_hash)
    .execute(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    consume_token(&mut tx, token_id).await?;
    tx.commit().await.map_err(db_unavailable)?;

    let (user, cookie) = create_session(&state, user_id, &headers, &ip.0).await?;
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, header_value(&cookie)?);
    Ok((
        StatusCode::OK,
        headers,
        Json(json!({ "accountStatus": user.account_status, "user": user })),
    ))
}

async fn login(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    body: Result<Json<LoginBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let email = normalize_email(&body.email)?;
    enforce(&state, &ip, "login", Some(&email), 10).await?;
    let row = sqlx::query_as::<_, (Uuid, Option<String>, bool, String)>(
        "SELECT id, password_hash, email_verified, account_status::text \
         FROM user_accounts WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.pool)
    .await
    .map_err(db_unavailable)?;
    // Every path spends the same Argon2 work so timing does not reveal which emails exist.
    let candidate = row
        .as_ref()
        .filter(|(_, _, verified, status)| *verified && status != "DISABLED")
        .and_then(|(_, hash, _, _)| hash.as_deref());
    let password_ok = verify_password_constant_time(&body.password, candidate).await;
    let (Some((user_id, ..)), true) = (row, password_ok) else {
        return Err(invalid_credentials());
    };
    let (user, cookie) = create_session(&state, user_id, &headers, &ip.0).await?;
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, header_value(&cookie)?);
    Ok((StatusCode::OK, headers, Json(json!({ "user": user }))))
}

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl axum::response::IntoResponse, AppError> {
    if let Some(raw_token) = crate::auth::sessions::session_token(&headers) {
        let token_hash = hash_token(&raw_token);
        if let Some(user_id) = state
            .redis
            .get_user_session(&token_hash)
            .await
            .map_err(|_| AppError::unavailable("Session store is unavailable"))?
        {
            state
                .redis
                .delete_user_session(&token_hash, user_id)
                .await
                .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
        }
    }
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, clear_session_cookie(&state))],
        Json(json!({ "ok": true })),
    ))
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let user = user_by_id(&state, actor.user_id).await?;
    let member = if let Some(member_id) = actor.member_id {
        sqlx::query_as::<_, (Uuid, String, String, Option<String>, String)>(
            "SELECT id, name, student_id, email, status::text FROM members WHERE id = $1",
        )
        .bind(member_id)
        .fetch_optional(&state.pool)
        .await
        .map(|row| {
            row.map(|(id, name, student_id, email, status)| json!({
            "id": id, "name": name, "studentId": student_id, "email": email, "status": status
        }))
        })
        .map_err(db_unavailable)?
    } else {
        None
    };
    let passkeys = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, label FROM passkey_credentials WHERE user_id = $1 ORDER BY created_at",
    )
    .bind(actor.user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(db_unavailable)?
    .into_iter()
    .map(|(id, label)| json!({ "id": id, "label": label }))
    .collect::<Vec<_>>();
    Ok(Json(
        json!({ "user": user, "member": member, "passkeys": passkeys }),
    ))
}

async fn magic_link(
    State(state): State<AppState>,
    ip: ClientIp,
    body: Result<Json<EmailBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let email = normalize_email(&body.email)?;
    enforce(&state, &ip, "magic", Some(&email), 10).await?;
    let existing: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, account_status::text FROM user_accounts WHERE email = $1")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await
            .map_err(db_unavailable)?;
    if existing
        .as_ref()
        .is_none_or(|(_, status)| status == "UNVERIFIED")
    {
        ensure_signup_email_domain(&email)?;
    }
    let user_id = existing.map(|(user_id, _)| user_id);
    let (raw_token, token_hash) = generate_opaque_token();
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    insert_auth_token(&mut tx, &email, user_id, "LOGIN", &token_hash).await?;
    tx.commit().await.map_err(db_unavailable)?;
    queue_token_email(
        &state,
        &email,
        "Your NewtonBotics sign-in link",
        "/auth/magic?token=",
        &raw_token,
        "Sign in to NewtonBotics",
    );
    Ok((StatusCode::OK, Json(json!({ "ok": true }))))
}

async fn redeem_magic_link(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    body: Result<Json<TokenBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    enforce(&state, &ip, "magic-redeem", None, 0).await?;
    let token_hash = hash_token(&body.token);
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let (token_id, email, _) = lock_token(&mut tx, &token_hash, "LOGIN").await?;
    let existing_status: Option<String> = sqlx::query_scalar(
        "SELECT account_status::text FROM user_accounts WHERE email = $1 FOR UPDATE",
    )
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    if existing_status
        .as_deref()
        .is_none_or(|status| status == "UNVERIFIED")
    {
        ensure_signup_email_domain(&email)?;
    }
    if existing_status.as_deref() == Some("INVITED") {
        return Err(account_pending());
    }
    if existing_status.as_deref() == Some("DISABLED") {
        return Err(forbidden("This account is disabled"));
    }
    let matching_member: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.id FROM members m WHERE m.email = $1 AND m.status = 'ACTIVE' \
         AND NOT EXISTS (SELECT 1 FROM user_accounts ua WHERE ua.member_id = m.id AND ua.email <> $1)",
    )
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    let status = if matching_member.is_some() {
        "ACTIVE"
    } else {
        "ONBOARDING"
    };
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) \
         VALUES ($1, $2, true, '', 'MEMBER', $3::account_status, $4) \
         ON CONFLICT (email) DO UPDATE SET \
             email_verified = true, \
             password_hash = CASE WHEN user_accounts.account_status = 'UNVERIFIED' THEN NULL ELSE user_accounts.password_hash END, \
             member_id = COALESCE(user_accounts.member_id, EXCLUDED.member_id), \
             account_status = CASE WHEN user_accounts.account_status = 'UNVERIFIED' THEN EXCLUDED.account_status ELSE user_accounts.account_status END, \
             updated_at = now() \
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(&email)
    .bind(status)
    .bind(matching_member)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    consume_token(&mut tx, token_id).await?;
    let account_status: String =
        sqlx::query_scalar("SELECT account_status::text FROM user_accounts WHERE id = $1")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_unavailable)?;
    if account_status == "DISABLED" {
        return Err(forbidden("This account is disabled"));
    }
    tx.commit().await.map_err(db_unavailable)?;
    let (user, cookie) = create_session(&state, user_id, &headers, &ip.0).await?;
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, header_value(&cookie)?);
    Ok((StatusCode::OK, headers, Json(json!({ "user": user }))))
}

async fn forgot_password(
    State(state): State<AppState>,
    ip: ClientIp,
    body: Result<Json<EmailBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let email = normalize_email(&body.email)?;
    enforce(&state, &ip, "password-reset", Some(&email), 5).await?;
    let user: Option<(Uuid, bool, String)> = sqlx::query_as(
        "SELECT id, email_verified, account_status::text FROM user_accounts WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.pool)
    .await
    .map_err(db_unavailable)?;
    if let Some((user_id, true, status)) = user {
        if status != "DISABLED" {
            let (raw_token, token_hash) = generate_opaque_token();
            let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
            insert_auth_token(
                &mut tx,
                &email,
                Some(user_id),
                "PASSWORD_RESET",
                &token_hash,
            )
            .await?;
            tx.commit().await.map_err(db_unavailable)?;
            queue_token_email(
                &state,
                &email,
                "Reset your NewtonBotics password",
                "/auth/reset-password?token=",
                &raw_token,
                "Reset your password",
            );
        }
    }
    Ok((StatusCode::OK, Json(json!({ "ok": true }))))
}

async fn reset_password(
    State(state): State<AppState>,
    ip: ClientIp,
    body: Result<Json<ResetPasswordBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    enforce(&state, &ip, "password-reset-redeem", None, 0).await?;
    validate_password(&body.new_password)?;
    let password_hash = hash_password_async(&body.new_password).await?;
    let token_hash = hash_token(&body.token);
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let (token_id, _, user_id) = lock_token(&mut tx, &token_hash, "PASSWORD_RESET").await?;
    let user_id = user_id.ok_or_else(invalid_token)?;
    sqlx::query("UPDATE user_accounts SET password_hash = $2, email_verified = true, updated_at = now() WHERE id = $1")
        .bind(user_id).bind(password_hash).execute(&mut *tx).await.map_err(db_unavailable)?;
    consume_token(&mut tx, token_id).await?;
    state
        .redis
        .revoke_all_user_sessions(user_id)
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    tx.commit().await.map_err(db_unavailable)?;
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, clear_session_cookie(&state))],
        Json(json!({ "ok": true })),
    ))
}

async fn redeem_invite(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    body: Result<Json<InviteRedeemBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let token_hash = hash_token(&body.token);
    state
        .redis
        .check_rate_limit("invite-redeem", &token_hash, 10, 900)
        .await?;
    enforce(&state, &ip, "invite-redeem-source", None, 0).await?;
    validate_password(&body.new_password)?;
    let password_hash = hash_password_async(&body.new_password).await?;
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let invited_user_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM auth_tokens WHERE token_hash = $1 AND purpose = 'INVITE' \
         AND used_at IS NULL AND expires_at > now() AND user_id IS NOT NULL",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    let invited_user_id = invited_user_id.ok_or_else(invalid_token)?;
    let account: Option<(String, String)> = sqlx::query_as(
        "SELECT email, account_status::text FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(invited_user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    let Some((email, status)) = account else {
        return Err(invalid_token());
    };
    let (_token_id, token_email, token_user_id) =
        lock_token(&mut tx, &token_hash, "INVITE").await?;
    if token_user_id != Some(invited_user_id) || email != token_email || status != "INVITED" {
        return Err(invalid_token());
    }
    ensure_signup_email_domain(&email)?;
    sqlx::query(
        "UPDATE user_accounts SET email_verified = true, password_hash = $2, \
         account_status = 'ACTIVE', updated_at = now() WHERE id = $1",
    )
    .bind(invited_user_id)
    .bind(password_hash)
    .execute(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    sqlx::query(
        "UPDATE auth_tokens SET used_at = now() WHERE user_id = $1 AND purpose = 'INVITE' AND used_at IS NULL",
    )
    .bind(invited_user_id)
    .execute(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    sqlx::query(
        "INSERT INTO audit_logs (id, actor_type, actor_id, action, target, metadata) \
         VALUES ($1, 'USER', $2, 'INVITE_REDEEMED', $3, '{}'::jsonb)",
    )
    .bind(Uuid::new_v4())
    .bind(invited_user_id.to_string())
    .bind(format!("user_accounts:{invited_user_id}"))
    .execute(&mut *tx)
    .await
    .map_err(db_unavailable)?;
    tx.commit().await.map_err(db_unavailable)?;
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))?;
    let (user, cookie) = create_session(&state, invited_user_id, &headers, &ip.0).await?;
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, header_value(&cookie)?);
    Ok((StatusCode::OK, headers, Json(json!({ "user": user }))))
}

async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ChangePasswordBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    validate_password(&body.new_password)?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_active_auth(&actor)?;
    let mut tx = state.pool.begin().await.map_err(db_unavailable)?;
    let current_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM user_accounts WHERE id = $1 FOR UPDATE")
            .bind(actor.user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_unavailable)?;
    if let Some(current_hash) = current_hash {
        state
            .redis
            .check_rate_limit("change-password", &actor.user_id.to_string(), 10, 900)
            .await?;
        let current_ok = match body.current_password.as_deref() {
            Some(password) => verify_password_constant_time(password, Some(&current_hash)).await,
            None => false,
        };
        if !current_ok {
            return Err(invalid_credentials());
        }
    }
    let new_hash = hash_password_async(&body.new_password).await?;
    sqlx::query("UPDATE user_accounts SET password_hash = $2, updated_at = now() WHERE id = $1")
        .bind(actor.user_id)
        .bind(new_hash)
        .execute(&mut *tx)
        .await
        .map_err(db_unavailable)?;
    state
        .redis
        .revoke_all_user_sessions(actor.user_id)
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    tx.commit().await.map_err(db_unavailable)?;
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, clear_session_cookie(&state))],
        Json(json!({ "ok": true })),
    ))
}

async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let current_hash = session_token_hash(&headers);
    let sessions = state
        .redis
        .list_user_sessions(actor.user_id, current_hash.as_deref())
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    let mut response = Json(json!({ "sessions": sessions })).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn revoke_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Response, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let current_hash = session_token_hash(&headers);
    let revoked = state
        .redis
        .revoke_user_session_by_id(actor.user_id, &session_id, current_hash.as_deref())
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    let Some(revoked_current) = revoked else {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Session not found",
        ));
    };
    let mut response =
        Json(json!({ "ok": true, "revokedCurrent": revoked_current })).into_response();
    if revoked_current {
        response.headers_mut().insert(
            header::SET_COOKIE,
            header_value(&clear_session_cookie(&state))?,
        );
    }
    Ok(response)
}

async fn revoke_other_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let current_hash = session_token_hash(&headers).ok_or_else(invalid_credentials)?;
    let revoked_count = state
        .redis
        .revoke_other_user_sessions(actor.user_id, &current_hash)
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    Ok(Json(json!({ "ok": true, "revokedCount": revoked_count })))
}

async fn create_session(
    state: &AppState,
    user_id: Uuid,
    headers: &HeaderMap,
    client_ip: &str,
) -> Result<(PublicUser, String), AppError> {
    let user = user_by_id(state, user_id).await?;
    let ttl = if user.role == "ADMIN" {
        8 * 60 * 60
    } else {
        7 * 24 * 60 * 60
    };
    let (raw_token, token_hash) = generate_opaque_token();
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(240)
        .collect::<String>();
    let now = Utc::now();
    let meta = SessionMetadata {
        id: Uuid::new_v4().to_string(),
        device: summarize_user_agent(&user_agent),
        user_agent,
        ip: client_ip.to_owned(),
        created_at: now,
        last_seen_at: now,
    };
    state
        .redis
        .put_user_session_with_meta(&token_hash, user_id, ttl, &meta)
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    let secure = if state.config.app_env == "production" {
        "; Secure"
    } else {
        ""
    };
    let cookie =
        format!("nb_session={raw_token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={ttl}{secure}");
    Ok((user, cookie))
}

pub(crate) async fn create_session_cookie(
    state: &AppState,
    user_id: Uuid,
    headers: &HeaderMap,
    client_ip: &str,
) -> Result<String, AppError> {
    create_session(state, user_id, headers, client_ip)
        .await
        .map(|(_, cookie)| cookie)
}

fn summarize_user_agent(ua: &str) -> String {
    if ua.trim().is_empty() {
        return "Web browser".into();
    }
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("Chrome/") && !ua.contains("Chromium/") {
        "Chrome"
    } else if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Safari/") && !ua.contains("Chrome/") {
        "Safari"
    } else if ua.contains("curl/") {
        "curl"
    } else {
        "Browser"
    };
    let os = if ua.contains("iPhone") || ua.contains("iPad") {
        "iOS"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS X") || ua.contains("Macintosh") {
        "macOS"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        ""
    };
    if os.is_empty() {
        browser.into()
    } else {
        format!("{browser} on {os}")
    }
}

async fn user_by_id(state: &AppState, user_id: Uuid) -> Result<PublicUser, AppError> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, email, name, role::text, account_status::text, member_id, pending_name, pending_student_id, rejection_reason \
         FROM user_accounts WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(db_unavailable)?
    .ok_or_else(invalid_credentials)?;
    Ok(PublicUser {
        id: row.0,
        email: row.1,
        name: row.2,
        role: row.3,
        account_status: row.4,
        member_id: row.5,
        pending_name: row.6,
        pending_student_id: row.7,
        rejection_reason: row.8,
    })
}

async fn insert_auth_token(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    user_id: Option<Uuid>,
    purpose: &str,
    token_hash: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at) \
         VALUES ($1, $2::token_purpose, $3, $4, $5, now() + interval '15 minutes')",
    )
    .bind(Uuid::new_v4())
    .bind(purpose)
    .bind(email)
    .bind(user_id)
    .bind(token_hash)
    .execute(&mut **tx)
    .await
    .map_err(db_unavailable)?;
    Ok(())
}

async fn lock_token(
    tx: &mut Transaction<'_, Postgres>,
    token_hash: &str,
    purpose: &str,
) -> Result<(Uuid, String, Option<Uuid>), AppError> {
    sqlx::query_as::<_, (Uuid, String, Option<Uuid>)>(
        "SELECT id, email, user_id FROM auth_tokens WHERE token_hash = $1 \
         AND purpose = $2::token_purpose AND used_at IS NULL AND expires_at > now() FOR UPDATE",
    )
    .bind(token_hash)
    .bind(purpose)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_unavailable)?
    .ok_or_else(invalid_token)
}

async fn consume_token(tx: &mut Transaction<'_, Postgres>, token_id: Uuid) -> Result<(), AppError> {
    sqlx::query("UPDATE auth_tokens SET used_at = now() WHERE id = $1 AND used_at IS NULL")
        .bind(token_id)
        .execute(&mut **tx)
        .await
        .map_err(db_unavailable)?;
    Ok(())
}

/// Sends the email in the background. The token is already committed, so a mail outage must not
/// change the response (that would also reveal whether an address has an account).
fn queue_token_email(
    state: &AppState,
    email: &str,
    subject: &str,
    path_prefix: &str,
    raw_token: &str,
    action: &str,
) {
    let link = format!(
        "{}{}{}",
        state.config.app_base_url.trim_end_matches('/'),
        path_prefix,
        raw_token
    );
    let message = EmailMessage {
        from: None,
        to: email.to_owned(),
        subject: subject.to_owned(),
        text: format!(
            "{action}: {link}\n\nThis link expires in 15 minutes. If you did not request it, you can ignore this email."
        ),
        html: crate::email_templates::render_email_html(
            "ACCOUNT SECURITY",
            subject,
            "<p style=\"margin:0;\">Use the button below to continue to your Ender_Chest (NewtonBotics) account.</p>",
            Some((action, &link)),
            "This link expires in 15 minutes. If you did not request it, you can safely ignore this email.",
        ),
    };
    let mailer = state.mailer.clone();
    tokio::spawn(async move {
        if let Err(error) = mailer.send(message).await {
            tracing::error!(%error, "token email could not be delivered");
        }
    });
}

pub(crate) fn normalize_email(email: &str) -> Result<String, AppError> {
    let value = email.trim().to_lowercase();
    if value.is_empty() || !value.contains('@') || value.starts_with('@') || value.ends_with('@') {
        return Err(validation("Enter a valid email address"));
    }
    Ok(value)
}

pub(crate) fn ensure_signup_email_domain(email: &str) -> Result<(), AppError> {
    if crate::auth::email::is_allowed_signup_email(email) {
        Ok(())
    } else {
        Err(AppError::new(
            StatusCode::FORBIDDEN,
            "EMAIL_DOMAIN_NOT_ALLOWED",
            "Use an @nst.rishihood.edu.in email or an address on a Rishihood subdomain",
        ))
    }
}

fn validate_password(password: &str) -> Result<(), AppError> {
    if password.chars().count() < 8 {
        return Err(validation("Password must contain at least 8 characters"));
    }
    Ok(())
}

fn header_value(value: &str) -> Result<HeaderValue, AppError> {
    HeaderValue::from_str(value).map_err(|_| AppError::internal("Cookie could not be created"))
}

fn clear_session_cookie(state: &AppState) -> String {
    let secure = if state.config.app_env == "production" {
        "; Secure"
    } else {
        ""
    };
    format!("nb_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
}

fn validation(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

fn invalid_token() -> AppError {
    AppError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_TOKEN",
        "This link is invalid or has expired",
    )
}

fn account_pending() -> AppError {
    AppError::new(
        StatusCode::FORBIDDEN,
        "ACCOUNT_PENDING",
        "This account is waiting for invitation redemption",
    )
}

fn invalid_credentials() -> AppError {
    AppError::new(
        StatusCode::UNAUTHORIZED,
        "INVALID_CREDENTIALS",
        "Email or password is incorrect",
    )
}

fn forbidden(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::FORBIDDEN, "FORBIDDEN", message)
}

fn db_unavailable(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database operation failed")
}
