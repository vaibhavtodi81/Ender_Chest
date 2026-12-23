mod common;

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

async fn admin_session(app: &common::TestApp) -> String {
    let id = app
        .seed_admin_user(
            &format!("history-admin-{}@club.edu", Uuid::new_v4()),
            "History Admin",
        )
        .await;
    let (raw, hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis.put_user_session(&hash, id, 3600).await.unwrap();
    format!("nb_session={raw}")
}

async fn member_session(app: &common::TestApp, member: Uuid, email: &str) -> String {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'History Member', 'MEMBER', 'ACTIVE', $3)",
    )
    .bind(id)
    .bind(email)
    .bind(member)
    .execute(&app.pool)
    .await
    .unwrap();
    let (raw, hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis.put_user_session(&hash, id, 3600).await.unwrap();
    format!("nb_session={raw}")
}

async fn checkout_item(
    app: &common::TestApp,
    member: Uuid,
    component: Uuid,
    quantity: i32,
    overdue: bool,
) -> (Uuid, Uuid) {
    let checkout = app.seed_checkout(member).await;
    if overdue {
        sqlx::query("UPDATE checkouts SET due_at = now() - interval '3 days' WHERE id = $1")
            .bind(checkout)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let item_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, $4)",
    )
    .bind(item_id)
    .bind(checkout)
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE inventory_balances SET available = available - $2, borrowed = borrowed + $2 WHERE component_id = $1",
    )
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, borrowed_delta, source_type, source_id, actor_type, actor_id, reason) VALUES ($1, $2, 'CHECKOUT', $3, $4, 'CHECKOUT', $5, 'MEMBER', $6, 'seeded checkout')",
    )
    .bind(Uuid::new_v4())
    .bind(component)
    .bind(-quantity)
    .bind(quantity)
    .bind(checkout)
    .bind(member.to_string())
    .execute(&app.pool)
    .await
    .unwrap();
    (checkout, item_id)
}

#[tokio::test]
async fn reconciliation_matches_after_write_off_and_clears_overdue_member() {
    let app = common::spawn_test_app().await;
    let admin = admin_session(&app).await;
    let member = app.seed_member("Neil", "NB-95", None).await;
    let category = app.seed_category("Tools").await;
    let component = app
        .seed_component_with_stock(category, "Multimeter", 10)
        .await;
    let (checkout_id, item_id) = checkout_item(&app, member, component, 3, true).await;

    let first = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item_id}/write-off"),
            json!({ "quantity": 1, "reason": "Lost at competition", "idempotencyKey": "write-off-1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(first.status(), StatusCode::OK, "{:?}", first.json());
    let first_replay = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item_id}/write-off"),
            json!({ "quantity": 1, "reason": "Lost at competition", "idempotencyKey": "write-off-1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(first_replay.json(), first.json());

    let reconciliation = app
        .get_with_cookie(&format!("/api/admin/reconciliation/{component}"), &admin)
        .await;
    assert_eq!(reconciliation.status(), StatusCode::OK);
    assert_eq!(reconciliation.json()["balance"]["owned"], 9);
    assert_eq!(reconciliation.json()["balance"]["borrowed"], 2);
    assert_eq!(reconciliation.json()["openLoanOutstanding"], 2);
    assert_eq!(reconciliation.json()["consistent"], true);
    assert_eq!(
        reconciliation.json()["mismatches"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let too_much = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item_id}/write-off"),
            json!({ "quantity": 3, "reason": "Too much", "idempotencyKey": "write-off-too-much" }),
            Some(&admin),
        )
        .await;
    assert_eq!(too_much.status(), StatusCode::CONFLICT);
    assert_eq!(too_much.json()["error"]["code"], "STOCK_CONFLICT");

    let second = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item_id}/write-off"),
            json!({ "quantity": 2, "reason": "Unrecoverable", "idempotencyKey": "write-off-2" }),
            Some(&admin),
        )
        .await;
    assert_eq!(second.status(), StatusCode::OK, "{:?}", second.json());
    let status: String = sqlx::query_scalar("SELECT status::text FROM checkouts WHERE id = $1")
        .bind(checkout_id)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(status, "CLOSED");
    let overdue = app.get_with_cookie("/api/admin/overdue", &admin).await;
    assert_eq!(overdue.status(), StatusCode::OK);
    assert_eq!(overdue.json()["lines"].as_array().unwrap().len(), 0);
    let reconciliation = app
        .get_with_cookie(&format!("/api/admin/reconciliation/{component}"), &admin)
        .await;
    assert_eq!(reconciliation.json()["consistent"], true);
    assert_eq!(reconciliation.json()["balance"]["owned"], 7);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn transactions_filter_paginate_and_keep_inactive_names_and_contact_notes() {
    let app = common::spawn_test_app().await;
    let admin = admin_session(&app).await;
    let member = app
        .seed_member("Omar", "NB-96", Some("omar@club.edu"))
        .await;
    let category = app.seed_category("Meters").await;
    let component = app.seed_component_with_stock(category, "Scope", 8).await;
    let (_, first_item) = checkout_item(&app, member, component, 1, true).await;
    let (_, second_item) = checkout_item(&app, member, component, 1, true).await;
    sqlx::query("UPDATE members SET status = 'INACTIVE' WHERE id = $1")
        .bind(member)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE components SET active = false WHERE id = $1")
        .bind(component)
        .execute(&app.pool)
        .await
        .unwrap();

    let first_page = app
        .get_with_cookie(
            &format!("/api/admin/transactions?memberId={member}&componentId={component}&status=CHECKOUT&overdue=true&limit=1"),
            &admin,
        )
        .await;
    assert_eq!(
        first_page.status(),
        StatusCode::OK,
        "{:?}",
        first_page.json()
    );
    assert_eq!(
        first_page.json()["transactions"].as_array().unwrap().len(),
        1
    );
    assert_eq!(first_page.json()["transactions"][0]["memberName"], "Omar");
    assert_eq!(
        first_page.json()["transactions"][0]["componentName"],
        "Scope"
    );
    let cursor = first_page.json()["nextCursor"].as_str().unwrap();
    let second_page = app
        .get_with_cookie(
            &format!("/api/admin/transactions?memberId={member}&componentId={component}&status=CHECKOUT&overdue=true&limit=1&cursor={cursor}"),
            &admin,
        )
        .await;
    assert_eq!(
        second_page.status(),
        StatusCode::OK,
        "{:?}",
        second_page.json()
    );
    assert_eq!(
        second_page.json()["transactions"].as_array().unwrap().len(),
        1
    );
    assert_ne!(
        first_page.json()["transactions"][0]["id"],
        second_page.json()["transactions"][0]["id"]
    );

    let note = app
        .post_with_cookie(
            "/api/admin/overdue/notes",
            json!({ "memberId": member, "note": "Left voicemail with project mentor" }),
            Some(&admin),
        )
        .await;
    assert_eq!(note.status(), StatusCode::CREATED, "{:?}", note.json());
    let notes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'OVERDUE_CONTACT' AND target = $1",
    )
    .bind(format!("members:{member}"))
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(notes, 1);
    let overdue = app.get_with_cookie("/api/admin/overdue", &admin).await;
    assert_eq!(overdue.status(), StatusCode::OK);
    assert_eq!(
        overdue.json()["lines"][0]["contactNotes"][0]["note"],
        "Left voicemail with project mentor"
    );
    let csv = app
        .get_with_cookie(
            &format!("/api/admin/transactions.csv?memberId={member}&componentId={component}&status=CHECKOUT"),
            &admin,
        )
        .await;
    assert_eq!(csv.status(), StatusCode::OK);
    assert!(csv.header("content-type").unwrap().contains("text/csv"));
    assert!(csv.text().contains("Omar"));
    assert!(csv.text().contains("Scope"));
    let _ = (first_item, second_item);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn reconciliation_reports_journal_drift_by_bucket() {
    let app = common::spawn_test_app().await;
    let admin = admin_session(&app).await;
    let category = app.seed_category("Sensors").await;
    let component = app.seed_component_with_stock(category, "Lidar", 7).await;
    sqlx::query(
        "UPDATE inventory_balances SET available = available + 1, owned = owned + 1 WHERE component_id = $1",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let report = app
        .get_with_cookie(&format!("/api/admin/reconciliation/{component}"), &admin)
        .await;
    assert_eq!(report.status(), StatusCode::OK);
    assert_eq!(report.json()["consistent"], false);
    assert_eq!(report.json()["mismatches"][0]["bucket"], "available");
    assert_eq!(report.json()["mismatches"][0]["balance"], 8);
    assert_eq!(report.json()["mismatches"][0]["movementTotal"], 7);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn a_return_and_writeoff_cannot_settle_the_same_unit_twice() {
    let app = common::spawn_test_app().await;
    let admin = admin_session(&app).await;
    let member = app
        .seed_member("Mira", "NB-97", Some("mira@club.edu"))
        .await;
    let member_sess = member_session(&app, member, "mira@club.edu").await;
    let category = app.seed_category("Motors").await;
    let component = app.seed_component_with_stock(category, "Servo", 1).await;
    let (_, item_id) = checkout_item(&app, member, component, 1, false).await;
    let return_request = app.post_with_cookie(
        "/api/returns",
        json!({ "lines": [{ "checkoutItemId": item_id, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "race-return" }),
        Some(&member_sess),
    );
    let writeoff_path = format!("/api/admin/checkouts/{item_id}/write-off");
    let writeoff_request = app.post_with_cookie(
        &writeoff_path,
        json!({ "quantity": 1, "reason": "Lost", "idempotencyKey": "race-write-off" }),
        Some(&admin),
    );
    let (returned, written_off) = tokio::join!(return_request, writeoff_request);
    assert!(
        (returned.status() == StatusCode::CREATED && written_off.status() == StatusCode::CONFLICT)
            || (returned.status() == StatusCode::CONFLICT
                && written_off.status() == StatusCode::OK),
        "return={:?}, write-off={:?}",
        returned.json(),
        written_off.json()
    );
    let (available, borrowed, _damaged, _other, owned): (i32, i32, i32, i32, i32) = sqlx::query_as(
        "SELECT available, borrowed, damaged, other_unavailable, owned FROM inventory_balances WHERE component_id = $1",
    )
    .bind(component)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(borrowed, 0);
    assert_eq!(available + owned, if available == 1 { 2 } else { 0 });
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn pending_locked_return_quantity_cannot_be_written_off() {
    let app = common::spawn_test_app().await;
    let admin = admin_session(&app).await;
    let member = app
        .seed_member("Ravi", "NB-98", Some("ravi@club.edu"))
        .await;
    let member_sess = member_session(&app, member, "ravi@club.edu").await;
    let category = app.seed_category("Enclosures").await;
    let component = app
        .seed_component(category, "Sensor case", "RETURNABLE", "LOCKED", 1, None)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, damaged, other_unavailable, owned) VALUES ($1, 1, 0, 0, 0, 1)",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, owned_delta, actor_type, actor_id, reason) VALUES ($1, $2, 'RECEIVE', 1, 1, 'TEST_FIXTURE', 'test', 'seeded stock')",
    )
    .bind(Uuid::new_v4())
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let (_, item_id) = checkout_item(&app, member, component, 1, false).await;
    let pending = app
        .post_with_cookie(
            "/api/returns/locked",
            json!({ "lines": [{ "checkoutItemId": item_id, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "locked-return-pending" }),
            Some(&member_sess),
        )
        .await;
    assert_eq!(
        pending.status(),
        StatusCode::CREATED,
        "{:?}",
        pending.json()
    );
    let return_id = pending.json()["entries"][0]["id"].as_str().unwrap();
    let blocked = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item_id}/write-off"),
            json!({ "quantity": 1, "reason": "Lost", "idempotencyKey": "write-off-pending-return" }),
            Some(&admin),
        )
        .await;
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    assert_eq!(blocked.json()["error"]["code"], "STOCK_CONFLICT");
    let reject = app
        .post_with_cookie(
            &format!("/api/admin/returns/{return_id}/reject"),
            json!({ "reason": "Item was not presented" }),
            Some(&admin),
        )
        .await;
    assert_eq!(reject.status(), StatusCode::OK);
    let allowed = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item_id}/write-off"),
            json!({ "quantity": 1, "reason": "Confirmed lost", "idempotencyKey": "write-off-after-return-reject" }),
            Some(&admin),
        )
        .await;
    assert_eq!(allowed.status(), StatusCode::OK, "{:?}", allowed.json());
    app.cleanup().await.expect("test schema is removed");
}
