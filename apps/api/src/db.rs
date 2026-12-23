use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use uuid::Uuid;

use crate::auth::email::is_allowed_signup_email;

pub async fn init_pool(database_url: &str) -> Result<PgPool, sqlx::Error> {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(database_url)
        .await?;
    migrate_pool(&pool).await?;
    Ok(pool)
}

pub async fn migrate_pool(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .map_err(|error| sqlx::Error::Migrate(Box::new(error)))
}

#[derive(Debug, thiserror::Error)]
pub enum AdminBootstrapError {
    #[error("Email and name are required")]
    MissingFields,
    #[error("Use an @nst.rishihood.edu.in email or an address on a Rishihood subdomain")]
    DisallowedEmail,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Creates or promotes an active verified ADMIN account for an allowed campus email.
pub async fn upsert_admin_account(
    pool: &PgPool,
    email: &str,
    name: &str,
) -> Result<(Uuid, String), AdminBootstrapError> {
    let email = email.trim().to_lowercase();
    let name = name.trim();
    if email.is_empty() || name.is_empty() {
        return Err(AdminBootstrapError::MissingFields);
    }
    if !is_allowed_signup_email(&email) {
        return Err(AdminBootstrapError::DisallowedEmail);
    }

    let row = sqlx::query(
        "INSERT INTO user_accounts (id, email, email_verified, name, role, account_status) \
         VALUES ($1, $2, true, $3, 'ADMIN', 'ACTIVE') \
         ON CONFLICT (email) DO UPDATE SET \
             email_verified = true, name = EXCLUDED.name, role = 'ADMIN', \
             account_status = 'ACTIVE', rejection_reason = NULL, updated_at = now(), \
             password_hash = CASE WHEN user_accounts.email_verified \
                 THEN user_accounts.password_hash ELSE NULL END \
         RETURNING id, email",
    )
    .bind(Uuid::new_v4())
    .bind(email)
    .bind(name)
    .fetch_one(pool)
    .await?;
    let id: Uuid = row.try_get("id")?;
    // A password set on a never-verified account was chosen by whoever registered that
    // address first, not by the operator, so it is cleared above; any link issued to that
    // account is dropped too so nothing from before the promotion stays redeemable.
    sqlx::query("DELETE FROM auth_tokens WHERE user_id = $1 AND used_at IS NULL")
        .bind(id)
        .execute(pool)
        .await?;
    let email: String = row.try_get("email")?;
    Ok((id, email))
}
