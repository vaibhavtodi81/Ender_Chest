use axum::{http::HeaderMap, http::StatusCode};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{cache::RedisStore, error::AppError};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthActor {
    pub user_id: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
    pub account_status: String,
    pub member_id: Option<Uuid>,
}

pub fn session_token(headers: &HeaderMap) -> Option<String> {
    cookie_value(headers, "nb_session")
}

pub fn session_token_hash(headers: &HeaderMap) -> Option<String> {
    session_token(headers).map(|raw| super::tokens::hash_token(&raw))
}

/// The non-empty value of cookie `name`, if the request carries it.
pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(';'))
        .map(str::trim)
        .find_map(|cookie| {
            cookie
                .strip_prefix(prefix.as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
}

pub async fn require_auth(
    headers: &HeaderMap,
    pool: &PgPool,
    redis: &RedisStore,
) -> Result<AuthActor, AppError> {
    let raw_token = session_token(headers).ok_or_else(unauthenticated)?;
    let token_hash = super::tokens::hash_token(&raw_token);
    let user_id = redis
        .get_user_session(&token_hash)
        .await
        .map_err(|_| AppError::unavailable("Session store is unavailable"))?
        .ok_or_else(unauthenticated)?;
    let row = sqlx::query_as::<_, (Uuid, String, String, String, String, Option<Uuid>)>(
        "SELECT id, email, name, role::text, account_status::text, member_id \
         FROM user_accounts WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| AppError::unavailable("Account lookup failed"))?;
    let Some((user_id, email, name, role, account_status, member_id)) = row else {
        let _ = redis.delete_user_session(&token_hash, user_id).await;
        return Err(unauthenticated());
    };
    if account_status == "DISABLED" {
        let _ = redis.revoke_all_user_sessions(user_id).await;
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "This account is disabled",
        ));
    }
    let _ = redis.touch_user_session(&token_hash).await;
    Ok(AuthActor {
        user_id,
        email,
        name,
        role,
        account_status,
        member_id,
    })
}

pub fn require_active_auth(actor: &AuthActor) -> Result<(), AppError> {
    match actor.account_status.as_str() {
        "ACTIVE" => Ok(()),
        "ONBOARDING" | "PENDING_APPROVAL" | "INVITED" => Err(AppError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_PENDING",
            "Complete onboarding or wait for account approval",
        )),
        "REJECTED" => Err(AppError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_REJECTED",
            "This account was not approved",
        )),
        _ => Err(AppError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "This account cannot access the requested resource",
        )),
    }
}

fn unauthenticated() -> AppError {
    AppError::new(
        StatusCode::UNAUTHORIZED,
        "UNAUTHENTICATED",
        "Sign in to continue",
    )
}
