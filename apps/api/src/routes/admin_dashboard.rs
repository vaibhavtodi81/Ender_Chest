use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{
    AppState,
    auth::{
        rbac::{Role, require_role},
        sessions::require_auth,
        tokens::generate_opaque_token,
    },
    error::AppError,
    mailer::EmailMessage,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPatch {
    default_loan_days: Option<i32>,
}

#[derive(Deserialize)]
struct InviteUserBody {
    email: String,
    name: String,
    role: String,
}

#[derive(Deserialize)]
struct UserPatchBody {
    role: Option<String>,
    disabled: Option<bool>,
}

#[derive(Deserialize)]
struct TestEmailBody {
    to: String,
}

type AdminUserRow = (Uuid, String, String, String, String, DateTime<Utc>);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/admin/overview", get(overview))
        .route(
            "/api/admin/settings",
            get(get_settings).patch(patch_settings),
        )
        .route("/api/admin/users", get(list_users).post(create_user))
        .route("/api/admin/users/{id}", patch(update_user))
        .route("/api/admin/users/{id}/invite/resend", post(resend_invite))
        .route("/api/admin/users/{id}/invite/cancel", post(cancel_invite))
        .route("/api/admin/test-email", post(test_email))
}

async fn overview(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if let Some(cached) = state
        .redis
        .cache_get::<Value>("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))?
    {
        return Ok(Json(cached));
    }

    let totals: (i64, i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(available), 0), COALESCE(SUM(borrowed), 0), \
         COALESCE(SUM(damaged), 0) FROM inventory_balances",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(db_error)?;
    let low_stock: Vec<(Uuid, String, String, String, i32, i32)> = sqlx::query_as(
        "SELECT c.id, c.name, cat.name, c.unit, COALESCE(b.available, 0), c.low_stock_threshold \
         FROM components c JOIN categories cat ON cat.id = c.category_id \
         LEFT JOIN inventory_balances b ON b.component_id = c.id \
         WHERE c.active AND cat.active AND c.low_stock_threshold > 0 \
         AND COALESCE(b.available, 0) <= c.low_stock_threshold \
         ORDER BY (c.low_stock_threshold - COALESCE(b.available, 0)) DESC, c.name, c.id",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    let pending_signups = count(
        &state.pool,
        "SELECT COUNT(*) FROM user_accounts WHERE account_status = 'PENDING_APPROVAL'",
    )
    .await?;
    let pending_requests = count(
        &state.pool,
        "SELECT COUNT(*) FROM requests WHERE status = 'PENDING'",
    )
    .await?;
    let pending_returns = count(
        &state.pool,
        "SELECT COUNT(*) FROM return_entries WHERE status = 'PENDING'",
    )
    .await?;
    let overdue_count = count(
        &state.pool,
        "SELECT COUNT(*) FROM checkout_items ci JOIN checkouts co ON co.id = ci.checkout_id \
         WHERE co.status = 'OPEN' AND co.due_at < now() \
         AND ci.checked_out_quantity > ci.returned_working_quantity + ci.returned_damaged_quantity + ci.written_off_quantity",
    )
    .await?;
    let unresolved_issues = count(
        &state.pool,
        "SELECT COUNT(*) FROM issue_reports WHERE status <> 'RESOLVED'",
    )
    .await?;
    let recent_activity: Vec<(
        Uuid,
        String,
        String,
        String,
        Option<String>,
        Value,
        DateTime<Utc>,
    )> = sqlx::query_as(
        "SELECT id, actor_type, actor_id, action, reason, metadata, created_at \
         FROM audit_logs ORDER BY created_at DESC, id DESC LIMIT 10",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    let response = json!({
        "totals": {
            "available": totals.0,
            "borrowed": totals.1,
            "damaged": totals.2,
        },
        "lowStock": low_stock.into_iter().map(|(id, name, category, unit, available, threshold)| json!({
            "componentId": id,
            "name": name,
            "category": category,
            "unit": unit,
            "available": available,
            "lowStockThreshold": threshold,
        })).collect::<Vec<_>>(),
        "pendingSignups": pending_signups,
        "pendingRequests": pending_requests,
        "pendingReturns": pending_returns,
        "overdueCount": overdue_count,
        "unresolvedIssues": unresolved_issues,
        "recentActivity": recent_activity.into_iter().map(|(id, actor_type, actor_id, action, reason, metadata, created_at)| json!({
            "id": id,
            "actorType": actor_type,
            "actorId": actor_id,
            "action": action,
            "reason": reason,
            "metadata": metadata,
            "createdAt": created_at,
        })).collect::<Vec<_>>(),
    });
    state
        .redis
        .cache_set("admin:overview", &response, Some(30))
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))?;
    Ok(Json(response))
}

async fn count(pool: &sqlx::PgPool, statement: &str) -> Result<i64, AppError> {
    sqlx::query_scalar(statement)
        .fetch_one(pool)
        .await
        .map_err(db_error)
}

async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    Ok(Json(read_settings(&state).await?))
}

async fn patch_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<SettingsPatch>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let default_loan_days = body
        .default_loan_days
        .ok_or_else(|| validation("Provide defaultLoanDays"))?;
    if !(1..=365).contains(&default_loan_days) {
        return Err(validation("defaultLoanDays must be between 1 and 365"));
    }
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    set_setting(&mut tx, "default_loan_days", default_loan_days).await?;
    write_audit(
        &mut tx,
        actor.user_id,
        "SETTINGS_UPDATED",
        "app_settings",
        None,
        json!({ "defaultLoanDays": default_loan_days }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(Json(read_settings(&state).await?))
}

async fn read_settings(state: &AppState) -> Result<Value, AppError> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = 'default_loan_days'")
            .fetch_optional(&state.pool)
            .await
            .map_err(db_error)?;
    let default_loan_days = value
        .ok_or_else(|| db_error(sqlx::Error::RowNotFound))?
        .parse::<i32>()
        .map_err(|_| db_error(sqlx::Error::RowNotFound))?;
    Ok(json!({
        "defaultLoanDays": default_loan_days,
    }))
}

async fn set_setting(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    value: i32,
) -> Result<(), AppError> {
    sqlx::query("UPDATE app_settings SET value = $2 WHERE key = $1")
        .bind(key)
        .bind(value.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db_error)?;
    Ok(())
}

async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let users: Vec<AdminUserRow> = sqlx::query_as(
        "SELECT id, email, name, role::text, account_status::text, created_at \
         FROM user_accounts WHERE role IN ('ADMIN', 'MEMBER') ORDER BY created_at, email, id LIMIT 1000",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    Ok(Json(
        json!({ "users": users.into_iter().map(user_json).collect::<Vec<_>>() }),
    ))
}

async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<InviteUserBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let email = crate::routes::auth::normalize_email(&body.email)?;
    crate::routes::auth::ensure_signup_email_domain(&email)?;
    let name = validate_name(&body.name)?;
    validate_invite_role(&body.role)?;
    let (raw_token, token_hash) = generate_opaque_token();
    let user_id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let inserted = sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
         VALUES ($1, $2, false, $3, $4::user_role, 'INVITED')",
    )
    .bind(user_id)
    .bind(&email)
    .bind(&name)
    .bind(&body.role)
    .execute(&mut *tx)
    .await;
    if let Err(error) = inserted {
        if is_unique_violation(&error) {
            return Err(conflict("An account with this email already exists"));
        }
        return Err(db_error(error));
    }
    insert_invite_token(&mut tx, user_id, &email, &token_hash).await?;
    write_audit(
        &mut tx,
        actor.user_id,
        "USER_INVITED",
        &format!("user_accounts:{user_id}"),
        None,
        json!({ "email": email, "role": body.role }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    let email_sent = send_invite(&state, &email, &raw_token).await;
    let user = sqlx::query_as::<_, AdminUserRow>(
        "SELECT id, email, name, role::text, account_status::text, created_at FROM user_accounts WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(db_error)?;
    let mut body = user_json(user);
    body["emailSent"] = json!(email_sent);
    Ok((StatusCode::CREATED, Json(body)))
}

async fn update_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<Uuid>,
    body: Result<Json<UserPatchBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if body.role.is_none() && body.disabled.is_none() {
        return Err(validation("Provide a role or disabled value"));
    }
    if let Some(role) = body.role.as_deref() {
        validate_invite_role(role)?;
    }
    if body.disabled == Some(false) {
        return Err(validation("Disabled accounts cannot be re-enabled here"));
    }
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT role::text, account_status::text FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let Some((current_role, current_status)) = row else {
        return Err(not_found("User not found"));
    };
    if !matches!(current_role.as_str(), "ADMIN" | "MEMBER") {
        return Err(not_found("User not found"));
    }
    let role = body.role.as_deref().unwrap_or(&current_role);
    if body.disabled == Some(true) && user_id == actor.user_id {
        return Err(conflict(
            "An administrator cannot disable their own account",
        ));
    }
    let status = if body.disabled == Some(true) {
        "DISABLED"
    } else {
        current_status.as_str()
    };
    sqlx::query(
        "UPDATE user_accounts SET role = $2::user_role, account_status = $3::account_status, updated_at = now() WHERE id = $1",
    )
    .bind(user_id)
    .bind(role)
    .bind(status)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    write_audit(
        &mut tx,
        actor.user_id,
        if body.disabled == Some(true) {
            "USER_DISABLED"
        } else {
            "USER_ROLE_UPDATED"
        },
        &format!("user_accounts:{user_id}"),
        None,
        json!({ "role": role, "accountStatus": status }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    if body.disabled == Some(true) {
        state
            .redis
            .revoke_all_user_sessions(user_id)
            .await
            .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    }
    let user = sqlx::query_as::<_, AdminUserRow>(
        "SELECT id, email, name, role::text, account_status::text, created_at FROM user_accounts WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(db_error)?;
    Ok(Json(user_json(user)))
}

async fn resend_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let (raw_token, token_hash) = generate_opaque_token();
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let account: Option<(String, String)> = sqlx::query_as(
        "SELECT email, account_status::text FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let Some((email, status)) = account else {
        return Err(not_found("User not found"));
    };
    if status != "INVITED" {
        return Err(conflict("Only an unused invitation can be resent"));
    }
    sqlx::query(
        "UPDATE auth_tokens SET used_at = now() WHERE user_id = $1 AND purpose = 'INVITE' AND used_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    insert_invite_token(&mut tx, user_id, &email, &token_hash).await?;
    write_audit(
        &mut tx,
        actor.user_id,
        "USER_INVITE_RESENT",
        &format!("user_accounts:{user_id}"),
        None,
        json!({ "email": email }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    let email_sent = send_invite(&state, &email, &raw_token).await;
    Ok(Json(json!({ "ok": true, "emailSent": email_sent })))
}

async fn cancel_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let account: Option<String> = sqlx::query_scalar(
        "SELECT account_status::text FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let Some(status) = account else {
        return Err(not_found("User not found"));
    };
    if status != "INVITED" {
        return Err(conflict("Only an unused invitation can be cancelled"));
    }
    sqlx::query(
        "UPDATE auth_tokens SET used_at = now() WHERE user_id = $1 AND purpose = 'INVITE' AND used_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    sqlx::query(
        "UPDATE user_accounts SET account_status = 'DISABLED', updated_at = now() WHERE id = $1",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    write_audit(
        &mut tx,
        actor.user_id,
        "USER_INVITE_CANCELLED",
        &format!("user_accounts:{user_id}"),
        None,
        Value::Null,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn test_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<TestEmailBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let email = crate::routes::auth::normalize_email(&body.to)?;
    state
        .mailer
        .send(EmailMessage {
            from: None,
            to: email.clone(),
            subject: "NewtonBotics test email".into(),
            text: "Your NewtonBotics email delivery is working.".into(),
            html: crate::email_templates::render_email_html(
                "SYSTEM CHECK",
                "Email delivery is working",
                "<p style=\"margin:0;\">Your NewtonBotics Lab Inventory email delivery is configured and working properly.</p>",
                None,
                "Sent from NewtonBotics Lab Inventory Settings.",
            ),
        })
        .await
        .map_err(|_| AppError::unavailable("Email delivery is unavailable"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    write_audit(
        &mut tx,
        actor.user_id,
        "TEST_EMAIL_SENT",
        "email",
        None,
        json!({ "to": email }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn insert_invite_token(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    email: &str,
    token_hash: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO auth_tokens (id, purpose, email, user_id, token_hash, expires_at) \
         VALUES ($1, 'INVITE', $2, $3, $4, now() + interval '24 hours')",
    )
    .bind(Uuid::new_v4())
    .bind(email)
    .bind(user_id)
    .bind(token_hash)
    .execute(&mut **tx)
    .await
    .map_err(db_error)?;
    Ok(())
}

/// The invitation is already committed, so a delivery failure is reported to the admin as
/// `emailSent: false` (they can resend) instead of failing a request that did change state.
async fn send_invite(state: &AppState, email: &str, raw_token: &str) -> bool {
    let link = format!(
        "{}/auth/invite?token={raw_token}",
        state.config.app_base_url.trim_end_matches('/')
    );
    state
        .mailer
        .send(EmailMessage {
            from: (!state.config.welcome_email_from.is_empty())
                .then(|| state.config.welcome_email_from.clone()),
            to: email.to_owned(),
            subject: "Your NewtonBotics account invitation".into(),
            text: format!(
                "Complete your NewtonBotics account setup: {link}\n\nThis link expires in 24 hours."
            ),
            html: crate::email_templates::render_email_html(
                "LAB INVITATION",
                "You're invited to NewtonBotics",
                "<p style=\"margin:0;\">An administrator invited you to NewtonBotics Lab Inventory. Set your password below to activate your account.</p>",
                Some(("Set your password", &link)),
                "This invitation link is single-use and expires in 24 hours.",
            ),
        })
        .await
        .map_err(|error| tracing::error!(%error, "invitation email could not be delivered"))
        .is_ok()
}

async fn write_audit(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: Uuid,
    action: &str,
    target: &str,
    reason: Option<&str>,
    metadata: Value,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO audit_logs (id, actor_type, actor_id, action, target, reason, metadata) \
         VALUES ($1, 'ADMIN', $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(actor_id.to_string())
    .bind(action)
    .bind(target)
    .bind(reason)
    .bind(metadata)
    .execute(&mut **tx)
    .await
    .map_err(db_error)?;
    Ok(())
}

fn user_json((id, email, name, role, account_status, created_at): AdminUserRow) -> Value {
    json!({ "id": id, "email": email, "name": name, "role": role, "accountStatus": account_status, "createdAt": created_at })
}

fn validate_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(validation("Name must contain between 1 and 120 characters"));
    }
    Ok(name.to_owned())
}

fn validate_invite_role(role: &str) -> Result<(), AppError> {
    if matches!(role, "ADMIN" | "MEMBER") {
        Ok(())
    } else {
        Err(validation("Invited role must be ADMIN or MEMBER"))
    }
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.code().as_deref() == Some("23505"))
}

fn validation(message: &str) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

fn conflict(message: &str) -> AppError {
    AppError::new(StatusCode::CONFLICT, "STATE_CONFLICT", message)
}

fn not_found(message: &str) -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "NOT_FOUND", message)
}

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database is unavailable")
}

async fn invalidate_overview(state: &AppState) -> Result<(), AppError> {
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))
}
