//! The approved-email outbox, drained by the external mail worker.
//!
//! Company OS never transmits. A worker claims a queued row under a lease,
//! sends it through its own mail connector, and reports `sent` (with the
//! provider's message id) or `failed`. Only the claimant can settle a claim;
//! an expired claim returns to the queue. A row with no worker stays `queued`
//! and visible.

use serde::Serialize;
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::wakes::receipt_tx;

pub(crate) const DEFAULT_LEASE_SECS: i64 = 300;
pub(crate) const MAX_LEASE_SECS: i64 = 3600;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub(crate) struct OutboxRow {
    pub(crate) id: Uuid,
    pub(crate) requested_by: String,
    pub(crate) customer_id: Option<Uuid>,
    pub(crate) to_address: String,
    pub(crate) subject: String,
    pub(crate) body: String,
    pub(crate) approval_request_id: Uuid,
    pub(crate) approved_by: String,
    pub(crate) status: String,
    pub(crate) claimed_by: Option<String>,
    pub(crate) claim_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) provider_message_id: Option<String>,
    pub(crate) failure: Option<String>,
    pub(crate) sent_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) created_at: chrono::DateTime<chrono::Utc>,
}

const COLUMNS: &str = "id, requested_by, customer_id, to_address, subject, body, \
    approval_request_id, approved_by, status, claimed_by, claim_expires_at, \
    provider_message_id, failure, sent_at, created_at";

pub(crate) async fn list_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    status: &str,
    limit: i64,
) -> Result<Vec<OutboxRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM company_outbound_email
         WHERE company_id=$1 AND status=$2 ORDER BY created_at ASC LIMIT $3"
    ))
    .bind(company_id)
    .bind(status)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

/// Claim a queued row (or one whose claim lapsed). `None` when it is not
/// claimable.
pub(crate) async fn claim_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    id: Uuid,
    worker: &str,
    lease_secs: i64,
) -> Result<Option<OutboxRow>, sqlx::Error> {
    let lease_secs = lease_secs.clamp(30, MAX_LEASE_SECS);
    let row: Option<OutboxRow> = sqlx::query_as(&format!(
        "UPDATE company_outbound_email
         SET status='claimed', claimed_by=$3,
             claim_expires_at=clock_timestamp() + make_interval(secs => $4),
             updated_at=clock_timestamp()
         WHERE company_id=$1 AND id=$2
           AND (status='queued' OR (status='claimed' AND claim_expires_at<=clock_timestamp()))
         RETURNING {COLUMNS}"
    ))
    .bind(company_id)
    .bind(id)
    .bind(worker)
    .bind(lease_secs as f64)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(row) = &row {
        receipt_tx(
            tx,
            company_id,
            worker,
            "agent_instance.email_claimed",
            &id.to_string(),
            json!({
                "schema": "company_os.agent_instance.outbox.v1",
                "outbox_id": id,
                "claim_expires_at": row.claim_expires_at,
            }),
        )
        .await?;
    }
    Ok(row)
}

pub(crate) async fn mark_sent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    id: Uuid,
    worker: &str,
    provider_message_id: &str,
) -> Result<Option<OutboxRow>, sqlx::Error> {
    let row: Option<OutboxRow> = sqlx::query_as(&format!(
        "UPDATE company_outbound_email
         SET status='sent', sent_at=clock_timestamp(), provider_message_id=$4,
             claimed_by=NULL, claim_expires_at=NULL, failure=NULL,
             updated_at=clock_timestamp()
         WHERE company_id=$1 AND id=$2 AND status='claimed' AND claimed_by=$3
         RETURNING {COLUMNS}"
    ))
    .bind(company_id)
    .bind(id)
    .bind(worker)
    .bind(provider_message_id)
    .fetch_optional(&mut **tx)
    .await?;
    if row.is_some() {
        receipt_tx(
            tx,
            company_id,
            worker,
            "agent_instance.email_sent",
            &id.to_string(),
            json!({
                "schema": "company_os.agent_instance.outbox.v1",
                "outbox_id": id,
                "provider_message_id": provider_message_id,
                "reported_by": worker,
            }),
        )
        .await?;
    }
    Ok(row)
}

pub(crate) async fn mark_failed_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    id: Uuid,
    worker: &str,
    failure: &str,
    retry: bool,
) -> Result<Option<OutboxRow>, sqlx::Error> {
    let failure: String = failure.trim().chars().take(2000).collect();
    let failure = if failure.is_empty() {
        "unspecified".to_string()
    } else {
        failure
    };
    let next = if retry { "queued" } else { "failed" };
    let row: Option<OutboxRow> = sqlx::query_as(&format!(
        "UPDATE company_outbound_email
         SET status=$5, failure=$4, claimed_by=NULL, claim_expires_at=NULL,
             updated_at=clock_timestamp()
         WHERE company_id=$1 AND id=$2 AND status='claimed' AND claimed_by=$3
         RETURNING {COLUMNS}"
    ))
    .bind(company_id)
    .bind(id)
    .bind(worker)
    .bind(&failure)
    .bind(next)
    .fetch_optional(&mut **tx)
    .await?;
    if row.is_some() {
        receipt_tx(
            tx,
            company_id,
            worker,
            "agent_instance.email_failed",
            &id.to_string(),
            json!({
                "schema": "company_os.agent_instance.outbox.v1",
                "outbox_id": id,
                "failure": failure,
                "requeued": retry,
            }),
        )
        .await?;
    }
    Ok(row)
}
