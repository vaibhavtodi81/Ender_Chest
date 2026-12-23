mod common;

use serde_json::json;

#[tokio::test]
async fn user_role_is_denied_admin_routes_and_receive_adjust_preserve_history_and_invariants() {
    let app = common::spawn_test_app().await;
    let user_cookie = app.login_user_with_role("MEMBER").await;
    let member_cookie = app.login_user_with_role("MEMBER").await;
    assert_eq!(
        app.get_with_cookie("/api/admin/components", &user_cookie)
            .await
            .status(),
        403
    );
    assert_eq!(
        app.get_with_cookie("/api/admin/categories", &member_cookie)
            .await
            .status(),
        403
    );

    let admin_cookie = app.login_seeded_admin().await;
    let category = app.seed_category("Sensors").await;
    let component = app
        .seed_component(category, "LiDAR", "RETURNABLE", "OPEN", 2, None)
        .await;
    sqlx::query("INSERT INTO inventory_balances (component_id) VALUES ($1)")
        .bind(component)
        .execute(&app.pool)
        .await
        .unwrap();
    app.redis
        .cache_set("catalog", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();
    app.redis
        .cache_set("admin:overview", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();
    let receive = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            json!({ "componentId": component, "mode": "RECEIVE", "quantity": 10, "reason": "Initial delivery", "idempotencyKey": "rec-1" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(receive.status(), 200, "{:?}", receive.json());
    assert_eq!(receive.json()["available"], 10);
    assert_eq!(
        app.redis
            .cache_get::<serde_json::Value>("catalog")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        app.redis
            .cache_get::<serde_json::Value>("admin:overview")
            .await
            .unwrap(),
        None
    );

    let adjust_body = json!({
        "componentId": component,
        "mode": "RECLASSIFY",
        "fromBucket": "available",
        "toBucket": "damaged",
        "quantity": 2,
        "reason": "Damaged in transit",
        "idempotencyKey": "adj-1"
    });
    let adjust = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            adjust_body.clone(),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(adjust.status(), 200, "{:?}", adjust.json());
    assert_eq!(adjust.json()["available"], 8);
    assert_eq!(adjust.json()["damaged"], 2);
    assert_eq!(adjust.json()["owned"], 10);

    let negative = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            json!({ "componentId": component, "mode": "COUNT_CORRECTION", "bucket": "available", "signedDelta": -99, "reason": "Bad count", "idempotencyKey": "adj-neg" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(negative.status(), 409);
    assert_eq!(negative.json()["error"]["code"], "STOCK_CONFLICT");

    let replay = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            adjust_body.clone(),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(replay.status(), 200);
    assert_eq!(replay.json()["available"], 8);
    assert_eq!(replay.json()["borrowed"], 0);
    let conflict = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            json!({ "componentId": component, "mode": "RECLASSIFY", "fromBucket": "available", "toBucket": "damaged", "quantity": 3, "reason": "Tampered", "idempotencyKey": "adj-1" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(conflict.status(), 409);
    assert_eq!(conflict.json()["error"]["code"], "IDEMPOTENCY_CONFLICT");

    let correction = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            json!({ "componentId": component, "mode": "COUNT_CORRECTION", "bucket": "available", "signedDelta": 1, "reason": "Physical recount", "idempotencyKey": "count-1" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(correction.status(), 200);
    assert_eq!(correction.json()["available"], 9);
    assert_eq!(correction.json()["owned"], 11);

    let movement_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM stock_movements WHERE component_id = $1")
            .bind(component)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(movement_count, 3);
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action IN ('STOCK_RECEIVED', 'STOCK_RECLASSIFIED', 'STOCK_COUNT_CORRECTED')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 3);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn component_validation_and_deactivation_preserve_outstanding_loans() {
    let app = common::spawn_test_app().await;
    let admin_cookie = app.login_seeded_admin().await;
    let category = app
        .post_with_cookie(
            "/api/admin/categories",
            json!({ "name": "Sensors" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(category.status(), 201);
    let category_id = uuid::Uuid::parse_str(category.json()["id"].as_str().unwrap()).unwrap();
    let renamed_category = app
        .patch_with_cookie(
            &format!("/api/admin/categories/{category_id}"),
            &admin_cookie,
            json!({ "name": "Sensors & boards" }),
        )
        .await;
    assert_eq!(renamed_category.status(), 200);
    let categories = app
        .get_with_cookie("/api/admin/categories", &admin_cookie)
        .await;
    assert_eq!(
        categories.json()["categories"][0]["name"],
        "Sensors & boards"
    );
    let locked_consumable = app
        .post_with_cookie(
            "/api/admin/components",
            json!({
                "categoryId": category_id,
                "name": "Glue",
                "unit": "bottles",
                "trackingMode": "CONSUMABLE",
                "storageType": "LOCKED",
                "consumptionThreshold": 1
            }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(locked_consumable.status(), 400);

    let consumable = app
        .post_with_cookie(
            "/api/admin/components",
            json!({
                "categoryId": category_id,
                "name": "Glue",
                "unit": "bottles",
                "trackingMode": "CONSUMABLE",
                "storageType": "OPEN",
                "consumptionThreshold": 2
            }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(consumable.status(), 201, "{:?}", consumable.json());
    assert_eq!(consumable.json()["available"], 0);
    let listed = app
        .get_with_cookie("/api/admin/components", &admin_cookie)
        .await;
    assert_eq!(listed.json()["components"][0]["storageType"], "OPEN");
    let consumable_id = consumable.json()["id"].as_str().unwrap();
    let deactivated = app
        .patch_with_cookie(
            &format!("/api/admin/components/{consumable_id}"),
            &admin_cookie,
            json!({ "active": false }),
        )
        .await;
    assert_eq!(deactivated.status(), 200);
    let inactive_adjustment = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            json!({ "componentId": consumable_id, "mode": "RECEIVE", "quantity": 2, "reason": "Initial", "idempotencyKey": "inactive-stock" }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(inactive_adjustment.status(), 409);

    let component = app.seed_component_with_stock(category_id, "LiDAR", 1).await;
    let member_id = app
        .seed_member("Member", "NB-99", Some("member@club.edu"))
        .await;
    let checkout_id = app.seed_checkout(member_id).await;
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) \
         VALUES ($1, $2, $3, 1)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(checkout_id)
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE inventory_balances SET available = 0, borrowed = 1 WHERE component_id = $1",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let blocked = app
        .patch_with_cookie(
            &format!("/api/admin/components/{component}"),
            &admin_cookie,
            json!({ "active": false }),
        )
        .await;
    assert_eq!(blocked.status(), 409);

    sqlx::query("UPDATE checkout_items SET returned_working_quantity = 1 WHERE component_id = $1")
        .bind(component)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE checkouts SET status = 'CLOSED' WHERE id = $1")
        .bind(checkout_id)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE inventory_balances SET available = 1, borrowed = 0 WHERE component_id = $1",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let pending_request_id = uuid::Uuid::new_v4();
    sqlx::query("INSERT INTO requests (id, reference, member_id) VALUES ($1, $2, $3)")
        .bind(pending_request_id)
        .bind(format!("REQ-{}", pending_request_id.simple()))
        .bind(member_id)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO request_items (id, request_id, component_id, quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(pending_request_id)
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let blocked_by_request = app
        .patch_with_cookie(
            &format!("/api/admin/components/{component}"),
            &admin_cookie,
            json!({ "active": false }),
        )
        .await;
    assert_eq!(blocked_by_request.status(), 409);
    sqlx::query("DELETE FROM requests WHERE id = $1")
        .bind(pending_request_id)
        .execute(&app.pool)
        .await
        .unwrap();
    let pending_return_id = uuid::Uuid::new_v4();
    let item_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM checkout_items WHERE component_id = $1")
            .bind(component)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO return_entries (id, reference, checkout_item_id, working_quantity, submitted_by_actor) \
         VALUES ($1, $2, $3, 1, 'MEMBER:test')",
    )
    .bind(pending_return_id)
    .bind(format!("RET-{}", pending_return_id.simple()))
    .bind(item_id)
    .execute(&app.pool)
    .await
    .unwrap();
    let blocked_by_return = app
        .patch_with_cookie(
            &format!("/api/admin/components/{component}"),
            &admin_cookie,
            json!({ "active": false }),
        )
        .await;
    assert_eq!(blocked_by_return.status(), 409);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn concurrent_retries_with_the_same_idempotency_key_write_once() {
    let app = common::spawn_test_app().await;
    let admin_cookie = app.login_seeded_admin().await;
    let category = app.seed_category("Storage").await;
    let component = app
        .seed_component(category, "Battery pack", "RETURNABLE", "LOCKED", 1, None)
        .await;
    sqlx::query("INSERT INTO inventory_balances (component_id) VALUES ($1)")
        .bind(component)
        .execute(&app.pool)
        .await
        .unwrap();
    let body = json!({
        "componentId": component,
        "mode": "RECEIVE",
        "quantity": 5,
        "reason": "One delivery",
        "idempotencyKey": "concurrent-receive"
    });
    let (first, second) = tokio::join!(
        app.post_with_cookie(
            "/api/admin/stock-adjustments",
            body.clone(),
            Some(&admin_cookie),
        ),
        app.post_with_cookie("/api/admin/stock-adjustments", body, Some(&admin_cookie),),
    );
    assert_eq!(first.status(), 200);
    assert_eq!(second.status(), 200);
    assert_eq!(first.json()["available"], 5);
    assert_eq!(second.json()["available"], 5);
    let movement_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM stock_movements WHERE component_id = $1")
            .bind(component)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(movement_count, 1);
    app.cleanup().await.unwrap();
}

#[tokio::test]
async fn creating_component_with_initial_stock_sets_available_balance_and_journal() {
    let app = common::spawn_test_app().await;
    let admin_cookie = app.login_seeded_admin().await;
    let category = app
        .post_with_cookie(
            "/api/admin/categories",
            json!({ "name": "Motors" }),
            Some(&admin_cookie),
        )
        .await;
    let category_id = category.json()["id"].as_str().unwrap().to_owned();

    let created = app
        .post_with_cookie(
            "/api/admin/components",
            json!({
                "categoryId": category_id,
                "name": "NEMA 17 Stepper",
                "unit": "pieces",
                "trackingMode": "RETURNABLE",
                "storageType": "OPEN",
                "lowStockThreshold": 2,
                "initialStock": 6
            }),
            Some(&admin_cookie),
        )
        .await;
    assert_eq!(created.status(), 201, "{:?}", created.json());
    assert_eq!(created.json()["available"], 6);
    assert_eq!(created.json()["owned"], 6);

    let component_id = uuid::Uuid::parse_str(created.json()["id"].as_str().unwrap()).unwrap();
    let movement_type: String = sqlx::query_scalar(
        "SELECT movement_type::text FROM stock_movements WHERE component_id = $1",
    )
    .bind(component_id)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(movement_type, "RECEIVE");
    app.cleanup().await.unwrap();
}
