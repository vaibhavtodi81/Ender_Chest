mod common;

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

async fn member_session(app: &common::TestApp, member_id: Uuid, email: &str) -> String {
    let user_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'Return Member', 'MEMBER', 'ACTIVE', $3)",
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
            &format!("returns-admin-{}@club.edu", Uuid::new_v4()),
            "Returns Admin",
        )
        .await;
    let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&token_hash, admin_id, 3600)
        .await
        .unwrap();
    format!("nb_session={raw_token}")
}

async fn member_cookie(app: &common::TestApp, member_id: Uuid) -> String {
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM user_accounts WHERE member_id = $1")
            .bind(member_id)
            .fetch_optional(&app.pool)
            .await
            .unwrap();
    match existing {
        Some(user_id) => {
            let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
            app.redis
                .put_user_session(&token_hash, user_id, 3600)
                .await
                .unwrap();
            format!("nb_session={raw_token}")
        }
        None => member_session(app, member_id, &format!("return-{member_id}@club.edu")).await,
    }
}

async fn checkout_item(
    app: &common::TestApp,
    member_id: Uuid,
    component_id: Uuid,
    quantity: i32,
) -> Uuid {
    let checkout_id = app.seed_checkout(member_id).await;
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
    item_id
}

async fn balance(app: &common::TestApp, component_id: Uuid) -> (i32, i32, i32, i32) {
    sqlx::query_as(
        "SELECT available, borrowed, damaged, owned FROM inventory_balances WHERE component_id = $1",
    )
    .bind(component_id)
    .fetch_one(&app.pool)
    .await
    .unwrap()
}

async fn set_as_borrowed(app: &common::TestApp, component_id: Uuid, quantity: i32) {
    sqlx::query(
        "UPDATE inventory_balances SET available = 0, borrowed = $2, owned = $2 WHERE component_id = $1",
    )
    .bind(component_id)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn open_partial_return_rejects_over_return() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Zoe", "NB-70", Some("zoe@club.edu")).await;
    let member_sess = member_session(&app, member, "zoe@club.edu").await;
    let category = app.seed_category("Boards").await;
    let component = app.seed_component_with_stock(category, "Arduino", 5).await;
    let item = checkout_item(&app, member, component, 5).await;
    set_as_borrowed(&app, component, 5).await;
    app.redis
        .cache_set("catalog", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();
    app.redis
        .cache_set("admin:overview", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();

    let accepted_payload = json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 3, "damagedQuantity": 1, "note": "Bent header" }], "idempotencyKey": "return-open-1" });
    let accepted = app
        .post_with_cookie("/api/returns", accepted_payload.clone(), Some(&member_sess))
        .await;
    assert_eq!(
        accepted.status(),
        StatusCode::CREATED,
        "{:?}",
        accepted.json()
    );
    assert_eq!(accepted.header("cache-control"), Some("no-store"));
    assert_eq!(balance(&app, component).await, (3, 1, 1, 5));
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
    let replay = app
        .post_with_cookie("/api/returns", accepted_payload, Some(&member_sess))
        .await;
    assert_eq!(replay.status(), StatusCode::CREATED);
    assert_eq!(replay.json(), accepted.json());
    let issue_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM issue_reports WHERE member_id = $1 AND status = 'OPEN'",
    )
    .bind(member)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(issue_count, 1);

    let over = app
        .post_with_cookie(
            "/api/returns",
            json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 2, "damagedQuantity": 0 }], "idempotencyKey": "return-open-over" }),
            Some(&member_sess),
        )
        .await;
    assert_eq!(over.status(), StatusCode::CONFLICT);
    assert_eq!(over.json()["error"]["code"], "RETURN_EXCEEDS_OUTSTANDING");

    let closed = app
        .post_with_cookie(
            "/api/returns",
            json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "return-open-close" }),
            Some(&member_sess),
        )
        .await;
    assert_eq!(closed.status(), StatusCode::CREATED);
    let status: String =
        sqlx::query_scalar("SELECT status::text FROM checkouts WHERE member_id = $1")
            .bind(member)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(status, "CLOSED");
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn locked_return_reserves_pending_quantity_until_admin_acceptance() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Kai", "NB-71", Some("kai@club.edu")).await;
    let remote = member_session(&app, member, "kai@club.edu").await;
    let category = app.seed_category("LiDAR").await;
    let component = app
        .seed_component(category, "RPLiDAR", "RETURNABLE", "LOCKED", 1, None)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, owned) VALUES ($1, 0, 2, 2)",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let item = checkout_item(&app, member, component, 2).await;
    let admin = admin_session(&app).await;

    let submitted = app
        .post_with_cookie(
            "/api/returns/locked",
            json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 1 }], "idempotencyKey": "locked-return-1" }),
            Some(&remote),
        )
        .await;
    assert_eq!(
        submitted.status(),
        StatusCode::CREATED,
        "{:?}",
        submitted.json()
    );
    assert_eq!(submitted.header("cache-control"), Some("no-store"));
    assert_eq!(balance(&app, component).await, (0, 2, 0, 2));
    let pending = app.get_with_cookie("/api/me/returns", &remote).await;
    assert_eq!(pending.status(), StatusCode::OK);
    assert_eq!(pending.header("cache-control"), Some("no-store"));
    assert_eq!(pending.json()["returns"].as_array().unwrap().len(), 1);
    let admin_list = app.get_with_cookie("/api/admin/returns", &admin).await;
    assert_eq!(admin_list.status(), StatusCode::OK);
    assert_eq!(admin_list.header("cache-control"), Some("no-store"));

    let duplicate = app
        .post_with_cookie(
            "/api/returns/locked",
            json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "locked-return-2" }),
            Some(&remote),
        )
        .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert_eq!(
        duplicate.json()["error"]["code"],
        "RETURN_EXCEEDS_OUTSTANDING"
    );

    let return_id = submitted.json()["entries"][0]["id"].as_str().unwrap();
    let accept_path = format!("/api/admin/returns/{return_id}/accept");
    let (first_accept, second_accept) = tokio::join!(
        app.post_with_cookie(
            &accept_path,
            json!({ "workingQuantity": 1, "damagedQuantity": 1, "note": "One unit is damaged", "idempotencyKey": "accept-1" }),
            Some(&admin),
        ),
        app.post_with_cookie(
            &accept_path,
            json!({ "workingQuantity": 1, "damagedQuantity": 1, "note": "One unit is damaged", "idempotencyKey": "accept-2" }),
            Some(&admin),
        ),
    );
    assert!(
        [first_accept.status(), second_accept.status()].contains(&StatusCode::OK)
            && [first_accept.status(), second_accept.status()].contains(&StatusCode::CONFLICT)
    );
    let (accepted, winner_key) = if first_accept.status() == StatusCode::OK {
        (&first_accept, "accept-1")
    } else {
        (&second_accept, "accept-2")
    };
    let conflict_accept = if first_accept.status() == StatusCode::CONFLICT {
        &first_accept
    } else {
        &second_accept
    };
    assert_eq!(conflict_accept.json()["error"]["code"], "STATE_CONFLICT");
    assert_eq!(balance(&app, component).await, (1, 0, 1, 2));
    let replay = app
        .post_with_cookie(
            &accept_path,
            json!({ "workingQuantity": 1, "damagedQuantity": 1, "note": "One unit is damaged", "idempotencyKey": winner_key }),
            Some(&admin),
        )
        .await;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.json(), accepted.json());
    let duplicate_accept = app
        .post_with_cookie(
            &format!("/api/admin/returns/{return_id}/accept"),
            json!({ "workingQuantity": 1, "damagedQuantity": 1, "idempotencyKey": "accept-2" }),
            Some(&admin),
        )
        .await;
    assert_eq!(duplicate_accept.status(), StatusCode::CONFLICT);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn concurrent_open_return_submission_only_accepts_the_outstanding_quantity_once() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Mina", "NB-72", None).await;
    let category = app.seed_category("Motors").await;
    let component = app.seed_component_with_stock(category, "Stepper", 1).await;
    let item = checkout_item(&app, member, component, 1).await;
    set_as_borrowed(&app, component, 1).await;
    let member_sess = member_cookie(&app, member).await;

    let (first, second) = tokio::join!(
        app.post_with_cookie("/api/returns", json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "return-race-1" }), Some(&member_sess)),
        app.post_with_cookie("/api/returns", json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "return-race-2" }), Some(&member_sess)),
    );
    assert!(
        [first.status(), second.status()].contains(&StatusCode::CREATED)
            && [first.status(), second.status()].contains(&StatusCode::CONFLICT)
    );
    let conflict = if first.status() == StatusCode::CONFLICT {
        &first
    } else {
        &second
    };
    assert_eq!(
        conflict.json()["error"]["code"],
        "RETURN_EXCEEDS_OUTSTANDING"
    );
    assert_eq!(balance(&app, component).await, (1, 0, 0, 1));
    let movements: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE movement_type = 'RETURN'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(movements, 1);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn admin_can_reject_a_pending_locked_return_remotely() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Noah", "NB-73", None).await;
    let category = app.seed_category("Radio").await;
    let component = app
        .seed_component(category, "Transceiver", "RETURNABLE", "LOCKED", 0, None)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, owned) VALUES ($1, 0, 1, 1)",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let item = checkout_item(&app, member, component, 1).await;
    let admin = admin_session(&app).await;
    let member_sess = member_cookie(&app, member).await;
    let submitted = app
        .post_with_cookie(
            "/api/returns/locked",
            json!({ "lines": [{ "checkoutItemId": item, "workingQuantity": 1, "damagedQuantity": 0 }], "idempotencyKey": "reject-lr-1" }),
            Some(&member_sess),
        )
        .await;
    let return_id = submitted.json()["entries"][0]["id"].as_str().unwrap();
    let rejected = app
        .post_with_cookie(
            &format!("/api/admin/returns/{return_id}/reject"),
            json!({ "reason": "Incorrect component" }),
            Some(&admin),
        )
        .await;
    assert_eq!(rejected.status(), StatusCode::OK);
    assert_eq!(rejected.header("cache-control"), Some("no-store"));
    assert_eq!(rejected.json()["status"], "REJECTED");
    assert_eq!(balance(&app, component).await, (0, 1, 0, 1));
    app.cleanup().await.expect("test schema is removed");
}
