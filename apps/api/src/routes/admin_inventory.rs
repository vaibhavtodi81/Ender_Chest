use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
};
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
    services::{
        idempotency,
        inventory::{self, InventoryBalance, StockAdjustmentInput},
    },
};

#[derive(Deserialize)]
struct CategoryCreateBody {
    name: String,
}

#[derive(Deserialize)]
struct CategoryPatchBody {
    name: Option<String>,
    active: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComponentCreateBody {
    category_id: Uuid,
    name: String,
    description: Option<String>,
    location: Option<String>,
    unit: String,
    tracking_mode: String,
    storage_type: String,
    low_stock_threshold: Option<i32>,
    consumption_threshold: Option<i32>,
    initial_stock: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComponentPatchBody {
    category_id: Option<Uuid>,
    name: Option<String>,
    description: Option<String>,
    location: Option<String>,
    unit: Option<String>,
    tracking_mode: Option<String>,
    storage_type: Option<String>,
    low_stock_threshold: Option<i32>,
    consumption_threshold: Option<i32>,
    active: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct ComponentRow {
    id: Uuid,
    category_id: Uuid,
    name: String,
    description: String,
    location: String,
    unit: String,
    tracking_mode: String,
    storage_type: String,
    consumption_threshold: Option<i32>,
    low_stock_threshold: i32,
    active: bool,
    category_name: String,
    available: i32,
    borrowed: i32,
    damaged: i32,
    other_unavailable: i32,
    has_image: bool,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/admin/categories",
            get(list_categories).post(create_category),
        )
        .route("/api/admin/categories/{id}", patch(update_category))
        .route(
            "/api/admin/components",
            get(list_components).post(create_component),
        )
        .route("/api/admin/components/{id}", patch(update_component))
        .route("/api/admin/stock-adjustments", post(stock_adjustment))
}

async fn list_categories(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let rows: Vec<(Uuid, String, bool)> =
        sqlx::query_as("SELECT id, name, active FROM categories ORDER BY name, id")
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)?;
    Ok(Json(
        json!({ "categories": rows.into_iter().map(|(id, name, active)| json!({
        "id": id, "name": name, "active": active
    })).collect::<Vec<_>>() }),
    ))
}

async fn create_category(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<CategoryCreateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let name = validate_name(&body.name, "Category name", 80)?;
    let category_id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let row: (Uuid, String, bool) = sqlx::query_as(
        "INSERT INTO categories (id, name, active) VALUES ($1, $2, true) \
         RETURNING id, name, active",
    )
    .bind(category_id)
    .bind(&name)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_or_conflict)?;
    write_admin_audit(
        &mut tx,
        actor.user_id,
        "CATEGORY_CREATED",
        format!("categories:{category_id}"),
        None,
        json!({ "name": name }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": row.0, "name": row.1, "active": row.2 })),
    ))
}

async fn update_category(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(category_id): Path<Uuid>,
    body: Result<Json<CategoryPatchBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if body.name.is_none() && body.active.is_none() {
        return Err(validation("Provide a category name or active value"));
    }
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    // Same order as update_component (components, then category) so concurrent admin edits
    // cannot deadlock; the component locks also serialise against checkouts and requests.
    let category_components: Vec<Uuid> = if body.active == Some(false) {
        sqlx::query_scalar(
            "SELECT id FROM components WHERE category_id = $1 ORDER BY id FOR UPDATE",
        )
        .bind(category_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_error)?
    } else {
        Vec::new()
    };
    let current: Option<(String, bool)> =
        sqlx::query_as("SELECT name, active FROM categories WHERE id = $1 FOR UPDATE")
            .bind(category_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
    let Some((current_name, current_active)) = current else {
        return Err(not_found("Category not found"));
    };
    let name = match body.name {
        Some(name) => validate_name(&name, "Category name", 80)?,
        None => current_name,
    };
    let active = body.active.unwrap_or(current_active);
    if current_active
        && !active
        && component_has_open_activity(&mut tx, &category_components).await?
    {
        return Err(state_conflict(
            "Category cannot be deactivated while its components have loans or pending requests/returns",
        ));
    }
    let row: (Uuid, String, bool) = sqlx::query_as(
        "UPDATE categories SET name = $2, active = $3 WHERE id = $1 \
         RETURNING id, name, active",
    )
    .bind(category_id)
    .bind(name)
    .bind(active)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_or_conflict)?;
    write_admin_audit(
        &mut tx,
        actor.user_id,
        "CATEGORY_UPDATED",
        format!("categories:{category_id}"),
        None,
        json!({ "name": row.1, "active": row.2 }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok(Json(json!({ "id": row.0, "name": row.1, "active": row.2 })))
}

async fn list_components(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let rows: Vec<ComponentRow> = sqlx::query_as(
        "SELECT c.id AS id, c.category_id AS category_id, c.name AS name, \
         c.description AS description, c.location AS location, c.unit AS unit, \
         c.tracking_mode::text AS tracking_mode, c.storage_type::text AS storage_type, \
         c.consumption_threshold AS consumption_threshold, c.low_stock_threshold AS low_stock_threshold, \
         c.active AS active, cat.name AS category_name, b.available AS available, \
         b.borrowed AS borrowed, b.damaged AS damaged, b.other_unavailable AS other_unavailable, \
         EXISTS(SELECT 1 FROM component_images image WHERE image.component_id = c.id) AS has_image \
         FROM components c JOIN categories cat ON cat.id = c.category_id \
         JOIN inventory_balances b ON b.component_id = c.id \
         ORDER BY cat.name, c.name, c.id",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(db_error)?;
    let components = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "categoryId": row.category_id,
                "categoryName": row.category_name,
                "name": row.name,
                "description": row.description,
                "location": row.location,
                "unit": row.unit,
                "trackingMode": row.tracking_mode,
                "storageType": row.storage_type,
                "consumptionThreshold": row.consumption_threshold,
                "lowStockThreshold": row.low_stock_threshold,
                "active": row.active,
                "available": row.available,
                "borrowed": row.borrowed,
                "damaged": row.damaged,
                "otherUnavailable": row.other_unavailable,
                "owned": row.available + row.borrowed + row.damaged + row.other_unavailable,
                "hasImage": row.has_image,
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "components": components })))
}

async fn create_component(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ComponentCreateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    let name = validate_name(&body.name, "Component name", 160)?;
    let unit = validate_name(&body.unit, "Unit", 40)?;
    let description = body.description.unwrap_or_default().trim().to_owned();
    let location = body.location.unwrap_or_default().trim().to_owned();
    let initial_stock = body.initial_stock.unwrap_or(0);
    if initial_stock < 0 {
        return Err(validation("Initial stock cannot be negative"));
    }
    validate_component_fields(
        &body.tracking_mode,
        &body.storage_type,
        body.consumption_threshold,
        body.low_stock_threshold.unwrap_or(0),
    )?;
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let category_active: Option<bool> =
        sqlx::query_scalar("SELECT active FROM categories WHERE id = $1 FOR SHARE")
            .bind(body.category_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
    if !category_active.unwrap_or(false) {
        return Err(state_conflict("Component category must be active"));
    }
    let component_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO components (id, category_id, name, description, location, unit, tracking_mode, \
         storage_type, low_stock_threshold, consumption_threshold) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::tracking_mode, $8::storage_type, $9, $10)",
    )
    .bind(component_id)
    .bind(body.category_id)
    .bind(&name)
    .bind(&description)
    .bind(&location)
    .bind(&unit)
    .bind(&body.tracking_mode)
    .bind(&body.storage_type)
    .bind(body.low_stock_threshold.unwrap_or(0))
    .bind(body.consumption_threshold)
    .execute(&mut *tx)
    .await
    .map_err(db_or_conflict)?;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, owned) VALUES ($1, $2, $2)",
    )
    .bind(component_id)
    .bind(initial_stock)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    if initial_stock > 0 {
        sqlx::query(
            "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, \
             borrowed_delta, damaged_delta, other_unavailable_delta, owned_delta, actor_type, actor_id, reason) \
             VALUES ($1, $2, 'RECEIVE'::movement_type, $3, 0, 0, 0, $3, 'ADMIN', $4, 'Initial stock')",
        )
        .bind(Uuid::new_v4())
        .bind(component_id)
        .bind(initial_stock)
        .bind(actor.user_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    }
    write_admin_audit(
        &mut tx,
        actor.user_id,
        "COMPONENT_CREATED",
        format!("components:{component_id}"),
        None,
        json!({ "categoryId": body.category_id }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": component_id,
            "categoryId": body.category_id,
            "name": name,
            "description": description,
            "location": location,
            "unit": unit,
            "trackingMode": body.tracking_mode,
            "storageType": body.storage_type,
            "lowStockThreshold": body.low_stock_threshold.unwrap_or(0),
            "consumptionThreshold": body.consumption_threshold,
            "active": true,
            "available": initial_stock,
            "borrowed": 0,
            "damaged": 0,
            "otherUnavailable": 0,
            "owned": initial_stock,
        })),
    ))
}

async fn update_component(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(component_id): Path<Uuid>,
    body: Result<Json<ComponentPatchBody>, JsonRejection>,
) -> Result<Json<Value>, AppError> {
    let Json(body) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if body.category_id.is_none()
        && body.name.is_none()
        && body.description.is_none()
        && body.location.is_none()
        && body.unit.is_none()
        && body.tracking_mode.is_none()
        && body.storage_type.is_none()
        && body.low_stock_threshold.is_none()
        && body.consumption_threshold.is_none()
        && body.active.is_none()
    {
        return Err(validation("Provide at least one component field to update"));
    }

    let mut tx = state.pool.begin().await.map_err(db_error)?;
    let current: Option<(Uuid, String, String, String, String, String, String, Option<i32>, i32, bool)> =
        sqlx::query_as(
            "SELECT category_id, name, description, location, unit, tracking_mode::text, storage_type::text, \
             consumption_threshold, low_stock_threshold, active \
             FROM components WHERE id = $1 FOR UPDATE",
        )
        .bind(component_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_error)?;
    let Some((
        category_id,
        old_name,
        old_description,
        old_location,
        old_unit,
        old_tracking,
        old_storage,
        old_consumption,
        old_low,
        old_active,
    )) = current
    else {
        return Err(not_found("Component not found"));
    };
    let category_id = body.category_id.unwrap_or(category_id);
    let name = match body.name {
        Some(value) => validate_name(&value, "Component name", 160)?,
        None => old_name,
    };
    let description = body
        .description
        .map(|value| value.trim().to_owned())
        .unwrap_or(old_description);
    let location = body
        .location
        .map(|value| value.trim().to_owned())
        .unwrap_or(old_location);
    let unit = match body.unit {
        Some(value) => validate_name(&value, "Unit", 40)?,
        None => old_unit,
    };
    let tracking_mode = body.tracking_mode.unwrap_or_else(|| old_tracking.clone());
    let storage_type = body.storage_type.unwrap_or_else(|| old_storage.clone());
    let consumption_threshold = body.consumption_threshold.or(old_consumption);
    let low_stock_threshold = body.low_stock_threshold.unwrap_or(old_low);
    let active = body.active.unwrap_or(old_active);
    validate_component_fields(
        &tracking_mode,
        &storage_type,
        consumption_threshold,
        low_stock_threshold,
    )?;
    let category_active: Option<bool> =
        sqlx::query_scalar("SELECT active FROM categories WHERE id = $1 FOR SHARE")
            .bind(category_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?;
    if !category_active.unwrap_or(false) && active {
        return Err(state_conflict(
            "Active components must belong to an active category",
        ));
    }
    let component_ids = [component_id];
    if old_active && !active && component_has_open_activity(&mut tx, &component_ids).await? {
        return Err(state_conflict(
            "Component cannot be deactivated while loans or pending requests/returns remain",
        ));
    }
    // Open returns, locked returns and handovers each require a specific storage type and
    // tracking mode, so changing either one under live activity would strand that work.
    let type_changed = tracking_mode != old_tracking || storage_type != old_storage;
    if type_changed && component_has_open_activity(&mut tx, &component_ids).await? {
        return Err(state_conflict(
            "Storage type and tracking mode cannot change while loans or pending requests/returns remain",
        ));
    }
    sqlx::query(
        "UPDATE components SET category_id = $2, name = $3, description = $4, location = $5, \
         unit = $6, tracking_mode = $7::tracking_mode, storage_type = $8::storage_type, \
         consumption_threshold = $9, low_stock_threshold = $10, active = $11, updated_at = now() \
         WHERE id = $1",
    )
    .bind(component_id)
    .bind(category_id)
    .bind(&name)
    .bind(&description)
    .bind(&location)
    .bind(&unit)
    .bind(&tracking_mode)
    .bind(&storage_type)
    .bind(consumption_threshold)
    .bind(low_stock_threshold)
    .bind(active)
    .execute(&mut *tx)
    .await
    .map_err(db_or_conflict)?;
    write_admin_audit(
        &mut tx,
        actor.user_id,
        "COMPONENT_UPDATED",
        format!("components:{component_id}"),
        None,
        json!({ "active": active, "categoryId": category_id }),
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok(Json(json!({
        "id": component_id,
        "categoryId": category_id,
        "name": name,
        "description": description,
        "location": location,
        "unit": unit,
        "trackingMode": tracking_mode,
        "storageType": storage_type,
        "consumptionThreshold": consumption_threshold,
        "lowStockThreshold": low_stock_threshold,
        "active": active,
    })))
}

async fn stock_adjustment(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<StockAdjustmentInput>, JsonRejection>,
) -> Result<(StatusCode, Json<InventoryBalance>), AppError> {
    let Json(input) = body.map_err(|_| validation("Invalid request body"))?;
    let actor = require_auth(&headers, &state.pool, &state.redis).await?;
    require_role(&actor, Role::Admin)?;
    if matches!(
        &input,
        StockAdjustmentInput::Repair { .. } | StockAdjustmentInput::Dispose { .. }
    ) {
        return Err(validation(
            "Use the dedicated repair or disposal endpoint for this adjustment",
        ));
    }
    let idempotency_key = match &input {
        StockAdjustmentInput::Receive {
            idempotency_key, ..
        }
        | StockAdjustmentInput::Reclassify {
            idempotency_key, ..
        }
        | StockAdjustmentInput::CountCorrection {
            idempotency_key, ..
        }
        | StockAdjustmentInput::Repair {
            idempotency_key, ..
        }
        | StockAdjustmentInput::Dispose {
            idempotency_key, ..
        } => idempotency_key,
    };
    let scope = format!("ADMIN:{}:stock-adjustments", actor.user_id);
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    if let Some((status, result)) =
        idempotency::replay(&mut tx, &scope, idempotency_key, &input).await?
    {
        tx.commit().await.map_err(db_error)?;
        return Ok((status, Json(result)));
    }
    let result = inventory::adjust_stock(&mut tx, &input, actor.user_id).await?;
    idempotency::store(
        &mut tx,
        &scope,
        idempotency_key,
        &input,
        StatusCode::OK,
        &result,
    )
    .await?;
    tx.commit().await.map_err(db_error)?;
    invalidate_caches(&state).await?;
    Ok((StatusCode::OK, Json(result)))
}

async fn component_has_open_activity(
    tx: &mut Transaction<'_, Postgres>,
    component_ids: &[Uuid],
) -> Result<bool, AppError> {
    sqlx::query_scalar(
        "SELECT \
         EXISTS (SELECT 1 FROM checkout_items ci JOIN checkouts c ON c.id = ci.checkout_id \
                 WHERE ci.component_id = ANY($1) AND c.status = 'OPEN' \
                 AND ci.checked_out_quantity > ci.returned_working_quantity + ci.returned_damaged_quantity + ci.written_off_quantity) \
         OR EXISTS (SELECT 1 FROM request_items ri JOIN requests r ON r.id = ri.request_id \
                    WHERE ri.component_id = ANY($1) AND r.status = 'PENDING') \
         OR EXISTS (SELECT 1 FROM return_entries re JOIN checkout_items ci ON ci.id = re.checkout_item_id \
                    WHERE ci.component_id = ANY($1) AND re.status = 'PENDING')",
    )
    .bind(component_ids)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error)
}

async fn write_admin_audit(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: Uuid,
    action: &str,
    target: String,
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
    .bind(target)
    .bind(reason)
    .bind(metadata)
    .execute(&mut **tx)
    .await
    .map_err(db_error)?;
    Ok(())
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

fn validate_component_fields(
    tracking_mode: &str,
    storage_type: &str,
    consumption_threshold: Option<i32>,
    low_stock_threshold: i32,
) -> Result<(), AppError> {
    if !matches!(tracking_mode, "RETURNABLE" | "CONSUMABLE") {
        return Err(validation("Tracking mode must be RETURNABLE or CONSUMABLE"));
    }
    if !matches!(storage_type, "OPEN" | "LOCKED") {
        return Err(validation("Storage type must be OPEN or LOCKED"));
    }
    if low_stock_threshold < 0 {
        return Err(validation("Low stock threshold cannot be negative"));
    }
    if tracking_mode == "CONSUMABLE"
        && (storage_type != "OPEN" || !consumption_threshold.is_some_and(|value| value > 0))
    {
        return Err(validation(
            "Consumables must use open storage and a positive consumption threshold",
        ));
    }
    if consumption_threshold.is_some_and(|value| value <= 0) {
        return Err(validation("Consumption threshold must be positive"));
    }
    Ok(())
}

fn validate_name(value: &str, label: &str, max: usize) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max {
        return Err(validation(format!(
            "{label} must contain 1 to {max} characters"
        )));
    }
    Ok(value.to_owned())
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
        state_conflict("A category or component identifier is already in use")
    } else {
        db_error(error)
    }
}
