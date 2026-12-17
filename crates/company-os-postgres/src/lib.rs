//! PostgreSQL-only SQLx configuration, imported by consumers as `sqlx`.
pub use sqlx::*;
pub use sqlx_core::{migrate, testing};
// The upstream proc macro takes an explicit migration directory.
pub use ::sqlx_macros::migrate;
pub use sqlx_postgres as postgres;
