pub mod auth;
pub mod cache;
pub mod config;
pub mod db;
pub mod email_templates;
pub mod error;
pub mod mailer;
pub mod routes;
pub mod services;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, header},
    middleware,
    response::Response,
    routing::{any, get},
};
use serde::Serialize;
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

#[derive(Clone)]
pub struct AppState {
    pub config: config::Config,
    pub pool: PgPool,
    pub redis: cache::RedisStore,
    pub mailer: Arc<dyn mailer::Mailer>,
    pub google_oauth: Arc<dyn auth::oauth::GoogleOAuthClient>,
    pub webauthn: Arc<webauthn_rs::prelude::Webauthn>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    db: &'static str,
    redis: &'static str,
}

async fn health(State(state): State<AppState>) -> Result<Json<HealthResponse>, error::AppError> {
    tokio::time::timeout(
        Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(&state.pool),
    )
    .await
    .map_err(|_| error::AppError::unavailable("PostgreSQL health check timed out"))?
    .map_err(|_| error::AppError::unavailable("PostgreSQL health check failed"))?;
    tokio::time::timeout(Duration::from_secs(2), state.redis.ping())
        .await
        .map_err(|_| error::AppError::unavailable("Redis health check timed out"))?
        .map_err(|_| error::AppError::unavailable("Redis health check failed"))?;
    Ok(Json(HealthResponse {
        status: "ok",
        db: "ok",
        redis: "ok",
    }))
}

async fn api_not_found() -> error::AppError {
    error::AppError::new(
        axum::http::StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "No such API endpoint",
    )
}

pub fn build_router(state: AppState) -> Router {
    let state_static_dir = state.config.static_dir.clone();
    let api = Router::new()
        .route("/api/health", get(health))
        .merge(routes::auth::router())
        .merge(routes::onboarding::router())
        .merge(routes::admin_signups::router())
        .merge(routes::admin_dashboard::router())
        .merge(routes::catalog::router())
        .merge(routes::checkouts::router())
        .merge(routes::consumption::router())
        .merge(routes::issues::router())
        .merge(routes::returns::router())
        .merge(routes::requests::router())
        .merge(routes::admin_members::router())
        .merge(routes::admin_inventory::router())
        .merge(routes::admin_history::router())
        .merge(routes::media_exports::router())
        .with_state(state);
    // Unknown API paths answer with the JSON error envelope, never the SPA shell.
    let api = api.route("/api/{*rest}", any(api_not_found));
    let dist = state_static_dir;
    let api = if dist.join("index.html").is_file() {
        // `fallback` (unlike `not_found_service`) keeps the fallback's own 200 status, so
        // client-side routes such as /admin/members and emailed /auth/magic links are not 404s.
        api.fallback_service(ServeDir::new(&dist).fallback(ServeFile::new(dist.join("index.html"))))
    } else {
        api
    };
    api.layer(middleware::from_fn(auth::csrf::csrf_guard))
        .layer(middleware::from_fn(no_store_response_headers))
        .layer(TraceLayer::new_for_http())
}

async fn no_store_response_headers(request: Request, next: middleware::Next) -> Response {
    let path = request.uri().path();
    let is_custody_action = matches!(
        path,
        "/api/checkouts" | "/api/consumption" | "/api/returns" | "/api/returns/locked"
    ) || (path.starts_with("/api/admin/requests/")
        && path.ends_with("/confirm"))
        || path.starts_with("/api/requests")
        || path.starts_with("/api/me/requests")
        || path.starts_with("/api/admin/requests")
        || path.starts_with("/api/issues")
        || path.starts_with("/api/me/issues")
        || path.starts_with("/api/admin/issues")
        || path == "/api/admin/repairs"
        || path == "/api/admin/disposals"
        || path.starts_with("/api/admin/transactions")
        || path.starts_with("/api/admin/reconciliation/")
        || path.starts_with("/api/admin/overdue")
        || path.starts_with("/api/admin/checkouts/")
        || path.starts_with("/api/admin/returns/");
    // Admin and member-scoped responses carry names, emails, and student IDs,
    // so no intermediary or browser cache may keep them.
    let is_private_api = path.starts_with("/api/admin/") || path.starts_with("/api/me/");
    let mut response = next.run(request).await;
    if is_custody_action || is_private_api {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}
