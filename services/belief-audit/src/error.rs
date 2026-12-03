//! Small, stable refusals shared by the library and its adapters.

use std::fmt;

/// A validation, conflict, storage, or I/O failure.
#[derive(Debug)]
pub struct Error {
    status: u16,
    message: String,
}

impl Error {
    /// Refuse invalid input.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    /// Refuse conflicting or corrupt evidence.
    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            message: message.into(),
        }
    }

    /// HTTP-compatible classification for optional transports.
    pub fn status(&self) -> u16 {
        self.status
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self {
            status: 500,
            message: error.to_string(),
        }
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::invalid(error.to_string())
    }
}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        let status = if matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        ) {
            409
        } else {
            500
        };
        Self {
            status,
            message: error.to_string(),
        }
    }
}

/// Library result without a runtime-specific error dependency.
pub type Result<T> = std::result::Result<T, Error>;
