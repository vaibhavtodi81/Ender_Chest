use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    AppState,
    auth::{
        rbac::{Role, require_role},
        sessions::require_auth,
    },
    error::AppError,
    services::members,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemberCreateBody {
    name: String,
    student_id: String,
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemberPatchBody {
    name: Option<String>,
    student_id: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
struct MembersQuery {
    search: Option<String>,
    status: Option<String>,
}

type MemberListRow = (
    Uuid,
    String,
    String,
    Option<String>,
    String,
    DateTime<Utc>,
    i64,
);
type MemberRow = (Uuid, String, String, Option<String>, String, DateTime<Utc>);
type CheckoutRow = (Uuid, String, String, DateTime<Utc>, DateTime<Utc>);
type CheckoutItemRow = (Uuid, String, String, i32, i32, i32, i32, i32);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/admin/members", get(list_members).post(create_member))
        .route(
            "/api/admin/members/{id}",
            get(get_member).patch(update_member),
        )
        .route(
            "/api/admin/members/{id}/deactivate",
            post(deactivate_member),
        )
}

async fn list_members(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<MembersQuery>,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let search = query
        .search
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let status = query
        .status
        .map(|value| value.to_uppercase())
        .filter(|value| !value.is_empty());
    if status
        .as_deref()
        .is_some_and(|value| !matches!(value, "ACTIVE" | "INACTIVE"))
    {
        return Err(validation("Member status must be ACTIVE or INACTIVE"));
    }
    let rows: Vec<MemberListRow> = sqlx::query_as(
        "SELECT m.id, m.name, m.student_id, m.email, m.status::text, m.created_at, \
         (SELECT COUNT(*) FROM checkouts co JOIN checkout_items ci ON ci.checkout_id = co.id \
          WHERE co.member_id = m.id AND co.status = 'OPEN' \
          AND ci.checked_out_quantity > ci.returned_working_quantity + ci.returned_damaged_quantity + ci.written_off_quantity) \
         FROM members m \
         WHERE ($1::text IS NULL OR m.name ILIKE '%' || $1 || '%' OR m.student_id ILIKE '%' || $1 || '%' OR m.email ILIKE '%' || $1 || '%') \
         AND ($2::text IS NULL OR m.status::text = $2) \
         ORDER BY m.status, m.name, m.student_id, m.id LIMIT 1000",
    )
    .bind(search)
    .bind(status)
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    Ok(Json(
        json!({ "members": rows.into_iter().map(|(id, name, student_id, email, status, created_at, open_loans)| json!({
        "id": id,
        "name": name,
        "studentId": student_id,
        "email": email,
        "status": status,
        "createdAt": created_at,
        "openLoans": open_loans,
    })).collect::<Vec<_>>() }),
    ))
}

async fn get_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(member_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let member: Option<MemberRow> = sqlx::query_as(
        "SELECT id, name, student_id, email, status::text, created_at FROM members WHERE id = $1",
    )
    .bind(member_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(db_error)?;
    let Some((id, name, student_id, email, status, created_at)) = member else {
        return Err(not_found("Member not found"));
    };
    let checkouts: Vec<CheckoutRow> = sqlx::query_as(
        "SELECT id, reference, status::text, due_at, created_at FROM checkouts WHERE member_id = $1 ORDER BY created_at DESC, id LIMIT 200",
    )
    .bind(member_id)
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    let checkout_ids: Vec<Uuid> = checkouts.iter().map(|checkout| checkout.0).collect();
    let item_rows: Vec<(Uuid, CheckoutItemRow)> = sqlx::query_as::<_, (Uuid, Uuid, String, String, i32, i32, i32, i32, i32)>(
        "SELECT ci.checkout_id, ci.id, c.name, c.unit, ci.checked_out_quantity, ci.returned_working_quantity, \
         ci.returned_damaged_quantity, ci.written_off_quantity, \
         (ci.checked_out_quantity - ci.returned_working_quantity - ci.returned_damaged_quantity - ci.written_off_quantity)::int \
         FROM checkout_items ci JOIN components c ON c.id = ci.component_id WHERE ci.checkout_id = ANY($1) ORDER BY c.name, ci.id",
    )
    .bind(&checkout_ids)
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?
    .into_iter()
    .map(|(checkout_id, id, name, unit, out, working, damaged, written_off, outstanding)| {
        (checkout_id, (id, name, unit, out, working, damaged, written_off, outstanding))
    })
    .collect();
    let mut items_by_checkout: std::collections::HashMap<Uuid, Vec<CheckoutItemRow>> =
        std::collections::HashMap::new();
    for (checkout_id, item) in item_rows {
        items_by_checkout.entry(checkout_id).or_default().push(item);
    }
    let mut history = Vec::with_capacity(checkouts.len());
    for (checkout_id, reference, checkout_status, due_at, checkout_created_at) in checkouts {
        let items = items_by_checkout.remove(&checkout_id).unwrap_or_default();
        history.push(json!({
            "id": checkout_id,
            "reference": reference,
            "status": checkout_status,
            "dueAt": due_at,
            "createdAt": checkout_created_at,
            "items": items.into_iter().map(|(id, component, unit, checked_out, returned_working, returned_damaged, written_off, outstanding)| json!({
                "id": id,
                "component": component,
                "unit": unit,
                "checkedOutQuantity": checked_out,
                "returnedWorkingQuantity": returned_working,
                "returnedDamagedQuantity": returned_damaged,
                "writtenOffQuantity": written_off,
                "outstandingQuantity": outstanding,
            })).collect::<Vec<_>>(),
        }));
    }
    Ok(Json(json!({
        "member": { "id": id, "name": name, "studentId": student_id, "email": email, "status": status, "createdAt": created_at },
        "history": history,
    })))
}

async fn create_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<MemberCreateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let member_id = members::create_member(
        &mut tx,
        &body.name,
        &body.student_id,
        body.email.as_deref(),
        actor.user_id,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok((
        StatusCode::CREATED,
        Json(get_member_value(&state, member_id).await?),
    ))
}

async fn update_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(member_id): Path<Uuid>,
    body: Result<Json<MemberPatchBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if body.name.is_none() && body.student_id.is_none() && body.email.is_none() {
        return Err(validation("Provide a name, student ID, or email"));
    }
    let current: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT name, student_id, email FROM members WHERE id = $1")
            .bind(member_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(db_error)?;
    let Some((name, student_id, email)) = current else {
        return Err(not_found("Member not found"));
    };
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    members::update_member(
        &mut tx,
        member_id,
        body.name.as_deref().unwrap_or(&name),
        body.student_id.as_deref().unwrap_or(&student_id),
        body.email.as_deref().or(email.as_deref()),
        actor.user_id,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(Json(get_member_value(&state, member_id).await?))
}

async fn deactivate_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(member_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    members::deactivate_member(&state.pool, &state.redis, member_id, actor.user_id).await?;
    Ok(Json(json!({ "id": member_id, "status": "INACTIVE" })))
}

async fn get_member_value(state: &AppState, member_id: Uuid) -> Result<Value, AppError> {
    let row: Option<MemberRow> = sqlx::query_as(
        "SELECT id, name, student_id, email, status::text, created_at FROM members WHERE id = $1",
    )
    .bind(member_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(db_error)?;
    let Some((id, name, student_id, email, status, created_at)) = row else {
        return Err(not_found("Member not found"));
    };
    Ok(
        json!({ "id": id, "name": name, "studentId": student_id, "email": email, "status": status, "createdAt": created_at }),
    )
}

async fn invalidate_overview(state: &AppState) -> Result<(), AppError> {
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))
}

fn validation(message: &str) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

fn not_found(message: &str) -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "NOT_FOUND", message)
}

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database is unavailable")
}
