use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use rand::rngs::OsRng;

use crate::error::AppError;

pub fn hash_password(plain: &str) -> Result<String, AppError> {
    if plain.is_empty() {
        return Err(AppError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "Password cannot be empty",
        ));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(plain.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| AppError::internal("Password could not be hashed"))
}

pub fn verify_password(plain: &str, encoded_hash: &str) -> bool {
    let Ok(hash) = PasswordHash::new(encoded_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(plain.as_bytes(), &hash)
        .is_ok()
}

/// Argon2 is deliberately slow; running it inline would stall the async workers that also
/// serve concurrent logins, so hashing and verification run on the blocking pool.
pub async fn hash_password_async(plain: &str) -> Result<String, AppError> {
    let plain = plain.to_owned();
    tokio::task::spawn_blocking(move || hash_password(&plain))
        .await
        .map_err(|_| AppError::internal("Password could not be hashed"))?
}

/// Verifies `plain` against `encoded_hash`. When there is no hash to check (unknown email,
/// Google-only account) it still spends the same Argon2 work on a throwaway hash, so response
/// time does not reveal which emails have password accounts.
pub async fn verify_password_constant_time(plain: &str, encoded_hash: Option<&str>) -> bool {
    static DUMMY_HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let plain = plain.to_owned();
    let encoded = encoded_hash.map(str::to_owned);
    tokio::task::spawn_blocking(move || match encoded {
        Some(hash) => verify_password(&plain, &hash),
        None => {
            let dummy = DUMMY_HASH
                .get_or_init(|| hash_password("timing-equalisation-only").unwrap_or_default());
            let _ = verify_password(&plain, dummy);
            false
        }
    })
    .await
    .unwrap_or(false)
}
