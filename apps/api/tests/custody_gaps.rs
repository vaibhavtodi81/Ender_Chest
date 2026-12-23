//! Regression tests for gaps found in the project-wide audit: audit-trail coverage for
//! locked returns, actual-condition acceptance, close timestamps, component/category
//! guards, member-deactivation races, and cache hygiene.

mod common;

use axum::http::StatusCode;
use newtonbotics_api::services::{
    checkout::{CheckoutLineInput, create_checkout},
    consumption::record_consumption,
    requests::{RequestLineInput, request_locked_items},
};
use serde_json::{Value, json};
use uuid::Uuid;

async fn session_for(app: &common::TestApp, user_id: Uuid) -> String {
    let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&token_hash, user_id, 3600)
        .await
        .unwrap();
    format!("nb_session={raw_token}")
}

async fn admin_session(app: &common::TestApp, linked_member: Option<Uuid>) -> String {
    let admin_id = app
        .seed_admin_user(
            &format!("gap-admin-{}@club.edu", Uuid::new_v4()),
            "Gap Admin",
        )
        .await;
    if let Some(member_id) = linked_member {
        sqlx::query("UPDATE user_accounts SET member_id = $2 WHERE id = $1")
            .bind(admin_id)
            .bind(member_id)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    session_for(app, admin_id).await
}

async fn member_cookie(app: &common::TestApp, member_id: Uuid) -> String {
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM user_accounts WHERE member_id = $1")
            .bind(member_id)
            .fetch_optional(&app.pool)
            .await
            .unwrap();
    let user_id = match existing {
        Some(id) => id,
        None => {
            let id = Uuid::new_v4();
            let email = format!("gap-member-{member_id}@club.edu");
            sqlx::query(
                "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'Gap Member', 'MEMBER', 'ACTIVE', $3)",
            )
            .bind(id)
            .bind(email)
            .bind(member_id)
            .execute(&app.pool)
            .await
            .unwrap();
            id
        }
    };
    session_for(app, user_id).await
}

async fn borrowed_item(
    app: &common::TestApp,
    category: Uuid,
    member: Uuid,
    name: &str,
    storage: &str,
    quantity: i32,
) -> (Uuid, Uuid) {
    let component = app
        .seed_component(category, name, "RETURNABLE", storage, 1, None)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, owned) VALUES ($1, 0, $2, $2)",
    )
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    let checkout = app.seed_checkout(member).await;
    let item = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, $4)",
    )
    .bind(item)
    .bind(checkout)
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    (component, item)
}

async fn submit_locked_return(
    app: &common::TestApp,
    session_cookie: &str,
    item: Uuid,
    working: i32,
    damaged: i32,
    key: &str,
) -> String {
    let response = app
        .post_with_cookie(
            "/api/returns/locked",
            json!({
                "lines": [{ "checkoutItemId": item, "workingQuantity": working, "damagedQuantity": damaged }],
                "idempotencyKey": key
            }),
            Some(session_cookie),
        )
        .await;
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "{:?}",
        response.json()
    );
    response.json()["entries"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn audit_actions(app: &common::TestApp, target: &str) -> Vec<String> {
    // Rows written in one transaction share created_at, so order by name for a stable result.
    sqlx::query_scalar("SELECT action FROM audit_logs WHERE target = $1 ORDER BY action")
        .bind(target)
        .fetch_all(&app.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn locked_return_decisions_are_audited_and_self_acceptance_is_flagged() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Ira", "GAP-1", Some("ira@club.edu")).await;
    let category = app.seed_category("Optics").await;
    let (_, item) = borrowed_item(&app, category, member, "Scope", "LOCKED", 3).await;
    let linked_admin = admin_session(&app, Some(member)).await;
    let other_admin = admin_session(&app, None).await;
    let member_sess = member_cookie(&app, member).await;

    let self_accepted = submit_locked_return(&app, &member_sess, item, 1, 0, "gap-r1").await;
    let accepted = submit_locked_return(&app, &member_sess, item, 1, 0, "gap-r2").await;
    let rejected = submit_locked_return(&app, &member_sess, item, 1, 0, "gap-r3").await;

    let response = app
        .post_with_cookie(
            &format!("/api/admin/returns/{self_accepted}/accept"),
            json!({ "workingQuantity": 1, "damagedQuantity": 0, "idempotencyKey": "gap-a1" }),
            Some(&linked_admin),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK, "{:?}", response.json());
    let response = app
        .post_with_cookie(
            &format!("/api/admin/returns/{accepted}/accept"),
            json!({ "workingQuantity": 1, "damagedQuantity": 0, "idempotencyKey": "gap-a2" }),
            Some(&other_admin),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK, "{:?}", response.json());
    let response = app
        .post_with_cookie(
            &format!("/api/admin/returns/{rejected}/reject"),
            json!({ "reason": "Box was empty" }),
            Some(&other_admin),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK, "{:?}", response.json());

    assert_eq!(
        audit_actions(&app, &format!("returns:{self_accepted}")).await,
        vec!["RETURN_ACCEPTED", "RETURN_SELF_ACCEPTED"]
    );
    assert_eq!(
        audit_actions(&app, &format!("returns:{accepted}")).await,
        vec!["RETURN_ACCEPTED"]
    );
    assert_eq!(
        audit_actions(&app, &format!("returns:{rejected}")).await,
        vec!["RETURN_REJECTED"]
    );
    let reason: Option<String> = sqlx::query_scalar(
        "SELECT reason FROM audit_logs WHERE action = 'RETURN_REJECTED' AND target = $1",
    )
    .bind(format!("returns:{rejected}"))
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(reason.as_deref(), Some("Box was empty"));
}

#[tokio::test]
async fn locked_return_acceptance_records_actual_condition_within_submitted_total() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Jun", "GAP-2", Some("jun@club.edu")).await;
    let category = app.seed_category("Probes").await;
    let (component, item) = borrowed_item(&app, category, member, "Probe", "LOCKED", 3).await;
    let admin = admin_session(&app, None).await;
    let member_sess = member_cookie(&app, member).await;

    let two_working = submit_locked_return(&app, &member_sess, item, 2, 0, "cond-1").await;
    let shifted = app
        .post_with_cookie(
            &format!("/api/admin/returns/{two_working}/accept"),
            json!({ "workingQuantity": 1, "damagedQuantity": 1, "note": "One cracked", "idempotencyKey": "cond-a1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(shifted.status(), StatusCode::OK, "{:?}", shifted.json());
    let balance: (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT available, borrowed, damaged, owned FROM inventory_balances WHERE component_id = $1",
    )
    .bind(component)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(balance, (1, 1, 1, 3));

    let one_submitted = submit_locked_return(&app, &member_sess, item, 1, 0, "cond-2").await;
    let too_many = app
        .post_with_cookie(
            &format!("/api/admin/returns/{one_submitted}/accept"),
            json!({ "workingQuantity": 1, "damagedQuantity": 1, "idempotencyKey": "cond-a2" }),
            Some(&admin),
        )
        .await;
    assert_eq!(
        too_many.status(),
        StatusCode::BAD_REQUEST,
        "{:?}",
        too_many.json()
    );
}

#[tokio::test]
async fn returns_and_write_offs_stamp_decision_and_close_times() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Kit", "GAP-3", Some("kit@club.edu")).await;
    let category = app.seed_category("Cables").await;
    let (_, item) = borrowed_item(&app, category, member, "Cable", "OPEN", 3).await;
    let admin = admin_session(&app, None).await;
    let member_sess = member_cookie(&app, member).await;

    let open_return = app
        .post_with_cookie(
            "/api/returns",
            json!({
                "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 0 }],
                "idempotencyKey": "open-1"
            }),
            Some(&member_sess),
        )
        .await;
    assert_eq!(
        open_return.status(),
        StatusCode::CREATED,
        "{:?}",
        open_return.json()
    );
    let decided: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT decided_at FROM return_entries WHERE checkout_item_id = $1")
            .bind(item)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert!(
        decided.is_some(),
        "open returns are accepted at submission time"
    );

    let written_off = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item}/write-off"),
            json!({ "quantity": 2, "reason": "Lost in transit", "idempotencyKey": "wo-1" }),
            Some(&admin),
        )
        .await;
    assert_eq!(
        written_off.status(),
        StatusCode::OK,
        "{:?}",
        written_off.json()
    );
    let closed: (String, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT c.status::text, c.closed_at FROM checkouts c \
         JOIN checkout_items ci ON ci.checkout_id = c.id WHERE ci.id = $1",
    )
    .bind(item)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(closed.0, "CLOSED");
    assert!(
        closed.1.is_some(),
        "a write-off that closes a loan records closed_at"
    );
}

#[tokio::test]
async fn component_type_changes_and_category_deactivation_respect_open_activity() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Lee", "GAP-4", Some("lee@club.edu")).await;
    let busy_category = app.seed_category("Busy").await;
    let idle_category = app.seed_category("Idle").await;
    let (busy_component, _) =
        borrowed_item(&app, busy_category, member, "Loaned scope", "LOCKED", 1).await;
    let idle_component = app
        .seed_component_with_stock(idle_category, "Idle part", 2)
        .await;
    let admin = admin_session(&app, None).await;

    let blocked = app
        .patch_with_cookie(
            &format!("/api/admin/components/{busy_component}"),
            &admin,
            json!({ "storageType": "OPEN" }),
        )
        .await;
    assert_eq!(
        blocked.status(),
        StatusCode::CONFLICT,
        "{:?}",
        blocked.json()
    );
    assert_eq!(blocked.json()["error"]["code"], "STATE_CONFLICT");
    let renamed = app
        .patch_with_cookie(
            &format!("/api/admin/components/{busy_component}"),
            &admin,
            json!({ "name": "Loaned scope v2" }),
        )
        .await;
    assert_eq!(renamed.status(), StatusCode::OK, "{:?}", renamed.json());

    let blocked_category = app
        .patch_with_cookie(
            &format!("/api/admin/categories/{busy_category}"),
            &admin,
            json!({ "active": false }),
        )
        .await;
    assert_eq!(
        blocked_category.status(),
        StatusCode::CONFLICT,
        "{:?}",
        blocked_category.json()
    );

    let retyped = app
        .patch_with_cookie(
            &format!("/api/admin/components/{idle_component}"),
            &admin,
            json!({ "storageType": "LOCKED" }),
        )
        .await;
    assert_eq!(retyped.status(), StatusCode::OK, "{:?}", retyped.json());
    let deactivated = app
        .patch_with_cookie(
            &format!("/api/admin/categories/{idle_category}"),
            &admin,
            json!({ "active": false }),
        )
        .await;
    assert_eq!(
        deactivated.status(),
        StatusCode::OK,
        "{:?}",
        deactivated.json()
    );
    assert_eq!(deactivated.json()["active"], false);
}

#[tokio::test]
async fn custody_transactions_refuse_a_member_deactivated_after_authentication() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Max", "GAP-5", Some("max@club.edu")).await;
    let category = app.seed_category("Late").await;
    let open = app
        .seed_component_with_stock(category, "Open part", 5)
        .await;
    let locked = app
        .seed_component(category, "Locked part", "RETURNABLE", "LOCKED", 1, None)
        .await;
    let consumable = app
        .seed_component(category, "Consumable", "CONSUMABLE", "OPEN", 1, Some(1))
        .await;
    sqlx::query("UPDATE members SET status = 'INACTIVE' WHERE id = $1")
        .bind(member)
        .execute(&app.pool)
        .await
        .unwrap();

    let mut tx = app.pool.begin().await.unwrap();
    let checkout = create_checkout(
        &mut tx,
        member,
        vec![CheckoutLineInput {
            component_id: open,
            quantity: 1,
        }],
        "late-checkout",
    )
    .await
    .expect_err("inactive members cannot start a checkout");
    assert_eq!(checkout.status, StatusCode::FORBIDDEN);
    drop(tx);

    let mut tx = app.pool.begin().await.unwrap();
    let consumption = record_consumption(&mut tx, member, consumable, 1, "late-consume")
        .await
        .expect_err("inactive members cannot take consumables");
    assert_eq!(consumption.status, StatusCode::FORBIDDEN);
    drop(tx);

    let mut tx = app.pool.begin().await.unwrap();
    let request = request_locked_items(
        &mut tx,
        member,
        vec![RequestLineInput {
            component_id: locked,
            quantity: 1,
        }],
        "late-request",
    )
    .await
    .expect_err("inactive members cannot file locked requests");
    assert_eq!(request.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_personal_data_responses_are_not_cacheable() {
    let app = common::spawn_test_app().await;
    let admin = admin_session(&app, None).await;
    for path in [
        "/api/admin/members",
        "/api/admin/signups",
        "/api/admin/export/inventory.csv",
        "/api/admin/export/transactions.csv",
    ] {
        let response = app.get_with_cookie(path, &admin).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.header("cache-control"), Some("no-store"), "{path}");
    }
}

#[tokio::test]
async fn catalog_cache_is_cleared_by_image_changes_and_write_offs() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Oli", "GAP-7", Some("oli@club.edu")).await;
    let category = app.seed_category("Photos").await;
    let component = app.seed_component_with_stock(category, "Camera", 1).await;
    let admin = admin_session(&app, None).await;
    let stale = json!({ "stale": true });

    app.redis
        .cache_set("catalog", &stale, Some(60))
        .await
        .unwrap();
    let png = include_bytes!("fixtures/one-pixel.png");
    let uploaded = app
        .upload_image(
            &format!("/api/admin/components/{component}/image"),
            &admin,
            "image/png",
            png,
        )
        .await;
    assert_eq!(uploaded.status(), StatusCode::OK);
    let cached: Option<Value> = app.redis.cache_get("catalog").await.unwrap();
    assert!(
        cached.is_none(),
        "uploading a photo invalidates the catalog cache"
    );

    app.redis
        .cache_set("catalog", &stale, Some(60))
        .await
        .unwrap();
    let removed = app
        .delete_with_cookie(&format!("/api/admin/components/{component}/image"), &admin)
        .await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let cached: Option<Value> = app.redis.cache_get("catalog").await.unwrap();
    assert!(
        cached.is_none(),
        "removing a photo invalidates the catalog cache"
    );

    let (_, item) = borrowed_item(&app, category, member, "Lost lens", "OPEN", 1).await;
    app.redis
        .cache_set("catalog", &stale, Some(60))
        .await
        .unwrap();
    let written_off = app
        .post_with_cookie(
            &format!("/api/admin/checkouts/{item}/write-off"),
            json!({ "quantity": 1, "reason": "Lost", "idempotencyKey": "cache-wo" }),
            Some(&admin),
        )
        .await;
    assert_eq!(
        written_off.status(),
        StatusCode::OK,
        "{:?}",
        written_off.json()
    );
    let cached: Option<Value> = app.redis.cache_get("catalog").await.unwrap();
    assert!(
        cached.is_none(),
        "write-offs change borrowed/owned so the catalog cache is dropped"
    );
}

#[tokio::test]
async fn oversized_image_uploads_report_payload_too_large() {
    let app = common::spawn_test_app().await;
    let category = app.seed_category("Big").await;
    let component = app.seed_component_with_stock(category, "Big part", 1).await;
    let admin = admin_session(&app, None).await;
    let huge = vec![0u8; 3 * 1024 * 1024];
    let response = app
        .upload_image(
            &format!("/api/admin/components/{component}/image"),
            &admin,
            "image/png",
            &huge,
        )
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(response.json()["error"]["code"], "IMAGE_TOO_LARGE");
}
