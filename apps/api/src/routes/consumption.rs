use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::Deserialize;

use crate::{AppState, error::AppError, routes::catalog, services::consumption};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConsumptionInput {
    component_id: uuid::Uuid,
    quantity: i32,
    idempotency_key: String,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/api/consumption", post(record_consumption))
}

async fn record_consumption(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ConsumptionInput>, JsonRejection>,
) -> Result<Response, AppError> {
    let member_id = catalog::require_member_id(&headers, &state.pool, &state.redis).await?;
    let Json(input) = body.map_err(|_| validation("Invalid consumption request"))?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt = consumption::record_consumption(
        &mut tx,
        member_id,
        input.component_id,
        input.quantity,
        &input.idempotency_key,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    state
        .redis
        .cache_del("catalog")
        .await
        .map_err(|_| AppError::unavailable("Catalog cache is unavailable"))?;
    state
        .redis
        .cache_del("admin:overview")
        .await
        .map_err(|_| AppError::unavailable("Overview cache is unavailable"))?;
    Ok(no_store(
        (StatusCode::CREATED, Json(receipt)).into_response(),
    ))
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
    AppError::unavailable("Consumption operation could not be completed")
}
