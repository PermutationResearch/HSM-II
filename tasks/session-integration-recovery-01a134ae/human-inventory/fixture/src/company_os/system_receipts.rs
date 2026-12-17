//! Canonical writer for trusted, system-origin governance receipts.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

/// Append a trusted receipt inside the caller's tenant transaction.
pub(crate) async fn insert_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
    severity: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,$3,$4,$5,$6,$7,'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .bind(severity)
    .fetch_one(&mut **tx)
    .await
}
