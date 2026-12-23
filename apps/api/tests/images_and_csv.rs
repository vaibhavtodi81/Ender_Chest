mod common;

use axum::http::StatusCode;

#[tokio::test]
async fn rejects_spoofed_or_oversized_upload_and_serves_then_deletes_valid_png() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let category = app.seed_category("Actuators").await;
    let component = app.seed_component_with_stock(category, "Servo", 0).await;
    let upload_path = format!("/api/admin/components/{component}/image");

    let spoof = app
        .upload_image(&upload_path, &admin, "image/png", b"<svg onload=alert(1)/>")
        .await;
    assert_eq!(spoof.status(), StatusCode::BAD_REQUEST);

    let oversized = vec![0u8; 2 * 1024 * 1024 + 10];
    let over = app
        .upload_image(&upload_path, &admin, "image/png", &oversized)
        .await;
    assert_eq!(over.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let truncated = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00];
    assert_eq!(
        app.upload_image(&upload_path, &admin, "image/png", &truncated)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    let png = include_bytes!("fixtures/one-pixel.png");
    let uploaded = app
        .upload_image(&upload_path, &admin, "image/png", png)
        .await;
    assert_eq!(uploaded.status(), StatusCode::OK);
    let listed = app.get_with_cookie("/api/admin/components", &admin).await;
    assert_eq!(listed.json()["components"][0]["hasImage"], true);

    let fetched = app.get(&format!("/api/components/{component}/image")).await;
    assert_eq!(fetched.status(), StatusCode::OK);
    assert_eq!(fetched.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(fetched.header("content-type"), Some("image/png"));
    assert_eq!(
        fetched.header("cache-control"),
        Some("private, max-age=300")
    );
    assert!(fetched.header("etag").is_some());
    assert_eq!(fetched.bytes(), png);

    for (mime_type, fixture, expected) in [
        (
            "image/jpeg",
            include_bytes!("fixtures/one-pixel.jpg").as_slice(),
            "image/jpeg",
        ),
        (
            "image/webp",
            include_bytes!("fixtures/one-pixel.webp").as_slice(),
            "image/webp",
        ),
    ] {
        let response = app
            .upload_image(&upload_path, &admin, mime_type, fixture)
            .await;
        assert_eq!(response.status(), StatusCode::OK, "{mime_type}");
        let served = app.get(&format!("/api/components/{component}/image")).await;
        assert_eq!(served.header("content-type"), Some(expected));
        assert_eq!(served.bytes(), fixture);
    }

    assert_eq!(
        app.delete_with_cookie(&upload_path, &admin).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.get(&format!("/api/components/{component}/image"))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let listed = app.get_with_cookie("/api/admin/components", &admin).await;
    assert_eq!(listed.json()["components"][0]["hasImage"], false);
    app.cleanup().await.expect("test schema is removed");
}

#[tokio::test]
async fn exports_are_admin_only_and_inventory_csv_neutralizes_formula_cells() {
    let app = common::spawn_test_app().await;
    let admin = app.login_seeded_admin().await;
    let user = app.login_user_with_role("MEMBER").await;
    let category = app.seed_category("+SUM(1,1)").await;
    let component = app
        .seed_component(category, "=CMD|'/C calc'!A0", "RETURNABLE", "OPEN", 1, None)
        .await;
    sqlx::query(
        "INSERT INTO inventory_balances (component_id, available, borrowed, damaged, other_unavailable, owned) VALUES ($1, 4, 0, 0, 0, 4)",
    )
    .bind(component)
    .execute(&app.pool)
    .await
    .expect("inventory fixture balance is inserted");
    let member = app
        .seed_member("@Overdue", "=student", Some("+member@club.edu"))
        .await;
    let checkout = app.seed_checkout(member).await;
    sqlx::query("UPDATE checkouts SET due_at = now() - interval '4 days' WHERE id = $1")
        .bind(checkout)
        .execute(&app.pool)
        .await
        .expect("checkout becomes overdue");
    sqlx::query(
        "INSERT INTO checkout_items (id, checkout_id, component_id, checked_out_quantity) VALUES ($1, $2, $3, 2)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(checkout)
    .bind(component)
    .execute(&app.pool)
    .await
    .expect("outstanding checkout line is inserted");
    sqlx::query(
        "INSERT INTO stock_movements (id, component_id, movement_type, available_delta, owned_delta, actor_type, actor_id, reason) VALUES ($1, $2, 'RECEIVE', 4, 4, 'ADMIN', 'admin', $3)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(component)
    .bind("=unsafe reason")
    .execute(&app.pool)
    .await
    .expect("transaction fixture is inserted");

    let inventory = app
        .get_with_cookie("/api/admin/export/inventory.csv", &admin)
        .await;
    assert_eq!(inventory.status(), StatusCode::OK);
    assert_eq!(
        inventory.header("content-type"),
        Some("text/csv; charset=utf-8")
    );
    assert!(inventory.header("content-disposition").is_some());
    let csv = inventory.text();
    assert!(csv.contains("'=CMD|'/C calc'!A0"));
    assert!(csv.contains("'+SUM(1,1)"));
    assert!(csv.contains(",4,0,0,0,4"));

    let transactions = app
        .get_with_cookie("/api/admin/export/transactions.csv", &admin)
        .await;
    assert_eq!(transactions.status(), StatusCode::OK);
    assert!(transactions.text().contains("'=unsafe reason"));
    let overdue = app
        .get_with_cookie("/api/admin/export/overdue.csv", &admin)
        .await;
    assert_eq!(overdue.status(), StatusCode::OK);
    assert!(overdue.text().contains("'@Overdue"));
    assert!(overdue.text().contains("'=student"));
    assert!(overdue.text().contains("'+member@club.edu"));

    assert_eq!(
        app.get_with_cookie("/api/admin/export/inventory.csv", &user)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    app.cleanup().await.expect("test schema is removed");
}
