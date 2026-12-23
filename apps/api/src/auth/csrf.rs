use axum::{
    extract::Request,
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::error::AppError;

pub async fn csrf_guard(request: Request, next: Next) -> Response {
    let requires_csrf = !matches!(*request.method(), Method::GET | Method::HEAD);
    let has_auth_cookie = request
        .headers()
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(';'))
        .map(str::trim)
        .any(|cookie| cookie.starts_with("nb_session="));
    let valid_header = request
        .headers()
        .get("x-requested-with")
        .and_then(|value| value.to_str().ok())
        == Some("fetch");

    if requires_csrf && has_auth_cookie && !valid_header {
        return AppError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Cookie-authenticated requests require X-Requested-With: fetch",
        )
        .into_response();
    }
    next.run(request).await
}
