mod common;

use newtonbotics_api::db::upsert_admin_account;
use sqlx::Row;

#[tokio::test]
async fn upsert_admin_account_creates_and_promotes_campus_admin() {
    let app = common::spawn_test_app().await;

    let (id, email) = upsert_admin_account(
        &app.pool,
        "  Vaibhav.T25491@nst.rishihood.edu.in ",
        "Vaibhav Todi",
    )
    .await
    .expect("campus email should be bootstrapped as admin");
    assert_eq!(email, "vaibhav.t25491@nst.rishihood.edu.in");

    let row = sqlx::query(
        "SELECT role::text AS role, account_status::text AS status, email_verified \
         FROM user_accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&app.pool)
    .await
    .expect("bootstrapped admin row exists");
    assert_eq!(row.try_get::<String, _>("role").unwrap(), "ADMIN");
    assert_eq!(row.try_get::<String, _>("status").unwrap(), "ACTIVE");
    assert!(row.try_get::<bool, _>("email_verified").unwrap());

    // Rejects non-institution email.
    let err = upsert_admin_account(&app.pool, "outsider@gmail.com", "Outsider").await;
    assert!(err.is_err());

    app.cleanup().await.expect("test resources are removed");
}
