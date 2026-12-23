use axum::http::StatusCode;
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{cache::RedisStore, error::AppError};

/// Takes a shared lock on the member row and requires it to be ACTIVE.
///
/// Authentication checks the member before the transaction starts, so a deactivation that
/// commits in between would otherwise leave an inactive member holding a new loan or request.
/// `deactivate_member` locks the same row exclusively, which serialises the two.
pub async fn require_active_member_locked(
    tx: &mut Transaction<'_, Postgres>,
    member_id: Uuid,
) -> Result<(), AppError> {
    let status: Option<String> =
        sqlx::query_scalar("SELECT status::text FROM members WHERE id = $1 FOR SHARE")
            .bind(member_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|_| AppError::unavailable("Member lookup failed"))?;
    if status.as_deref() == Some("ACTIVE") {
        return Ok(());
    }
    Err(AppError::new(
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
        "This member is no longer active",
    ))
}

pub async fn create_member(
    tx: &mut Transaction<'_, Postgres>,
    name: &str,
    student_id: &str,
    email: Option<&str>,
    actor: Uuid,
) -> Result<Uuid, AppError> {
    let name = validate_name(name)?;
    let student_id = normalize_student_id(student_id)?;
    let email = normalize_email(email)?;
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM members WHERE student_id = $1 OR ($2::text IS NOT NULL AND email = $2))",
    )
    .bind(&student_id)
    .bind(&email)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error)?;
    if duplicate {
        return Err(conflict(
            "A member with this student ID or email already exists",
        ));
    }
    let member_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO members (id, name, student_id, email, status) VALUES ($1, $2, $3, $4, 'ACTIVE')",
    )
    .bind(member_id)
    .bind(&name)
    .bind(&student_id)
    .bind(&email)
    .execute(&mut **tx)
    .await
    .map_err(db_or_conflict)?;
    write_audit(
        tx,
        actor,
        "MEMBER_CREATED",
        &format!("members:{member_id}"),
        json!({ "studentId": student_id, "email": email }),
    )
    .await?;
    Ok(member_id)
}

pub async fn update_member(
    tx: &mut Transaction<'_, Postgres>,
    member_id: Uuid,
    name: &str,
    student_id: &str,
    email: Option<&str>,
    actor: Uuid,
) -> Result<(), AppError> {
    let name = validate_name(name)?;
    let student_id = normalize_student_id(student_id)?;
    let email = normalize_email(email)?;
    let current: Option<String> =
        sqlx::query_scalar("SELECT status::text FROM members WHERE id = $1 FOR UPDATE")
            .bind(member_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_error)?;
    let Some(status) = current else {
        return Err(not_found("Member not found"));
    };
    if status != "ACTIVE" {
        return Err(conflict("Inactive members cannot be edited"));
    }
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM members WHERE id <> $1 AND (student_id = $2 OR ($3::text IS NOT NULL AND email = $3)))",
    )
    .bind(member_id)
    .bind(&student_id)
    .bind(&email)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error)?;
    if duplicate {
        return Err(conflict(
            "A member with this student ID or email already exists",
        ));
    }
    sqlx::query(
        "UPDATE members SET name = $2, student_id = $3, email = $4, updated_at = now() WHERE id = $1",
    )
    .bind(member_id)
    .bind(&name)
    .bind(&student_id)
    .bind(&email)
    .execute(&mut **tx)
    .await
    .map_err(db_or_conflict)?;
    write_audit(
        tx,
        actor,
        "MEMBER_UPDATED",
        &format!("members:{member_id}"),
        json!({ "studentId": student_id, "email": email }),
    )
    .await
}

pub async fn deactivate_member(
    pool: &PgPool,
    redis: &RedisStore,
    member_id: Uuid,
    actor: Uuid,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await.map_err(db_error)?;
    let member_status: Option<String> =
        sqlx::query_scalar("SELECT status::text FROM members WHERE id = $1 FOR UPDATE")
            .bind(member_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
    let Some(member_status) = member_status else {
        return Err(not_found("Member not found"));
    };
    let blocked: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM checkouts co JOIN checkout_items ci ON ci.checkout_id = co.id \
            WHERE co.member_id = $1 AND co.status = 'OPEN' \
              AND ci.checked_out_quantity > ci.returned_working_quantity + ci.returned_damaged_quantity + ci.written_off_quantity \
         ) OR EXISTS( \
            SELECT 1 FROM return_entries re \
            JOIN checkout_items ci ON ci.id = re.checkout_item_id \
            JOIN checkouts co ON co.id = ci.checkout_id \
            JOIN components c ON c.id = ci.component_id \
            WHERE co.member_id = $1 AND c.storage_type = 'LOCKED' AND re.status = 'PENDING' \
         )",
    )
    .bind(member_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error)?;
    if blocked {
        return Err(conflict(
            "Member has open loans or a pending locked return that must be settled first",
        ));
    }
    let linked_users: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM user_accounts WHERE member_id = $1 ORDER BY id FOR UPDATE",
    )
    .bind(member_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_error)?;
    sqlx::query("UPDATE members SET status = 'INACTIVE', updated_at = now() WHERE id = $1")
        .bind(member_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    sqlx::query(
        "UPDATE requests SET status = 'CANCELLED' WHERE member_id = $1 AND status = 'PENDING'",
    )
    .bind(member_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    sqlx::query("UPDATE user_accounts SET account_status = 'DISABLED', updated_at = now() WHERE member_id = $1")
        .bind(member_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    if member_status == "ACTIVE" {
        write_audit(
            &mut tx,
            actor,
            "MEMBER_DEACTIVATED",
            &format!("members:{member_id}"),
            json!({ "linkedAccounts": linked_users.len() }),
        )
        .await?;
    }
    tx.commit().await.map_err(db_error)?;

    for user_id in linked_users {
        redis
            .revoke_all_user_sessions(user_id)
            .await
            .map_err(|_| AppError::unavailable("Session store is unavailable"))?;
    }
    redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))?;
    Ok(())
}

fn normalize_student_id(value: &str) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 80 || value.chars().any(char::is_control) {
        return Err(validation(
            "Student ID must contain 1 to 80 valid characters",
        ));
    }
    Ok(value.to_owned())
}

fn normalize_email(value: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let email = value.to_lowercase();
    if email.len() > 254
        || !email.contains('@')
        || email.starts_with('@')
        || email.ends_with('@')
        || email.chars().any(char::is_control)
    {
        return Err(validation("Enter a valid email address"));
    }
    Ok(Some(email))
}

fn validate_name(value: &str) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 120 || value.chars().any(char::is_control) {
        return Err(validation("Name must contain 1 to 120 valid characters"));
    }
    Ok(value.to_owned())
}

async fn write_audit(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    action: &str,
    target: &str,
    metadata: serde_json::Value,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO audit_logs (id, actor_type, actor_id, action, target, metadata) \
         VALUES ($1, 'ADMIN', $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(actor.to_string())
    .bind(action)
    .bind(target)
    .bind(metadata)
    .execute(&mut **tx)
    .await
    .map_err(db_error)?;
    Ok(())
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

fn db_or_conflict(error: sqlx::Error) -> AppError {
    if error
        .as_database_error()
        .is_some_and(|database| database.code().as_deref() == Some("23505"))
    {
        conflict("A member already uses this identifier")
    } else {
        db_error(error)
    }
}
