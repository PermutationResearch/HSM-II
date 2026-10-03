//! Shared HTTP response helpers for Company OS route modules.

use axum::Json;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

pub fn no_db() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "Company OS database not configured",
            "hint": "Set HSM_COMPANY_OS_DATABASE_URL to a PostgreSQL URL and restart hsm_console."
        })),
    )
}

pub fn bad_request(msg: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg })))
}

pub fn not_found(msg: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg })))
}

/// The message every decision table raises when a model-driven principal tries
/// to record a decision (migration 20261001100000).
const MODEL_DRIVEN_DECIDER_REFUSAL: &str = "approvals are decided by people";

pub fn db_err(context: &str, e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    let rendered = e.to_string();
    if rendered.contains(MODEL_DRIVEN_DECIDER_REFUSAL) {
        tracing::warn!(target: "hsm.company_os", context, error = %rendered, "model-driven decider refused");
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "approvals are decided by people; an agent cannot approve or reject them",
                "code": "approval_decider_not_human",
                "reason_code": "approval_decider_not_human",
            })),
        );
    }
    tracing::error!(target: "hsm.company_os", context, error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}

fn tenant_context_error_status(code: Option<&str>) -> Option<StatusCode> {
    (code == Some("22023")).then_some(StatusCode::NOT_FOUND)
}

/// Map the database-owned tenant-context rejection without hiding unrelated
/// transaction failures. `company_set_tenant_context` raises SQLSTATE 22023
/// for an unknown company, before a tenant-bound transaction can be used.
pub fn tenant_context_db_err(context: &str, e: sqlx::Error) -> (StatusCode, Json<Value>) {
    let unknown_tenant = e
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| tenant_context_error_status(Some(code.as_ref())).is_some());
    if unknown_tenant {
        tracing::debug!(target: "hsm.company_os", context, error = %e, "unknown Company OS tenant");
        return not_found("company not found");
    }
    db_err(context, e)
}

pub async fn verify_company(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| db_err("verify_company", e))?;
    if exists {
        Ok(())
    } else {
        Err(not_found("company not found"))
    }
}

#[cfg(test)]
mod tests {
    use super::{tenant_context_db_err, tenant_context_error_status};
    use axum::http::StatusCode;
    use std::borrow::Cow;
    use std::error::Error as StdError;
    use std::fmt::{self, Display, Formatter};

    #[derive(Debug)]
    struct StubDatabaseError {
        code: &'static str,
    }

    impl Display for StubDatabaseError {
        fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
            write!(formatter, "stub database error ({})", self.code)
        }
    }

    impl StdError for StubDatabaseError {}

    impl sqlx::error::DatabaseError for StubDatabaseError {
        fn message(&self) -> &str {
            "stub database error"
        }

        fn code(&self) -> Option<Cow<'_, str>> {
            Some(Cow::Borrowed(self.code))
        }

        fn as_error(&self) -> &(dyn StdError + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn StdError + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn StdError + Send + Sync + 'static> {
            self
        }

        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::Other
        }
    }

    #[test]
    fn unknown_tenant_context_is_not_internal_server_error() {
        assert_eq!(
            tenant_context_error_status(Some("22023")),
            Some(StatusCode::NOT_FOUND)
        );
        assert_eq!(tenant_context_error_status(Some("08006")), None);
    }

    #[test]
    fn tenant_context_db_error_preserves_unrelated_database_failures() {
        let unknown = sqlx::Error::Database(Box::new(StubDatabaseError { code: "22023" }));
        let (status, axum::Json(body)) = tenant_context_db_err("test tenant", unknown);
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "company not found");

        let unavailable = sqlx::Error::Database(Box::new(StubDatabaseError { code: "08006" }));
        let (status, axum::Json(body)) = tenant_context_db_err("test tenant", unavailable);
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"], "Internal database error");
    }
}
