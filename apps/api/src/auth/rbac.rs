use axum::http::StatusCode;

use crate::{
    auth::sessions::{AuthActor, require_active_auth},
    error::AppError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Member,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Member => "MEMBER",
            Self::Admin => "ADMIN",
        }
    }
}

pub fn require_role(actor: &AuthActor, role: Role) -> Result<(), AppError> {
    require_active_auth(actor)?;
    if actor.role != role.as_str() {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "This account does not have permission to perform this action",
        ));
    }
    Ok(())
}
