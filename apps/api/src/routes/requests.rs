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
    services::requests::{self, ConfirmOptions, RequestLineInput},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestInput {
    lines: Vec<RequestLineInput>,
    idempotency_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmInput {
    idempotency_key: String,
    #[serde(default)]
    override_overdue: bool,
    override_reason: Option<String>,
}

#[derive(Deserialize)]
struct RejectInput {
    reason: String,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/requests", post(create_request))
        .route("/api/me/requests", get(member_request_list))
        .route("/api/requests/{id}/cancel", post(cancel_request))
        .route("/api/admin/requests", get(admin_request_list))
        .route("/api/admin/requests/{id}/confirm", post(confirm_handover))
        .route("/api/admin/requests/{id}/reject", post(reject_request))
}

async fn create_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<RequestInput>, JsonRejection>,
) -> Result<Response, AppError> {
    let member_id = catalog::require_member_id(&headers, &state.pool, &state.redis).await?;
    let Json(input) = body.map_err(|_| validation("Invalid request body"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt =
        requests::request_locked_items(&mut tx, member_id, input.lines, &input.idempotency_key)
            .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(no_store(
        (StatusCode::CREATED, Json(receipt)).into_response(),
    ))
}

async fn member_request_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let member_id = match catalog::require_member_id(&headers, &state.pool, &state.redis).await {
        Ok(member_id) => member_id,
        Err(error) => return no_store(error.into_response()),
    };
    match requests::member_requests(&state.pool, member_id).await {
        Ok(value) => no_store((StatusCode::OK, Json(value)).into_response()),
        Err(error) => no_store(error.into_response()),
    }
}

async fn cancel_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<Uuid>,
) -> Result<Response, AppError> {
    let member_id = catalog::require_member_id(&headers, &state.pool, &state.redis).await?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt = requests::cancel_request(&mut tx, request_id, member_id).await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(no_store(Json(receipt).into_response()))
}

async fn admin_request_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let actor = match require_auth(&headers, &state.pool, &state.redis).await {
        Ok(actor) => actor,
        Err(error) => return no_store(error.into_response()),
    };
    if let Err(error) = require_role(&actor, Role::Admin) {
        return no_store(error.into_response());
    }
    match requests::admin_requests(&state.pool).await {
        Ok(value) => no_store((StatusCode::OK, Json(value)).into_response()),
        Err(error) => no_store(error.into_response()),
    }
}

async fn confirm_handover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<Uuid>,
    body: Result<Json<ConfirmInput>, JsonRejection>,
) -> Result<Response, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let Json(input) = body.map_err(|_| validation("Invalid handover confirmation"))?;
    let options = ConfirmOptions {
        override_overdue: input.override_overdue,
        override_reason: input.override_reason,
    };
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt = requests::confirm_handover(
        &mut tx,
        request_id,
        actor.user_id,
        actor.member_id,
        options,
        &input.idempotency_key,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_all(&state).await?;
    Ok(no_store(Json(receipt).into_response()))
}

async fn reject_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(request_id): Path<Uuid>,
    body: Result<Json<RejectInput>, JsonRejection>,
) -> Result<Response, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let Json(input) = body.map_err(|_| validation("Invalid request rejection"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt =
        requests::reject_request(&mut tx, request_id, actor.user_id, &input.reason).await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_overview(&state).await?;
    Ok(no_store(Json(receipt).into_response()))
}

async fn invalidate_overview(state: &AppState) -> Result<(), AppError> {
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))?;
    Ok(())
}

async fn invalidate_all(state: &AppState) -> Result<(), AppError> {
    state
        .redis
        .cache_del("catalog")
        .await
        .map_err(|_| AppError::unavailable("Catalog cache is unavailable"))?;
    invalidate_overview(state).await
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
    AppError::unavailable("Request operation could not be completed")
}
