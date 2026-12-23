mod common;

use axum::http::StatusCode;
use serde_json::json;
use uuid::Uuid;

async fn member_session(app: &common::TestApp, member_id: Uuid, email: &str) -> String {
    let user_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'Request Member', 'MEMBER', 'ACTIVE', $3)",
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
            &format!("requests-admin-{}@club.edu", Uuid::new_v4()),
            "Request Admin",
        )
        .await;
    let (raw_token, token_hash) = newtonbotics_api::auth::tokens::generate_opaque_token();
    app.redis
        .put_user_session(&token_hash, admin_id, 3600)
        .await
        .unwrap();
    format!("nb_session={raw_token}")
}

async fn locked_component(
    app: &common::TestApp,
    category: Uuid,
    name: &str,
    quantity: i32,
) -> Uuid {
    let component = app
        .seed_component(category, name, "RETURNABLE", "LOCKED", 1, None)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, owned) VALUES ($1, $2, 0, $2)",
    )
    .bind(component)
    .bind(quantity)
    .execute(&app.pool)
    .await
    .unwrap();
    component
}

async fn request_locked(
    app: &common::TestApp,
    cookie: &str,
    component_id: Uuid,
    quantity: i32,
    key: &str,
) -> common::TestResponse {
    app.post_with_cookie(
        "/api/requests",
        json!({ "lines": [{ "componentId": component_id, "quantity": quantity }], "idempotencyKey": key }),
        Some(cookie),
    )
    .await
}

#[tokio::test]
async fn remote_request_does_not_reserve_stock_and_handover_applies_overdue_override() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Eva", "NB-80", Some("eva@club.edu")).await;
    let remote = member_session(&app, member, "eva@club.edu").await;
    let admin = admin_session(&app).await;
    let category = app.seed_category("Compute").await;
    let locked = locked_component(&app, category, "Jetson", 2).await;

    let requested = request_locked(&app, &remote, locked, 2, "request-1").await;
    assert_eq!(
        requested.status(),
        StatusCode::CREATED,
        "{:?}",
        requested.json()
    );
    assert_eq!(requested.header("cache-control"), Some("no-store"));
    assert_eq!(requested.json()["status"], "PENDING");
    let req_id = requested.json()["id"].as_str().unwrap().to_owned();
    let replay = request_locked(&app, &remote, locked, 2, "request-1").await;
    assert_eq!(replay.status(), StatusCode::CREATED);
    assert_eq!(replay.json(), requested.json());
    let (available, borrowed, owned): (i32, i32, i32) = sqlx::query_as(
        "SELECT available, borrowed, owned FROM inventory_balances WHERE component_id = $1",
    )
    .bind(locked)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!((available, borrowed, owned), (2, 0, 2));
    let mine = app.get_with_cookie("/api/me/requests", &remote).await;
    assert_eq!(mine.status(), StatusCode::OK);
    assert_eq!(mine.header("cache-control"), Some("no-store"));
    assert_eq!(mine.json()["requests"][0]["id"], req_id);

    sqlx::query("UPDATE inventory_balances SET available = 1, other_unavailable = 1 WHERE component_id = $1")
        .bind(locked)
        .execute(&app.pool)
        .await
        .unwrap();
    let short = app
        .post_with_cookie(
            &format!("/api/admin/requests/{req_id}/confirm"),
            json!({ "idempotencyKey": "confirm-short" }),
            Some(&admin),
        )
        .await;
    assert_eq!(short.status(), StatusCode::CONFLICT);
    assert_eq!(short.json()["error"]["code"], "STOCK_CONFLICT");
    let pending_status: String =
        sqlx::query_scalar("SELECT status::text FROM requests WHERE id = $1")
            .bind(Uuid::parse_str(&req_id).unwrap())
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(pending_status, "PENDING");
    sqlx::query("UPDATE inventory_balances SET available = 2, other_unavailable = 0 WHERE component_id = $1")
        .bind(locked)
        .execute(&app.pool)
        .await
        .unwrap();

    let open = app.seed_component_with_stock(category, "Wire", 1).await;
    let old_checkout = app.seed_checkout(member).await;
    sqlx::query("UPDATE checkouts SET due_at = now() - interval '1 day' WHERE id = $1")
        .bind(old_checkout)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(Uuid::new_v4())
    .bind(old_checkout)
    .bind(open)
    .execute(&app.pool)
    .await
    .unwrap();
    let blocked = app
        .post_with_cookie(
            &format!("/api/admin/requests/{req_id}/confirm"),
            json!({ "idempotencyKey": "confirm-overdue" }),
            Some(&admin),
        )
        .await;
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    assert_eq!(blocked.json()["error"]["code"], "OVERDUE_LOANS_BLOCK");

    let overridden = app
        .post_with_cookie(
            &format!("/api/admin/requests/{req_id}/confirm"),
            json!({ "idempotencyKey": "confirm-override", "overrideOverdue": true, "overrideReason": "Returning overdue wire tomorrow" }),
            Some(&admin),
        )
        .await;
    assert_eq!(
        overridden.status(),
        StatusCode::OK,
        "{:?}",
        overridden.json()
    );
    let (available, borrowed): (i32, i32) = sqlx::query_as(
        "SELECT available, borrowed FROM inventory_balances WHERE component_id = $1",
    )
    .bind(locked)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!((available, borrowed), (0, 2));
    let override_audit: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'OVERDUE_HANDOVER_OVERRIDE' AND target = $1 AND reason = $2",
    )
    .bind(format!("requests:{req_id}"))
    .bind("Returning overdue wire tomorrow")
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(override_audit, 1);
    let member_requests = app.get_with_cookie("/api/me/requests", &remote).await;
    assert_eq!(
        member_requests.json()["requests"][0]["linkedCheckoutReference"],
        overridden.json()["checkoutReference"]
    );
    let admin_requests = app.get_with_cookie("/api/admin/requests", &admin).await;
    assert_eq!(admin_requests.status(), StatusCode::OK);
    assert_eq!(admin_requests.header("cache-control"), Some("no-store"));
    assert_eq!(admin_requests.json()["requests"][0]["memberName"], "Eva");
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn concurrent_handover_creates_one_checkout_and_replays_the_winner() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Nia", "NB-81", None).await;
    let remote = member_session(&app, member, "nia@club.edu").await;
    let admin = admin_session(&app).await;
    let category = app.seed_category("Vision").await;
    let component = locked_component(&app, category, "Camera", 2).await;
    let requested = request_locked(&app, &remote, component, 2, "request-race").await;
    let req_id = requested.json()["id"].as_str().unwrap().to_owned();
    app.redis
        .cache_set("catalog", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();
    app.redis
        .cache_set("admin:overview", &json!({ "stale": true }), Some(60))
        .await
        .unwrap();

    let confirm_path = format!("/api/admin/requests/{req_id}/confirm");
    let (first, second) = tokio::join!(
        app.post_with_cookie(
            &confirm_path,
            json!({ "idempotencyKey": "confirm-race-1" }),
            Some(&admin)
        ),
        app.post_with_cookie(
            &confirm_path,
            json!({ "idempotencyKey": "confirm-race-2" }),
            Some(&admin)
        ),
    );
    assert!(
        [first.status(), second.status()].contains(&StatusCode::OK)
            && [first.status(), second.status()].contains(&StatusCode::CONFLICT)
    );
    let winner = if first.status() == StatusCode::OK {
        &first
    } else {
        &second
    };
    let winner_key = if first.status() == StatusCode::OK {
        "confirm-race-1"
    } else {
        "confirm-race-2"
    };
    let conflict = if first.status() == StatusCode::CONFLICT {
        &first
    } else {
        &second
    };
    assert_eq!(conflict.json()["error"]["code"], "STATE_CONFLICT");
    let checkout_id = winner.json()["linkedCheckoutId"].as_str().unwrap();
    let checkouts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM checkouts WHERE member_id = $1")
        .bind(member)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(checkouts, 1);
    let movements: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM stock_movements WHERE source_id = $1 AND movement_type = 'CHECKOUT'",
    )
    .bind(Uuid::parse_str(checkout_id).unwrap())
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(movements, 1);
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
        .post_with_cookie(
            &confirm_path,
            json!({ "idempotencyKey": winner_key }),
            Some(&admin),
        )
        .await;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.json(), winner.json());
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn owner_can_cancel_pending_request_and_admin_can_reject_remotely() {
    let app = common::spawn_test_app().await;
    let member = app
        .seed_member("Tara", "NB-82", Some("tara@club.edu"))
        .await;
    let remote = member_session(&app, member, "tara@club.edu").await;
    let admin = admin_session(&app).await;
    let category = app.seed_category("Cabinet").await;
    let component = locked_component(&app, category, "Telemetry", 3).await;
    let first = request_locked(&app, &remote, component, 1, "request-cancel").await;
    let other_member = app
        .seed_member("Unauthorised", "NB-83", Some("unauthorised@club.edu"))
        .await;
    let other_session = member_session(&app, other_member, "unauthorised@club.edu").await;
    let forbidden_cancel = app
        .post_with_cookie(
            &format!(
                "/api/requests/{}/cancel",
                first.json()["id"].as_str().unwrap()
            ),
            json!({}),
            Some(&other_session),
        )
        .await;
    assert_eq!(forbidden_cancel.status(), StatusCode::NOT_FOUND);
    let pending: String = sqlx::query_scalar("SELECT status::text FROM requests WHERE id = $1")
        .bind(Uuid::parse_str(first.json()["id"].as_str().unwrap()).unwrap())
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(pending, "PENDING");
    let cancel = app
        .post_with_cookie(
            &format!(
                "/api/requests/{}/cancel",
                first.json()["id"].as_str().unwrap()
            ),
            json!({}),
            Some(&remote),
        )
        .await;
    assert_eq!(cancel.status(), StatusCode::OK);
    assert_eq!(cancel.json()["status"], "CANCELLED");

    let second = request_locked(&app, &remote, component, 1, "request-reject").await;
    let reject = app
        .post_with_cookie(
            &format!(
                "/api/admin/requests/{}/reject",
                second.json()["id"].as_str().unwrap()
            ),
            json!({ "reason": "Not needed for this project" }),
            Some(&admin),
        )
        .await;
    assert_eq!(reject.status(), StatusCode::OK);
    assert_eq!(reject.json()["status"], "REJECTED");
    assert_eq!(
        sqlx::query_as::<_, (i32, i32)>(
            "SELECT available, borrowed FROM inventory_balances WHERE component_id = $1",
        )
        .bind(component)
        .fetch_one(&app.pool)
        .await
        .unwrap(),
        (3, 0)
    );
    app.cleanup().await.expect("test schema is removed");
}
