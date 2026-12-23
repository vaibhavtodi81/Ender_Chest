mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

async fn seed_member_session(app: &common::TestApp, member_id: Uuid, email: &str) -> String {
    let user_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'Checkout Member', 'MEMBER', 'ACTIVE', $3)",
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

async fn authorized_member_session(app: &common::TestApp, member_id: Uuid) -> String {
    seed_member_session(app, member_id, &format!("checkout-{member_id}@club.edu")).await
}

async fn stock_balance(app: &common::TestApp, component_id: Uuid) -> (i32, i32, i32) {
    sqlx::query_as(
        "SELECT available, borrowed, owned FROM inventory_balances WHERE component_id = $1",
    )
    .bind(component_id)
    .fetch_one(&app.pool)
    .await
    .unwrap()
}

async fn submit_checkout(
    app: &common::TestApp,
    cookie: &str,
    component_id: Uuid,
    quantity: i32,
    key: &str,
) -> common::TestResponse {
    app.post_with_cookie(
        "/api/checkouts",
        json!({
            "lines": [{ "componentId": component_id, "quantity": quantity }],
            "idempotencyKey": key,
        }),
        Some(cookie),
    )
    .await
}

#[tokio::test]
async fn unauthenticated_checkout_is_blocked_with_401() {
    let app = common::spawn_test_app().await;
    let category = app.seed_category("Cables").await;
    let component = app.seed_component_with_stock(category, "Jumper", 5).await;

    let response = app
        .post(
            "/api/checkouts",
            json!({
                "lines": [{ "componentId": component, "quantity": 1 }],
                "idempotencyKey": "unauth-checkout-1",
            }),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn concurrent_checkout_last_unit_has_one_winner_and_idempotency_replays_or_conflicts() {
    let app = common::spawn_test_app().await;
    let member1 = app.seed_member("A", "NB-61", None).await;
    let member2 = app.seed_member("B", "NB-62", None).await;
    let category = app.seed_category("Sensors").await;
    let component = app
        .seed_component_with_stock(category, "Ultrasonic", 1)
        .await;
    sqlx::query("UPDATE app_settings SET value = '7' WHERE key = 'default_loan_days'")
        .execute(&app.pool)
        .await
        .unwrap();
    let cookie1 = authorized_member_session(&app, member1).await;
    let cookie2 = authorized_member_session(&app, member2).await;
    app.redis
        .cache_set("catalog", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();
    app.redis
        .cache_set("admin:overview", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        submit_checkout(&app, &cookie1, component, 1, "race-1"),
        submit_checkout(&app, &cookie2, component, 1, "race-2"),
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
    assert_eq!(conflict.json()["error"]["code"], "STOCK_CONFLICT");
    assert_eq!(stock_balance(&app, component).await, (0, 1, 1));
    let checkout_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM checkouts")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(checkout_count, 1);

    let (winner_cookie, winner_key, original): (&str, &str, &Value) =
        if first.status() == StatusCode::CREATED {
            (&cookie1, "race-1", first.json())
        } else {
            (&cookie2, "race-2", second.json())
        };
    let reference = original["reference"].as_str().unwrap();
    assert!(reference.starts_with("CHK-") && reference.len() == 14);
    assert!(
        reference[4..]
            .chars()
            .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit())
    );
    let due_at = chrono::DateTime::parse_from_rfc3339(original["dueAt"].as_str().unwrap())
        .unwrap()
        .with_timezone(&chrono::Utc);
    let due_in = due_at - chrono::Utc::now();
    assert!(due_in.num_days() >= 6 && due_in.num_days() <= 7);
    assert_eq!(app.redis.cache_get::<Value>("catalog").await.unwrap(), None);
    assert_eq!(
        app.redis
            .cache_get::<Value>("admin:overview")
            .await
            .unwrap(),
        None
    );
    let movement: (String, i32, i32, String) = sqlx::query_as(
        "SELECT movement_type::text, available_delta, borrowed_delta, source_type FROM stock_movements WHERE source_type = 'CHECKOUT'",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(movement, ("CHECKOUT".into(), -1, 1, "CHECKOUT".into()));
    let replay = submit_checkout(&app, winner_cookie, component, 1, winner_key).await;
    assert_eq!(replay.status(), StatusCode::CREATED);
    assert_eq!(replay.json(), original);
    let mismatch = submit_checkout(&app, winner_cookie, component, 2, winner_key).await;
    assert_eq!(mismatch.status(), StatusCode::CONFLICT);
    assert_eq!(mismatch.json()["error"]["code"], "IDEMPOTENCY_CONFLICT");
    assert_eq!(stock_balance(&app, component).await, (0, 1, 1));
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn checkout_rejects_empty_non_open_non_returnable_and_nonpositive_lines() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Ari", "NB-64", None).await;
    let category = app.seed_category("Parts").await;
    let locked = app
        .seed_component(category, "Locked sensor", "RETURNABLE", "LOCKED", 0, None)
        .await;
    let consumable = app
        .seed_component(category, "Solder", "CONSUMABLE", "OPEN", 0, Some(5))
        .await;
    let open = app
        .seed_component(category, "Wire", "RETURNABLE", "OPEN", 0, None)
        .await;
    let cookie = authorized_member_session(&app, member).await;

    let empty = app
        .post_with_cookie(
            "/api/checkouts",
            json!({ "lines": [], "idempotencyKey": "empty-lines" }),
            Some(&cookie),
        )
        .await;
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
    let zero = submit_checkout(&app, &cookie, open, 0, "zero-quantity").await;
    assert_eq!(zero.status(), StatusCode::BAD_REQUEST);
    let locked_result = submit_checkout(&app, &cookie, locked, 1, "locked-item").await;
    assert_eq!(locked_result.status(), StatusCode::BAD_REQUEST);
    let consumable_result = submit_checkout(&app, &cookie, consumable, 1, "consumable-item").await;
    assert_eq!(consumable_result.status(), StatusCode::BAD_REQUEST);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn overdue_member_cannot_open_another_checkout() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Overdue", "NB-63", None).await;
    let category = app.seed_category("Power").await;
    let overdue_component = app.seed_component_with_stock(category, "Battery", 2).await;
    let requested_component = app.seed_component_with_stock(category, "Charger", 2).await;
    let checkout = app.seed_checkout(member).await;
    sqlx::query("UPDATE checkouts SET due_at = now() - interval '1 day' WHERE id = $1")
        .bind(checkout)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(Uuid::new_v4())
    .bind(checkout)
    .bind(overdue_component)
    .execute(&app.pool)
    .await
    .unwrap();
    let cookie = authorized_member_session(&app, member).await;
    let response = submit_checkout(&app, &cookie, requested_component, 1, "overdue-block").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(response.json()["error"]["code"], "OVERDUE_LOANS_BLOCK");
    assert_eq!(stock_balance(&app, requested_component).await, (2, 0, 2));
    app.cleanup().await.expect("test schema is removed");
}
