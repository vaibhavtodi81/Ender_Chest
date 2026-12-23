use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    AppState,
    auth::sessions::{require_active_auth, require_auth},
    error::AppError,
};

#[derive(Deserialize, Default)]
struct CatalogQuery {
    q: Option<String>,
    category: Option<String>,
    storage: Option<String>,
    mode: Option<String>,
}

type ComponentRow = (
    Uuid,
    Uuid,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<i32>,
    i32,
    i32,
    i32,
    i32,
    bool,
);
type BorrowingRow = (
    Uuid,
    String,
    Uuid,
    String,
    String,
    String,
    i32,
    i32,
    i32,
    i32,
    i32,
    DateTime<Utc>,
);
type HistoryCheckoutRow = (Uuid, String, DateTime<Utc>, DateTime<Utc>);
type HistoryItemRow = (Uuid, String, String, i32, i32, i32, i32);
type HistoryRequestRow = (
    Uuid,
    String,
    String,
    Option<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);
type RequestItemRow = (String, String, i32);
type ConsumptionRow = (Uuid, String, String, i32, String, DateTime<Utc>);
type IssueRow = (
    Uuid,
    String,
    String,
    String,
    Value,
    DateTime<Utc>,
    DateTime<Utc>,
);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/components", get(list_components))
        .route("/api/me/borrowings", get(my_borrowings))
        .route("/api/me/history", get(my_history))
}

async fn list_components(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(filters): Query<CatalogQuery>,
) -> Result<Json<Value>, AppError> {
    require_member_id(&headers, &state.pool, &state.redis).await?;
    let storage = filters
        .storage
        .map(|value| value.trim().to_uppercase())
        .filter(|value| !value.is_empty());
    let mode = filters
        .mode
        .map(|value| value.trim().to_uppercase())
        .filter(|value| !value.is_empty());
    if storage
        .as_deref()
        .is_some_and(|value| !matches!(value, "OPEN" | "LOCKED"))
    {
        return Err(validation("Storage filter must be OPEN or LOCKED"));
    }
    if mode
        .as_deref()
        .is_some_and(|value| !matches!(value, "RETURNABLE" | "CONSUMABLE"))
    {
        return Err(validation("Mode filter must be RETURNABLE or CONSUMABLE"));
    }

    let catalog = if let Ok(Some(cached)) = state.redis.cache_get::<Value>("catalog").await {
        cached
    } else {
        let catalog = load_catalog(&state.pool).await?;
        let _ = state.redis.cache_set("catalog", &catalog, Some(30)).await;
        catalog
    };
    let needle = filters
        .q
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());
    let category = filters
        .category
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());
    let components = catalog["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|component| {
            let matches_query = needle.as_ref().is_none_or(|needle| {
                ["name", "description", "location", "categoryName"]
                    .iter()
                    .filter_map(|field| component[*field].as_str())
                    .any(|value| value.to_lowercase().contains(needle))
            });
            let matches_category = category.as_ref().is_none_or(|category| {
                component["categoryId"]
                    .as_str()
                    .is_some_and(|id| id.eq_ignore_ascii_case(category))
                    || component["categoryName"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(category))
            });
            let matches_storage = storage
                .as_ref()
                .is_none_or(|value| component["storageType"].as_str() == Some(value.as_str()));
            let matches_mode = mode
                .as_ref()
                .is_none_or(|value| component["trackingMode"].as_str() == Some(value.as_str()));
            matches_query && matches_category && matches_storage && matches_mode
        })
        .cloned()
        .collect::<Vec<_>>();
    Ok(Json(
        json!({ "components": components, "categories": catalog["categories"] }),
    ))
}

async fn load_catalog(pool: &PgPool) -> Result<Value, AppError> {
    let rows: Vec<ComponentRow> = sqlx::query_as(
        "SELECT c.id, c.category_id, cat.name, c.name, c.description, c.location, c.unit, \
         c.tracking_mode::text, c.storage_type::text, c.consumption_threshold, c.low_stock_threshold, \
         COALESCE(b.available, 0), COALESCE(b.borrowed, 0), COALESCE(b.owned, 0), \
         EXISTS(SELECT 1 FROM component_images image WHERE image.component_id = c.id) \
         FROM components c JOIN categories cat ON cat.id = c.category_id \
         LEFT JOIN inventory_balances b ON b.component_id = c.id \
         WHERE c.active AND cat.active ORDER BY cat.name, c.name, c.id",
    )
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    let components = rows
        .into_iter()
        .map(
            |(
                id,
                category_id,
                category_name,
                name,
                description,
                location,
                unit,
                tracking_mode,
                storage_type,
                consumption_threshold,
                low_stock_threshold,
                available,
                borrowed,
                owned,
                has_image,
            )| {
                json!({
                    "id": id,
                    "categoryId": category_id,
                    "categoryName": category_name,
                    "name": name,
                    "description": description,
                    "location": location,
                    "unit": unit,
                    "trackingMode": tracking_mode,
                    "storageType": storage_type,
                    "consumptionThreshold": consumption_threshold,
                    "lowStockThreshold": low_stock_threshold,
                    "available": available,
                    "borrowed": borrowed,
                    "owned": owned,
                    "hasImage": has_image,
                })
            },
        )
        .collect::<Vec<_>>();
    let categories: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM categories WHERE active ORDER BY name, id")
            .fetch_all(pool)
            .await
            .map_err(db_error)?;
    Ok(json!({
        "components": components,
        "categories": categories.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
    }))
}

async fn my_borrowings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let member_id = match require_member_id(&headers, &state.pool, &state.redis).await {
        Ok(member_id) => member_id,
        Err(error) => return no_store(error.into_response()),
    };
    let result: Result<Vec<BorrowingRow>, sqlx::Error> = sqlx::query_as(
        "SELECT ci.id, co.reference, c.id, c.name, c.storage_type::text, c.unit, \
         ci.checked_out_quantity, ci.returned_working_quantity, ci.returned_damaged_quantity, ci.written_off_quantity, \
         COALESCE(SUM(re.working_quantity + re.damaged_quantity) FILTER (WHERE re.status = 'PENDING'), 0)::int, co.due_at \
         FROM checkout_items ci JOIN checkouts co ON co.id = ci.checkout_id \
         JOIN components c ON c.id = ci.component_id \
         LEFT JOIN return_entries re ON re.checkout_item_id = ci.id \
         WHERE co.member_id = $1 AND co.status = 'OPEN' \
         GROUP BY ci.id, co.reference, c.id, c.name, c.storage_type, c.unit, co.due_at \
         HAVING ci.checked_out_quantity > ci.returned_working_quantity + ci.returned_damaged_quantity + ci.written_off_quantity \
         ORDER BY co.due_at, co.reference, ci.id",
    )
    .bind(member_id)
    .fetch_all(&state.pool)
    .await;
    let rows = match result {
        Ok(rows) => rows,
        Err(error) => return no_store(db_error(error).into_response()),
    };
    let now = Utc::now();
    let mut has_overdue = false;
    let lines = rows
        .into_iter()
        .map(
            |(
                checkout_item_id,
                checkout_reference,
                component_id,
                component_name,
                storage_type,
                unit,
                checked_out_quantity,
                returned_working_quantity,
                returned_damaged_quantity,
                written_off_quantity,
                pending_return_quantity,
                due_at,
            )| {
                let outstanding_quantity = checked_out_quantity
                    - returned_working_quantity
                    - returned_damaged_quantity
                    - written_off_quantity;
                let overdue = due_at < now && outstanding_quantity > 0;
                has_overdue |= overdue;
                json!({
                    "checkoutItemId": checkout_item_id,
                    "checkoutReference": checkout_reference,
                    "componentId": component_id,
                    "componentName": component_name,
                    "storageType": storage_type,
                    "unit": unit,
                    "checkedOutQuantity": checked_out_quantity,
                    "returnedWorkingQuantity": returned_working_quantity,
                    "returnedDamagedQuantity": returned_damaged_quantity,
                    "writtenOffQuantity": written_off_quantity,
                    "pendingReturnQuantity": pending_return_quantity,
                    "outstandingQuantity": outstanding_quantity,
                    "dueAt": due_at,
                    "overdue": overdue,
                })
            },
        )
        .collect::<Vec<_>>();
    no_store(
        (
            StatusCode::OK,
            Json(json!({ "lines": lines, "hasOverdue": has_overdue })),
        )
            .into_response(),
    )
}

async fn my_history(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let member_id = match require_member_id(&headers, &state.pool, &state.redis).await {
        Ok(member_id) => member_id,
        Err(error) => return no_store(error.into_response()),
    };
    match history_value(&state.pool, member_id).await {
        Ok(history) => no_store((StatusCode::OK, Json(history)).into_response()),
        Err(error) => no_store(error.into_response()),
    }
}

async fn history_value(pool: &PgPool, member_id: Uuid) -> Result<Value, AppError> {
    let checkouts: Vec<HistoryCheckoutRow> = sqlx::query_as(
        "SELECT id, reference, due_at, created_at FROM checkouts WHERE member_id = $1 AND status = 'CLOSED' ORDER BY created_at DESC, id LIMIT 500",
    )
    .bind(member_id)
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    let mut checkout_history = Vec::with_capacity(checkouts.len());
    for (checkout_id, reference, due_at, created_at) in checkouts {
        let items: Vec<HistoryItemRow> = sqlx::query_as(
            "SELECT ci.id, c.name, c.unit, ci.checked_out_quantity, ci.returned_working_quantity, ci.returned_damaged_quantity, ci.written_off_quantity \
             FROM checkout_items ci JOIN components c ON c.id = ci.component_id WHERE ci.checkout_id = $1 ORDER BY c.name, ci.id",
        )
        .bind(checkout_id)
        .fetch_all(pool)
        .await
        .map_err(db_error)?;
        checkout_history.push(json!({
            "id": checkout_id,
            "reference": reference,
            "status": "CLOSED",
            "dueAt": due_at,
            "createdAt": created_at,
            "items": items.into_iter().map(|(id, component, unit, checked_out, returned_working, returned_damaged, written_off)| json!({
                "id": id,
                "component": component,
                "unit": unit,
                "checkedOutQuantity": checked_out,
                "returnedWorkingQuantity": returned_working,
                "returnedDamagedQuantity": returned_damaged,
                "writtenOffQuantity": written_off,
            })).collect::<Vec<_>>(),
        }));
    }

    let requests: Vec<HistoryRequestRow> = sqlx::query_as(
        "SELECT id, reference, status::text, rejection_reason, created_at, decided_at FROM requests WHERE member_id = $1 ORDER BY created_at DESC, id LIMIT 500",
    )
    .bind(member_id)
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    let mut request_history = Vec::with_capacity(requests.len());
    for (request_id, reference, status, rejection_reason, created_at, decided_at) in requests {
        let items: Vec<RequestItemRow> = sqlx::query_as(
            "SELECT c.name, c.unit, ri.quantity FROM request_items ri JOIN components c ON c.id = ri.component_id WHERE ri.request_id = $1 ORDER BY c.name, ri.id",
        )
        .bind(request_id)
        .fetch_all(pool)
        .await
        .map_err(db_error)?;
        request_history.push(json!({
            "id": request_id,
            "reference": reference,
            "status": status,
            "rejectionReason": rejection_reason,
            "createdAt": created_at,
            "decidedAt": decided_at,
            "items": items.into_iter().map(|(component, unit, quantity)| json!({ "component": component, "unit": unit, "quantity": quantity })).collect::<Vec<_>>(),
        }));
    }

    let consumptions: Vec<ConsumptionRow> = sqlx::query_as(
        "SELECT ce.id, ce.reference, c.name, ce.quantity, ce.unit, ce.created_at FROM consumption_entries ce JOIN components c ON c.id = ce.component_id WHERE ce.member_id = $1 ORDER BY ce.created_at DESC, ce.id LIMIT 500",
    )
    .bind(member_id)
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    let issues: Vec<IssueRow> = sqlx::query_as(
        "SELECT ir.id, c.name, ir.description, ir.status::text, ir.resolution_notes, ir.created_at, ir.updated_at \
         FROM issue_reports ir JOIN components c ON c.id = ir.component_id WHERE ir.member_id = $1 ORDER BY ir.created_at DESC, ir.id LIMIT 500",
    )
    .bind(member_id)
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    Ok(json!({
        "checkouts": checkout_history,
        "requests": request_history,
        "consumptions": consumptions.into_iter().map(|(id, reference, component, quantity, unit, created_at)| json!({ "id": id, "reference": reference, "component": component, "quantity": quantity, "unit": unit, "createdAt": created_at })).collect::<Vec<_>>(),
        "issues": issues.into_iter().map(|(id, component, description, status, resolution_notes, created_at, updated_at)| json!({ "id": id, "component": component, "description": description, "status": status, "resolutionNotes": resolution_notes, "createdAt": created_at, "updatedAt": updated_at })).collect::<Vec<_>>(),
    }))
}

pub(crate) async fn require_member_id(
    headers: &HeaderMap,
    pool: &PgPool,
    redis: &crate::cache::RedisStore,
) -> Result<Uuid, AppError> {
    let actor = require_auth(headers, pool, redis).await?;
    require_active_auth(&actor)?;
    let member_id = actor.member_id.ok_or_else(unauthenticated)?;
    if !is_active_member(pool, member_id).await? {
        return Err(unauthenticated());
    }
    Ok(member_id)
}

async fn is_active_member(pool: &PgPool, member_id: Uuid) -> Result<bool, AppError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM members WHERE id = $1 AND status = 'ACTIVE')")
        .bind(member_id)
        .fetch_one(pool)
        .await
        .map_err(db_error)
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

fn unauthenticated() -> AppError {
    AppError::new(
        StatusCode::UNAUTHORIZED,
        "UNAUTHENTICATED",
        "Sign in with an active member account to continue",
    )
}

fn db_error(_: impl std::fmt::Display) -> AppError {
    AppError::unavailable("Database is unavailable")
}
