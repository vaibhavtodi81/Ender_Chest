use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    AppState,
    auth::{
        rbac::{Role, require_role},
        sessions::require_auth,
    },
    error::AppError,
    routes::catalog,
    services::returns::{
        self, ReturnCondition, ReturnEntryReceipt, ReturnLineInput, ReturnReceipt,
    },
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReturnSubmissionInput {
    lines: Vec<ReturnLineInput>,
    idempotency_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcceptReturnInput {
    working_quantity: i32,
    damaged_quantity: i32,
    note: Option<String>,
    idempotency_key: String,
}

#[derive(Deserialize)]
struct RejectReturnInput {
    reason: String,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/returns", post(record_open_return))
        .route("/api/returns/locked", post(submit_locked_return))
        .route("/api/me/returns", get(member_return_list))
        .route("/api/admin/returns", get(admin_return_list))
        .route("/api/admin/returns/{id}/accept", post(accept_locked_return))
        .route("/api/admin/returns/{id}/reject", post(reject_locked_return))
}

async fn record_open_return(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ReturnSubmissionInput>, JsonRejection>,
) -> Result<(StatusCode, Json<ReturnReceipt>), AppError> {
    let member_id = catalog::require_member_id(&headers, &state.pool, &state.redis).await?;
    let Json(input) = body.map_err(|_| validation("Invalid return request"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt =
        returns::record_open_return(&mut tx, member_id, input.lines, &input.idempotency_key)
            .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok((StatusCode::CREATED, Json(receipt)))
}

async fn submit_locked_return(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ReturnSubmissionInput>, JsonRejection>,
) -> Result<(StatusCode, Json<ReturnReceipt>), AppError> {
    let member_id = catalog::require_member_id(&headers, &state.pool, &state.redis).await?;
    let Json(input) = body.map_err(|_| validation("Invalid return request"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt =
        returns::submit_locked_return(&mut tx, member_id, input.lines, &input.idempotency_key)
            .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok((StatusCode::CREATED, Json(receipt)))
}

async fn member_return_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let member_id = match catalog::require_member_id(&headers, &state.pool, &state.redis).await {
        Ok(member_id) => member_id,
        Err(error) => return no_store(error.into_response()),
    };
    match returns::member_returns(&state.pool, member_id).await {
        Ok(value) => no_store((StatusCode::OK, Json(value)).into_response()),
        Err(error) => no_store(error.into_response()),
    }
}

async fn admin_return_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let actor = match require_auth(&headers, &state.pool, &state.redis).await {
        Ok(actor) => actor,
        Err(error) => return no_store(error.into_response()),
    };
    if let Err(error) = require_role(&actor, Role::Admin) {
        return no_store(error.into_response());
    }
    match returns::admin_returns(&state.pool).await {
        Ok(value) => no_store((StatusCode::OK, Json(value)).into_response()),
        Err(error) => no_store(error.into_response()),
    }
}

async fn accept_locked_return(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(return_id): Path<Uuid>,
    body: Result<Json<AcceptReturnInput>, JsonRejection>,
) -> Result<Json<ReturnEntryReceipt>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let Json(input) = body.map_err(|_| validation("Invalid return acceptance"))?;
    let condition = ReturnCondition {
        working_quantity: input.working_quantity,
        damaged_quantity: input.damaged_quantity,
        note: input.note,
    };
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt = returns::accept_locked_return(
        &mut tx,
        return_id,
        actor.user_id,
        actor.member_id,
        condition,
        &input.idempotency_key,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok(Json(receipt))
}

async fn reject_locked_return(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(return_id): Path<Uuid>,
    body: Result<Json<RejectReturnInput>, JsonRejection>,
) -> Result<Json<ReturnEntryReceipt>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let Json(input) = body.map_err(|_| validation("Invalid return rejection"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt =
        returns::reject_locked_return(&mut tx, return_id, actor.user_id, &input.reason).await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok(Json(receipt))
}

async fn invalidate_caches(state: &AppState) -> Result<(), AppError> {
    state
        .redis
        .cache_del("catalog")
        .await
        .map_err(|_| AppError::unavailable("Cache store is unavailable"))?;
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Cache store is unavailable"))?;
    Ok(())
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn validation(message: &str) -> AppError {
    AppError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Return operation could not be completed")
}
