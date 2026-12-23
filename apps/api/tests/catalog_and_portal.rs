mod common;

use axum::http::StatusCode;
use uuid::Uuid;

async fn seed_member_session(app: &common::TestApp, member_id: Uuid, email: &str) -> String {
    let user_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status, member_id) VALUES ($1, $2, true, 'Portal Member', 'MEMBER', 'ACTIVE', $3)",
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

#[tokio::test]
async fn member_reads_filtered_catalog_borrowings_and_history() {
    let app = common::spawn_test_app().await;
    let member = app.seed_member("Lin", "NB-50", Some("lin@club.edu")).await;
    let user_cookie = seed_member_session(&app, member, "lin@club.edu").await;
    let category = app.seed_category("Controllers").await;
    let component = app.seed_component_with_stock(category, "Pixhawk", 5).await;
    let hidden = app
        .seed_component(category, "Inactive board", "RETURNABLE", "OPEN", 0, None)
        .await;
    app.seed_component(category, "Bench supply", "RETURNABLE", "LOCKED", 2, None)
        .await;
    sqlx::query("UPDATE components SET active = false WHERE id = $1")
        .bind(hidden)
        .execute(&app.pool)
        .await
        .unwrap();

    let checkout = app.seed_checkout(member).await;
    sqlx::query("UPDATE checkouts SET due_at = now() - interval '2 days' WHERE id = $1")
        .bind(checkout)
        .execute(&app.pool)
        .await
        .unwrap();
    let checkout_item = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 3)",
    )
    .bind(checkout_item)
    .bind(checkout)
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO return_entries (id, reference, checkout_item_id, working_quantity, submitted_by_actor) VALUES ($1, 'RET-PENDING-1', $2, 1, 'MEMBER')",
    )
    .bind(Uuid::new_v4())
    .bind(checkout_item)
    .execute(&app.pool)
    .await
    .unwrap();

    let closed = app.seed_checkout(member).await;
    sqlx::query("UPDATE checkouts SET status = 'CLOSED', closed_at = now() WHERE id = $1")
        .bind(closed)
        .execute(&app.pool)
        .await
        .unwrap();
    let closed_item = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity, returned_working_quantity) VALUES ($1, $2, $3, 1, 1)",
    )
    .bind(closed_item)
    .bind(closed)
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    let request_id = Uuid::new_v4();
    sqlx::query("INSERT INTO requests (id, reference, member_id) VALUES ($1, 'REQ-PORTAL-1', $2)")
        .bind(request_id)
        .bind(member)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO request_items (id, request_id, component_id, quantity) VALUES ($1, $2, $3, 2)",
    )
    .bind(Uuid::new_v4())
    .bind(request_id)
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO consumption_entries (id, reference, member_id, component_id, quantity, unit) VALUES ($1, 'CON-PORTAL-1', $2, $3, 4, 'pieces')",
    )
    .bind(Uuid::new_v4())
    .bind(member)
    .bind(component)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO issue_reports (id, component_id, member_id, description) VALUES ($1, $2, $3, 'Motor cable is loose')",
    )
    .bind(Uuid::new_v4())
    .bind(component)
    .bind(member)
    .execute(&app.pool)
    .await
    .unwrap();

    let catalog = app
        .get_with_cookie(
            "/api/components?q=Pix&storage=OPEN&mode=RETURNABLE",
            &user_cookie,
        )
        .await;
    assert_eq!(catalog.status(), StatusCode::OK);
    assert_eq!(catalog.json()["components"].as_array().unwrap().len(), 1);
    assert_eq!(catalog.json()["components"][0]["id"], component.to_string());
    assert_eq!(catalog.json()["components"][0]["available"], 5);
    assert_eq!(catalog.json()["components"][0]["hasImage"], false);
    let cached_catalog = app
        .redis
        .cache_get::<serde_json::Value>("catalog")
        .await
        .unwrap()
        .expect("catalog is cached after the first read");
    assert_eq!(cached_catalog["components"].as_array().unwrap().len(), 2);
    let unfiltered = app.get_with_cookie("/api/components", &user_cookie).await;
    assert_eq!(unfiltered.json()["components"].as_array().unwrap().len(), 2);

    let borrowings = app
        .get_with_cookie("/api/me/borrowings", &user_cookie)
        .await;
    assert_eq!(borrowings.status(), StatusCode::OK);
    assert_eq!(borrowings.json()["hasOverdue"], true);
    assert_eq!(borrowings.json()["lines"].as_array().unwrap().len(), 1);
    assert_eq!(borrowings.json()["lines"][0]["pendingReturnQuantity"], 1);
    assert_eq!(borrowings.json()["lines"][0]["outstandingQuantity"], 3);
    assert_eq!(borrowings.json()["lines"][0]["overdue"], true);

    let history = app.get_with_cookie("/api/me/history", &user_cookie).await;
    assert_eq!(history.status(), StatusCode::OK);
    assert_eq!(history.json()["checkouts"].as_array().unwrap().len(), 1);
    assert_eq!(history.json()["requests"].as_array().unwrap().len(), 1);
    assert_eq!(history.json()["consumptions"].as_array().unwrap().len(), 1);
    assert_eq!(history.json()["issues"].as_array().unwrap().len(), 1);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn catalog_and_member_history_require_an_active_member_session() {
    let app = common::spawn_test_app().await;
    assert_eq!(
        app.get("/api/components").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get("/api/me/borrowings").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get("/api/me/history").await.status(),
        StatusCode::UNAUTHORIZED
    );
    app.cleanup().await.expect("test schema is removed");
}
