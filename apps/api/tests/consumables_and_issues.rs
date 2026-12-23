mod common;

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

async fn member_session(app: &common::TestApp, member_id: Uuid, email: &str) -> String {
    let user_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'Inventory Member', 'MEMBER', 'ACTIVE', $3)",
    )
    .bind(user_id)
    .bind(email)
    .bind(member_id)
    .execute(&app.pool)
    .await
    .unwrap();
    let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&token_hash, user_id, 3600)
        .await
        .unwrap();
    format!("nb_session={raw_token}")
}

async fn admin_session(app: &common::TestApp) -> String {
    let admin_id = app
        .seed_admin_user(
            &format!("issues-admin-{}@club.edu", Uuid::new_v4()),
            "Issue Admin",
        )
        .await;
    let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&token_hash, admin_id, 3600)
        .await
        .unwrap();
    format!("nb_session={raw_token}")
}

async fn component_with_stock(
    app: &common::TestApp,
    category: Uuid,
    name: &str,
    mode: &str,
    threshold: Option<i32>,
    quantity: i32,
) -> Uuid {
    let component = app
        .seed_component(category, name, mode, "OPEN", 0, threshold)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, damaged, other_unavailable, owned) VALUES ($1, $2, 0, 0, 0, $2)",
    )
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, owned_delta, actor_type, actor_id, reason) VALUES ($1, $2, 'RECEIVE', $3, $3, 'TEST_FIXTURE', 'test', 'seeded test stock')",
    )
    .bind(Uuid::new_v4())
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    component
}

async fn seed_checkout_item(
    app: &common::TestApp,
    member_id: Uuid,
    component_id: Uuid,
    quantity: i32,
    overdue: bool,
) -> Uuid {
    let checkout_id = app.seed_checkout(member_id).await;
    if overdue {
        sqlx::query("UPDATE checkouts SET due_at = now() - interval '1 day' WHERE id = $1")
            .bind(checkout_id)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let item_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, $4)",
    )
    .bind(item_id)
    .bind(checkout_id)
    .bind(component_id)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE inventory_balances SET available = available - $2, borrowed = borrowed + $2 WHERE component_id = $1",
    )
    .bind(component_id)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, borrowed_delta, source_type, source_id, actor_type, actor_id, reason) VALUES ($1, $2, 'CHECKOUT', $3, $4, 'CHECKOUT', $5, 'TEST_FIXTURE', 'test', 'seeded test checkout')",
    )
    .bind(Uuid::new_v4())
    .bind(component_id)
    .bind(-quantity)
    .bind(quantity)
    .bind(checkout_id)
    .execute(&app.pool)
    .await
    .unwrap();
    item_id
}

#[tokio::test]
async fn consumables_enforce_threshold_and_overdue_rules() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Leo", "NB-90", Some("leo@club.edu")).await;
    let member_cookie = member_session(&app, member, "leo@club.edu").await;
    let category = app.seed_category("Consumables").await;
    let ties = component_with_stock(&app, category, "Zip ties", "CONSUMABLE", Some(10), 200).await;

    let below = app
        .post_with_cookie(
            "/api/consumption",
            json!({ "componentId": ties, "quantity": 9, "idempotencyKey": "below-threshold" }),
            Some(&member_cookie),
        )
        .await;
    assert_eq!(below.status(), StatusCode::BAD_REQUEST);
    assert_eq!(below.json()["error"]["code"], "BELOW_THRESHOLD");

    let at = app
        .post_with_cookie(
            "/api/consumption",
            json!({ "componentId": ties, "quantity": 10, "idempotencyKey": "at-threshold" }),
            Some(&member_cookie),
        )
        .await;
    assert_eq!(at.status(), StatusCode::CREATED, "{:?}", at.json());
    assert!(at.json()["reference"].as_str().unwrap().starts_with("CON-"));
    assert_eq!(at.json()["quantity"], 10);
    assert_eq!(at.header("cache-control"), Some("no-store"));
    let replay = app
        .post_with_cookie(
            "/api/consumption",
            json!({ "componentId": ties, "quantity": 10, "idempotencyKey": "at-threshold" }),
            Some(&member_cookie),
        )
        .await;
    assert_eq!(replay.json(), at.json());
    let (available, owned): (i32, i32) =
        sqlx::query_as("SELECT available, owned FROM inventory_balances WHERE component_id = $1")
            .bind(ties)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!((available, owned), (190, 190));

    let above = app
        .post_with_cookie(
            "/api/consumption",
            json!({ "componentId": ties, "quantity": 15, "idempotencyKey": "above-threshold" }),
            Some(&member_cookie),
        )
        .await;
    assert_eq!(above.status(), StatusCode::CREATED);
    assert_eq!(above.json()["quantity"], 15);
    assert_eq!(app_balance(&app, ties).await, (175, 0, 0, 0, 175));

    let open = component_with_stock(&app, category, "Wire", "RETURNABLE", None, 2).await;
    seed_checkout_item(&app, member, open, 1, true).await;
    let overdue = app
        .post_with_cookie(
            "/api/consumption",
            json!({ "componentId": ties, "quantity": 10, "idempotencyKey": "overdue-take" }),
            Some(&member_cookie),
        )
        .await;
    assert_eq!(overdue.status(), StatusCode::CONFLICT);
    assert_eq!(overdue.json()["error"]["code"], "OVERDUE_LOANS_BLOCK");
    assert_eq!(app_balance(&app, ties).await, (175, 0, 0, 0, 175));
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn issue_reports_are_stock_neutral_and_admin_can_repair_and_dispose() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Mia", "NB-91", Some("mia@club.edu")).await;
    let remote = member_session(&app, member, "mia@club.edu").await;
    let other_member = app
        .seed_member("Other", "NB-92", Some("other@club.edu"))
        .await;
    let other = member_session(&app, other_member, "other@club.edu").await;
    let admin = admin_session(&app).await;
    let category = app.seed_category("Esc").await;
    let component = component_with_stock(&app, category, "ESC", "RETURNABLE", None, 4).await;
    let item_id = seed_checkout_item(&app, member, component, 1, false).await;

    let report = app
        .post_with_cookie(
            "/api/issues",
            json!({ "componentId": component, "checkoutItemId": item_id, "description": "Smoke after reconnect" }),
            Some(&remote),
        )
        .await;
    assert_eq!(report.status(), StatusCode::CREATED, "{:?}", report.json());
    let issue_id = report.json()["id"].as_str().unwrap().to_owned();
    assert_eq!(app_balance(&app, component).await, (3, 1, 0, 0, 4));
    let member_issues = app.get_with_cookie("/api/me/issues", &remote).await;
    assert_eq!(member_issues.status(), StatusCode::OK);
    assert_eq!(member_issues.header("cache-control"), Some("no-store"));
    assert_eq!(member_issues.json()["issues"].as_array().unwrap().len(), 1);
    assert_eq!(member_issues.json()["issues"][0]["status"], "OPEN");
    let admin_issues = app.get_with_cookie("/api/admin/issues", &admin).await;
    assert_eq!(admin_issues.status(), StatusCode::OK);
    assert_eq!(admin_issues.header("cache-control"), Some("no-store"));
    assert_eq!(admin_issues.json()["issues"][0]["memberName"], "Mia");
    assert_eq!(admin_issues.json()["issues"][0]["studentId"], "NB-91");

    let foreign = app
        .post_with_cookie(
            "/api/issues",
            json!({ "componentId": component, "checkoutItemId": item_id, "description": "Foreign line" }),
            Some(&other),
        )
        .await;
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    let mismatch = app
        .post_with_cookie(
            "/api/issues",
            json!({ "componentId": Uuid::new_v4(), "checkoutItemId": item_id, "description": "Wrong component" }),
            Some(&remote),
        )
        .await;
    assert_eq!(mismatch.status(), StatusCode::FORBIDDEN);

    let under_review = app
        .post_with_cookie(
            &format!("/api/admin/issues/{issue_id}/status"),
            json!({ "status": "UNDER_REVIEW", "note": "Bench test started", "idempotencyKey": "issue-under-review" }),
            Some(&admin),
        )
        .await;
    assert_eq!(
        under_review.status(),
        StatusCode::OK,
        "{:?}",
        under_review.json()
    );
    let under_review_replay = app
        .post_with_cookie(
            &format!("/api/admin/issues/{issue_id}/status"),
            json!({ "status": "UNDER_REVIEW", "note": "Bench test started", "idempotencyKey": "issue-under-review" }),
            Some(&admin),
        )
        .await;
    assert_eq!(under_review_replay.json(), under_review.json());
    let resolved = app
        .post_with_cookie(
            &format!("/api/admin/issues/{issue_id}/status"),
            json!({ "status": "RESOLVED", "note": "Connector re-soldered", "idempotencyKey": "issue-resolved" }),
            Some(&admin),
        )
        .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    let updated = app.get_with_cookie("/api/me/issues", &remote).await;
    assert_eq!(updated.json()["issues"][0]["status"], "RESOLVED");
    assert_eq!(
        updated.json()["issues"][0]["resolutionNotes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let reclassify = app
        .post_with_cookie(
            "/api/admin/stock-adjustments",
            json!({ "mode": "RECLASSIFY", "componentId": component, "fromBucket": "available", "toBucket": "damaged", "quantity": 2, "reason": "Burnt during bench test", "idempotencyKey": "seed-damage" }),
            Some(&admin),
        )
        .await;
    assert_eq!(
        reclassify.status(),
        StatusCode::OK,
        "{:?}",
        reclassify.json()
    );
    let repair = app
        .post_with_cookie(
            "/api/admin/repairs",
            json!({ "componentId": component, "quantity": 1, "note": "Resoldered", "idempotencyKey": "repair-1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(repair.status(), StatusCode::OK, "{:?}", repair.json());
    let repair_replay = app
        .post_with_cookie(
            "/api/admin/repairs",
            json!({ "componentId": component, "quantity": 1, "note": "Resoldered", "idempotencyKey": "repair-1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(repair_replay.json(), repair.json());
    let disposal = app
        .post_with_cookie(
            "/api/admin/disposals",
            json!({ "componentId": component, "quantity": 1, "bucket": "damaged", "reason": "Burned MOSFET", "idempotencyKey": "dispose-1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(disposal.status(), StatusCode::OK, "{:?}", disposal.json());
    assert_eq!(app_balance(&app, component).await, (2, 1, 0, 0, 3));
    let repair_movements: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM stock_movements WHERE component_id = $1 AND movement_type = 'REPAIR'",
    )
    .bind(component)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let disposal_movements: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM stock_movements WHERE component_id = $1 AND movement_type = 'DISPOSAL'",
    )
    .bind(component)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!((repair_movements, disposal_movements), (1, 1));
    app.cleanup().await.expect("test schema is removed");
}

async fn app_balance(app: &common::TestApp, component_id: Uuid) -> (i32, i32, i32, i32, i32) {
    sqlx::query_as(
        "SELECT available, borrowed, damaged, other_unavailable, owned FROM inventory_balances WHERE component_id = $1",
    )
    .bind(component_id)
    .fetch_one(&app.pool)
    .await
    .unwrap()
}
