use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyAuthentication, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, Webauthn, WebauthnBuilder,
};

use crate::{
    AppState, auth::sessions::require_auth, error::AppError, routes::auth::create_session_cookie,
};

#[derive(Serialize, Deserialize)]
struct RegistrationState {
    user_id: Uuid,
    label: String,
    state: PasskeyRegistration,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum AuthenticationState {
    Known {
        user_id: Uuid,
        state: PasskeyAuthentication,
    },
    Discoverable {
        state: DiscoverableAuthentication,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RegistrationStartBody {
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RegistrationFinishBody {
    ceremony_id: String,
    credential: Value,
    label: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct AuthenticationStartBody {
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuthenticationFinishBody {
    ceremony_id: String,
    credential: Value,
}

#[derive(Deserialize)]
pub(crate) struct RenamePasskeyBody {
    label: String,
}

pub fn build_webauthn(app_base_url: &str) -> Result<Webauthn, AppError> {
    let origin = Url::parse(app_base_url)
        .map_err(|_| AppError::internal("APP_BASE_URL is not a valid WebAuthn origin"))?;
    if origin.scheme() != "https" && origin.host_str() != Some("localhost") {
        return Err(AppError::internal(
            "WebAuthn requires HTTPS outside localhost",
        ));
    }
    let rp_id = origin
        .domain()
        .or_else(|| origin.host_str())
        .ok_or_else(|| AppError::internal("APP_BASE_URL must include a host"))?
        .to_owned();
    WebauthnBuilder::new(&rp_id, &origin)
        .map_err(|_| AppError::internal("WebAuthn relying party configuration is invalid"))?
        .rp_name("NewtonBotics Lab")
        .build()
        .map_err(|_| AppError::internal("WebAuthn could not be initialized"))
}

pub(crate) async fn register_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<RegistrationStartBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    if actor.account_status == "INVITED" {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "ACCOUNT_PENDING",
            "Redeem your invitation before registering a passkey",
        ));
    }
    let label = body
        .label
        .unwrap_or_else(|| "Passkey".into())
        .trim()
        .to_owned();
    if label.is_empty() || label.chars().count() > 80 {
        return Err(validation(
            "Passkey label must be between 1 and 80 characters",
        ));
    }
    let existing_ids: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT credential_id FROM passkey_credentials WHERE user_id = $1")
            .bind(actor.user_id)
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)?;
    let (challenge, registration) = state
        .webauthn
        .start_passkey_registration(
            actor.user_id,
            &actor.email,
            if actor.name.is_empty() {
                &actor.email
            } else {
                &actor.name
            },
            Some(existing_ids),
        )
        .map_err(|_| validation("Passkey registration could not start"))?;
    let ceremony_id = Uuid::new_v4().to_string();
    state
        .redis
        .put_ephemeral_json(
            &format!("webauthn:{ceremony_id}"),
            &RegistrationState {
                user_id: actor.user_id,
                label,
                state: registration,
            },
            300,
        )
        .await
        .map_err(|_| AppError::unavailable("Challenge store is unavailable"))?;
    Ok(Json(
        json!({ "ceremonyId": ceremony_id, "challenge": challenge }),
    ))
}

pub(crate) async fn register_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<RegistrationFinishBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let ceremony: RegistrationState = state
        .redis
        .take_ephemeral_json(&format!("webauthn:{}", body.ceremony_id))
        .await
        .map_err(|_| AppError::unavailable("Challenge store is unavailable"))?
        .ok_or_else(invalid_ceremony)?;
    if ceremony.user_id != actor.user_id {
        return Err(invalid_ceremony());
    }
    let credential: RegisterPublicKeyCredential = serde_json::from_value(body.credential)
        .map_err(|_| validation("Invalid passkey credential"))?;
    let passkey = state
        .webauthn
        .finish_passkey_registration(&credential, &ceremony.state)
        .map_err(|_| validation("Passkey could not be verified"))?;
    let passkey_bytes = serde_json::to_vec(&passkey)
        .map_err(|_| AppError::internal("Passkey could not be stored"))?;
    let id = Uuid::new_v4();
    let label = body.label.unwrap_or(ceremony.label).trim().to_owned();
    if label.is_empty() || label.chars().count() > 80 {
        return Err(validation(
            "Passkey label must be between 1 and 80 characters",
        ));
    }
    sqlx::query(
        "INSERT INTO passkey_credentials (id, user_id, credential_id, public_key_cbor, counter, transports, label) \
         VALUES ($1, $2, $3, $4, 0, '{}', $5)",
    )
    .bind(id)
    .bind(actor.user_id)
    .bind(passkey.cred_id())
    .bind(passkey_bytes)
    .bind(&label)
    .execute(&state.pool)
    .await
    .map_err(|_| AppError::new(StatusCode::CONFLICT, "STATE_CONFLICT", "This passkey is already registered"))?;
    Ok(Json(json!({ "id": id, "label": label })))
}

pub(crate) async fn login_start(
    State(state): State<AppState>,
    ip: crate::auth::throttle::ClientIp,
    body: Result<Json<AuthenticationStartBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    crate::auth::throttle::enforce(&state, &ip, "passkey-login-ip", None, 0).await?;
    let (challenge, auth_state) = if let Some(email) = body.email {
        let email = email.trim().to_lowercase();
        state
            .redis
            .check_rate_limit("passkey-login", &email, 10, 900)
            .await?;
        let user = sqlx::query_as::<_, (Uuid, bool, String)>(
            "SELECT id, email_verified, account_status::text FROM user_accounts WHERE email = $1",
        )
        .bind(email)
        .fetch_optional(&state.pool)
        .await
        .map_err(db_error)?
        .filter(|(_, email_verified, status)| {
            *email_verified
                && matches!(
                    status.as_str(),
                    "ACTIVE" | "ONBOARDING" | "PENDING_APPROVAL" | "REJECTED"
                )
        })
        .ok_or_else(invalid_credentials)?;
        let rows: Vec<(Vec<u8>,)> =
            sqlx::query_as("SELECT public_key_cbor FROM passkey_credentials WHERE user_id = $1")
                .bind(user.0)
                .fetch_all(&state.pool)
                .await
                .map_err(db_error)?;
        let passkeys = rows
            .into_iter()
            .map(|(bytes,)| {
                serde_json::from_slice::<Passkey>(&bytes)
                    .map_err(|_| AppError::internal("Stored passkey is invalid"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if passkeys.is_empty() {
            return Err(invalid_credentials());
        }
        let (challenge, registration) = state
            .webauthn
            .start_passkey_authentication(&passkeys)
            .map_err(|_| invalid_credentials())?;
        (
            challenge,
            AuthenticationState::Known {
                user_id: user.0,
                state: registration,
            },
        )
    } else {
        let (challenge, registration) = state
            .webauthn
            .start_discoverable_authentication()
            .map_err(|_| validation("Passkey sign-in could not start"))?;
        (
            challenge,
            AuthenticationState::Discoverable {
                state: registration,
            },
        )
    };
    let ceremony_id = Uuid::new_v4().to_string();
    state
        .redis
        .put_ephemeral_json(&format!("webauthn:{ceremony_id}"), &auth_state, 300)
        .await
        .map_err(|_| AppError::unavailable("Challenge store is unavailable"))?;
    Ok(Json(
        json!({ "ceremonyId": ceremony_id, "challenge": challenge }),
    ))
}

pub(crate) async fn login_finish(
    State(state): State<AppState>,
    ip: crate::auth::throttle::ClientIp,
    headers: HeaderMap,
    body: Result<Json<AuthenticationFinishBody>, JsonRejection>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let ceremony: AuthenticationState = state
        .redis
        .take_ephemeral_json(&format!("webauthn:{}", body.ceremony_id))
        .await
        .map_err(|_| AppError::unavailable("Challenge store is unavailable"))?
        .ok_or_else(invalid_ceremony)?;
    let credential: PublicKeyCredential = serde_json::from_value(body.credential)
        .map_err(|_| validation("Invalid passkey credential"))?;
    let (user_id, passkey_id, mut passkey, result) = match ceremony {
        AuthenticationState::Known {
            user_id,
            state: ceremony_state,
        } => {
            let rows: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(
                "SELECT id, public_key_cbor FROM passkey_credentials WHERE user_id = $1",
            )
            .bind(user_id)
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)?;
            let mut credentials = Vec::new();
            let mut target = None;
            for (id, bytes) in rows {
                let key: Passkey = serde_json::from_slice(&bytes)
                    .map_err(|_| AppError::internal("Stored passkey is invalid"))?;
                if key.cred_id().as_slice() == credential.get_credential_id() {
                    target = Some((id, key.clone()));
                }
                credentials.push(key);
            }
            let (id, key) = target.ok_or_else(invalid_credentials)?;
            let result = state
                .webauthn
                .finish_passkey_authentication(&credential, &ceremony_state)
                .map_err(|_| invalid_credentials())?;
            (user_id, id, key, result)
        }
        AuthenticationState::Discoverable {
            state: ceremony_state,
        } => {
            let (user_id, credential_id) = state
                .webauthn
                .identify_discoverable_authentication(&credential)
                .map_err(|_| invalid_credentials())?;
            let row = sqlx::query_as::<_, (Uuid, Vec<u8>, bool, String)>(
                "SELECT p.id, p.public_key_cbor, u.email_verified, u.account_status::text \
                 FROM passkey_credentials p JOIN user_accounts u ON u.id = p.user_id \
                 WHERE p.user_id = $1 AND p.credential_id = $2",
            )
            .bind(user_id)
            .bind(credential_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(db_error)?
            .filter(|(_, _, verified, status)| {
                *verified
                    && matches!(
                        status.as_str(),
                        "ACTIVE" | "ONBOARDING" | "PENDING_APPROVAL" | "REJECTED"
                    )
            })
            .ok_or_else(invalid_credentials)?;
            let key: Passkey = serde_json::from_slice(&row.1)
                .map_err(|_| AppError::internal("Stored passkey is invalid"))?;
            let result = state
                .webauthn
                .finish_discoverable_authentication_v2(&credential, ceremony_state, &key)
                .map_err(|_| invalid_credentials())?;
            (user_id, row.0, key, result)
        }
    };
    if passkey.update_credential(&result).is_none() {
        return Err(invalid_credentials());
    }
    let eligible: bool = sqlx::query_scalar(
        "SELECT email_verified AND account_status IN ('ACTIVE', 'ONBOARDING', 'PENDING_APPROVAL', 'REJECTED') \
         FROM user_accounts WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(db_error)?
    .unwrap_or(false);
    if !eligible {
        return Err(invalid_credentials());
    }
    let bytes = serde_json::to_vec(&passkey)
        .map_err(|_| AppError::internal("Passkey could not be stored"))?;
    sqlx::query("UPDATE passkey_credentials SET public_key_cbor = $2, counter = $3, last_used_at = now() WHERE id = $1")
        .bind(passkey_id)
        .bind(bytes)
        .bind(i64::from(result.counter()))
        .execute(&state.pool)
        .await
        .map_err(db_error)?;
    let cookie = create_session_cookie(&state, user_id, &headers, &ip.0).await?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie)
            .map_err(|_| AppError::internal("Cookie could not be created"))?,
    );
    Ok((StatusCode::OK, headers, Json(json!({ "ok": true }))))
}

pub(crate) async fn delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(passkey_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let result = sqlx::query("DELETE FROM passkey_credentials WHERE id = $1 AND user_id = $2")
        .bind(passkey_id)
        .bind(actor.user_id)
        .execute(&state.pool)
        .await
        .map_err(db_error)?;
    if result.rows_affected() == 0 {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Passkey not found",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(passkey_id): Path<Uuid>,
    body: Result<Json<RenamePasskeyBody>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    let label = body.label.trim();
    if label.is_empty() || label.chars().count() > 80 {
        return Err(validation(
            "Passkey label must be between 1 and 80 characters",
        ));
    }
    let result =
        sqlx::query("UPDATE passkey_credentials SET label = $3 WHERE id = $1 AND user_id = $2")
            .bind(passkey_id)
            .bind(actor.user_id)
            .bind(label)
            .execute(&state.pool)
            .await
            .map_err(db_error)?;
    if result.rows_affected() == 0 {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Passkey not found",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn validation(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

fn invalid_ceremony() -> AppError {
    AppError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_TOKEN",
        "This passkey ceremony is invalid or expired",
    )
}

fn invalid_credentials() -> AppError {
    AppError::new(
        StatusCode::UNAUTHORIZED,
        "INVALID_CREDENTIALS",
        "Passkey could not be verified",
    )
}

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database operation failed")
}
