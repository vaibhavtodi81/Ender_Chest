use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::get,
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
    },
    error::AppError,
    mailer::EmailMessage,
};

#[derive(Deserialize)]
struct SignupsQuery {
    status: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApproveBody {
    mode: String,
    existing_member_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct RejectBody {
    reason: String,
}

type SignupRow = (Uuid, String, Option<String>, Option<String>, DateTime<Utc>);
type MemberConflictRow = (Uuid, String, String, Option<String>);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/admin/signups", get(list))
        .route(
            "/api/admin/signups/{id}/approve",
            axum::routing::post(approve),
        )
        .route(
            "/api/admin/signups/{id}/reject",
            axum::routing::post(reject),
        )
}

async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SignupsQuery>,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if query
        .status
        .as_deref()
        .is_some_and(|status| status != "PENDING_APPROVAL")
    {
        return Err(validation("Only PENDING_APPROVAL signups can be listed"));
    }
    let rows: Vec<SignupRow> = sqlx::query_as(
        "SELECT id, email, pending_name, pending_student_id, created_at \
         FROM user_accounts WHERE account_status = 'PENDING_APPROVAL' \
         ORDER BY created_at, id LIMIT 1000",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    let mut signups = Vec::with_capacity(rows.len());
    for (id, email, pending_name, pending_student_id, created_at) in rows {
        let conflict = if let Some(student_id) = pending_student_id.as_deref() {
            sqlx::query_as::<_, MemberConflictRow>(
                "SELECT id, name, student_id, email FROM members WHERE student_id = $1",
            )
            .bind(student_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(db_error)?
            .map(|(id, name, student_id, email)| {
                json!({ "id": id, "name": name, "studentId": student_id, "email": email })
            })
        } else {
            None
        };
        signups.push(json!({
            "id": id,
            "email": email,
            "pendingName": pending_name,
            "pendingStudentId": pending_student_id,
            "createdAt": created_at,
            "conflictingMember": conflict,
        }));
    }
    Ok(Json(json!({ "signups": signups })))
}

async fn approve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<Uuid>,
    body: Result<Json<ApproveBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if !matches!(body.mode.as_str(), "create_new" | "link_existing") {
        return Err(validation(
            "Approval mode must be create_new or link_existing",
        ));
    }
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let signup: Option<(
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT email, pending_name, pending_student_id, account_status::text, google_sub \
             FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let Some((email, pending_name, pending_student_id, status, google_sub)) = signup else {
        return Err(not_found("Signup not found"));
    };
    if status != "PENDING_APPROVAL" {
        return Err(state_conflict("Signup is no longer awaiting approval"));
    }
    let name = pending_name
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| state_conflict("Signup is missing its pending name"))?;
    let student_id = pending_student_id
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| state_conflict("Signup is missing its pending student ID"))?;

    let member_id = match body.mode.as_str() {
        "create_new" => {
            if body.existing_member_id.is_some() {
                return Err(validation(
                    "existingMemberId is only valid in link_existing mode",
                ));
            }
            let conflict: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM members WHERE student_id = $1)")
                    .bind(&student_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db_error)?;
            if conflict {
                return Err(state_conflict(
                    "Student ID matches an existing member; select link_existing after review",
                ));
            }
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO members (id, name, student_id, email, status) \
                 VALUES ($1, $2, $3, $4, 'ACTIVE')",
            )
            .bind(id)
            .bind(&name)
            .bind(&student_id)
            .bind(&email)
            .execute(&mut *tx)
            .await
            .map_err(db_or_conflict)?;
            id
        }
        "link_existing" => {
            let existing_id = body
                .existing_member_id
                .ok_or_else(|| validation("existingMemberId is required in link_existing mode"))?;
            let existing: Option<(String, Option<String>, String)> = sqlx::query_as(
                "SELECT student_id, email, status::text FROM members WHERE id = $1 FOR UPDATE",
            )
            .bind(existing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
            let Some((existing_student_id, existing_email, member_status)) = existing else {
                return Err(not_found("Member not found"));
            };
            if member_status != "ACTIVE" || existing_student_id != student_id {
                return Err(state_conflict(
                    "Selected member must be active and match the submitted student ID",
                ));
            }
            if existing_email
                .as_deref()
                .is_some_and(|value| value != email)
            {
                return Err(state_conflict(
                    "Selected member already has a different email",
                ));
            }
            let already_linked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM user_accounts WHERE member_id = $1 AND id <> $2)",
            )
            .bind(existing_id)
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_error)?;
            if already_linked {
                return Err(state_conflict(
                    "Selected member is already linked to an account",
                ));
            }
            sqlx::query(
                "UPDATE members SET email = COALESCE(email, $2), updated_at = now() WHERE id = $1",
            )
            .bind(existing_id)
            .bind(&email)
            .execute(&mut *tx)
            .await
            .map_err(db_or_conflict)?;
            existing_id
        }
        _ => unreachable!(),
    };

    sqlx::query(
        "UPDATE user_accounts SET name = $2, member_id = $3, account_status = 'ACTIVE', \
         pending_name = NULL, pending_student_id = NULL, rejection_reason = NULL, updated_at = now() \
         WHERE id = $1",
    )
    .bind(user_id)
    .bind(&name)
    .bind(member_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    write_audit(
        &mut tx,
        actor.user_id,
        "SIGNUP_APPROVED",
        user_id,
        None,
        json!({ "mode": body.mode, "memberId": member_id }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;

    let email_sent = if google_sub.is_some() {
        false
    } else {
        state
            .mailer
            .send(EmailMessage {
                from: (!state.config.welcome_email_from.is_empty())
                    .then(|| state.config.welcome_email_from.clone()),
                to: email,
                subject: "Your NewtonBotics membership is approved".into(),
                text: "Your NewtonBotics account is active. Sign in to browse the lab inventory."
                    .into(),
                html: crate::email_templates::render_email_html(
                    "MEMBERSHIP APPROVED",
                    "Welcome to NewtonBotics Lab",
                    "<p style=\"margin:0;\">Your NewtonBotics account is now active. You can sign in to browse the lab inventory, check out open-shelf parts, and request locked components.</p>",
                    Some(("Open NewtonBotics", &state.config.app_base_url)),
                    "NewtonBotics Robotics Lab · Inventory System",
                ),
            })
            .await
            .map_err(|error| tracing::error!(%error, "approval email could not be delivered"))
            .is_ok()
    };
    Ok(Json(json!({
        "accountStatus": "ACTIVE",
        "memberId": member_id,
        "emailSent": email_sent,
    })))
}

async fn reject(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<Uuid>,
    body: Result<Json<RejectBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(validation(
            "Rejection reason must be between 1 and 500 characters",
        ));
    }
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let email: Option<(String, String)> = sqlx::query_as(
        "SELECT email, account_status::text FROM user_accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;
    let Some((email, status)) = email else {
        return Err(not_found("Signup not found"));
    };
    if status != "PENDING_APPROVAL" {
        return Err(state_conflict("Signup is no longer awaiting approval"));
    }
    sqlx::query(
        "UPDATE user_accounts SET account_status = 'REJECTED', rejection_reason = $2, updated_at = now() \
         WHERE id = $1",
    )
    .bind(user_id)
    .bind(reason)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    write_audit(
        &mut tx,
        actor.user_id,
        "SIGNUP_REJECTED",
        user_id,
        Some(reason),
        json!({}),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;

    let email_sent = state
        .mailer
        .send(EmailMessage {
            from: None,
            to: email,
            subject: "NewtonBotics onboarding needs an update".into(),
            text: format!("Your onboarding request was not approved yet: {reason}. Sign in to edit and resubmit your details."),
            html: crate::email_templates::render_email_html(
                "ONBOARDING UPDATE",
                "Your onboarding request needs an update",
                &format!(
                    "<p style=\"margin:0 0 12px;\">Your onboarding request was not approved yet:</p><p style=\"margin:0;padding:12px 14px;border-left:3px solid #b45309;background:#fef8ec;color:#16231f;\">{}</p>",
                    escape_html(reason)
                ),
                Some(("Update and resubmit", &state.config.app_base_url)),
                "Sign in to update your details and resubmit for approval.",
            ),
        })
        .await
        .map_err(|error| tracing::error!(%error, "rejection email could not be delivered"))
        .is_ok();
    Ok(Json(
        json!({ "accountStatus": "REJECTED", "emailSent": email_sent }),
    ))
}

async fn write_audit(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: Uuid,
    action: &str,
    user_id: Uuid,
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
    .bind(format!("user_accounts:{user_id}"))
    .bind(reason)
    .bind(metadata)
    .execute(&mut **tx)
    .await
    .map_err(db_error)?;
    Ok(())
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn validation(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

fn state_conflict(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::CONFLICT, "STATE_CONFLICT", message)
}

fn not_found(message: impl Into<String>) -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "NOT_FOUND", message)
}

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database operation failed")
}

fn db_or_conflict(error: sqlx::Error) -> AppError {
    if error
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
        == Some("23505")
    {
        state_conflict("A member or account identifier is already in use")
    } else {
        db_error(error)
    }
}

async fn invalidate_overview(state: &AppState) -> Result<(), AppError> {
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))
}
