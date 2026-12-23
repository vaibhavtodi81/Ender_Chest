mod common;

use uuid::Uuid;

#[tokio::test]
async fn drops_legacy_cards_table_and_enum() {
    let app = common::spawn_test_app().await;
    let table_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = current_schema() AND table_name = 'cards')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let type_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = current_schema() AND t.typname = 'card_status')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(!table_exists);
    assert!(!type_exists);
    app.cleanup().await.expect("test resources are removed");
}

#[tokio::test]
async fn enforces_consumable_open_only_and_inventory_bucket_invariants() {
    let app = common::spawn_test_app().await;
    let category_id = app.seed_category("Batteries").await;
    let locked_consumable = sqlx::query(
        "INSERT INTO components (id, category_id, name, description, location, unit, tracking_mode, storage_type, low_stock_threshold, consumption_threshold) \
         VALUES ($1, $2, 'LiPo', '', 'Cab A', 'pieces', 'CONSUMABLE', 'LOCKED', 2, 1)",
    )
    .bind(Uuid::new_v4()).bind(category_id).execute(&app.pool).await;
    assert!(locked_consumable.is_err());

    let component_id = app.seed_component_with_stock(category_id, "IMU", 5).await;
    let bad_balance = sqlx::query(
        "UPDATE inventory_balances SET available = 2, borrowed = 1, owned = 5 WHERE component_id = $1",
    )
    .bind(component_id).execute(&app.pool).await;
    assert!(bad_balance.is_err());
    app.cleanup().await.expect("test resources are removed");
}

#[tokio::test]
async fn rejects_checkout_lines_with_zero_quantity() {
    let app = common::spawn_test_app().await;
    let member_id = app.seed_member("Ada", "NB-03", None).await;
    let category_id = app.seed_category("Sensors").await;
    let component_id = app
        .seed_component(category_id, "IMU", "RETURNABLE", "OPEN", 0, None)
        .await;
    let checkout_id = app.seed_checkout(member_id).await;
    let bad_line = sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 0)",
    )
    .bind(Uuid::new_v4()).bind(checkout_id).bind(component_id).execute(&app.pool).await;
    assert!(bad_line.is_err());
    app.cleanup().await.expect("test resources are removed");
}

#[tokio::test]
async fn seeds_loan_default_and_drops_kiosk_devices() {
    let app = common::spawn_test_app().await;
    let loan_days: String =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = 'default_loan_days'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    let timeout_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM app_settings WHERE key = 'kiosk_timeout_seconds')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let table_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM information_schema.tables WHERE table_schema = current_schema() AND table_name = 'kiosk_devices')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(loan_days, "14");
    assert!(!timeout_exists);
    assert!(!table_exists);
    app.cleanup().await.expect("test resources are removed");
}
