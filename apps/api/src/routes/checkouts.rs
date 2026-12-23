use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use serde::Deserialize;

use crate::{
    AppState,
    error::AppError,
    routes::catalog,
    services::checkout::{self, CheckoutLineInput, CheckoutReceipt},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutInput {
    lines: Vec<CheckoutLineInput>,
    idempotency_key: String,
}

pub fn router() -> Router<AppState> {
    Router::new().route("/api/checkouts", post(create_checkout))
}

async fn create_checkout(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    body: Result<Json<CheckoutInput>, JsonRejection>,
) -> Result<(StatusCode, Json<CheckoutReceipt>), AppError> {
    let member_id = catalog::require_member_id(&headers, &state.pool, &state.redis).await?;
    let Json(input) = body.map_err(|_| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "Invalid checkout request",
        )
    })?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let receipt =
        checkout::create_checkout(&mut tx, member_id, input.lines, &input.idempotency_key).await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok((StatusCode::CREATED, Json(receipt)))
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

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database operation failed")
}
