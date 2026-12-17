//! Tenant-bound access to the immutable documentary property evidence snapshot.

use super::policy;
use axum::{http::StatusCode, Json};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use uuid::Uuid;

type HttpError = (StatusCode, Json<Value>);

#[derive(Debug, FromRow)]
struct SnapshotRow {
    source_id: Uuid,
    captured_at: DateTime<Utc>,
    evidence_state: String,
    manifest: SqlxJson<Value>,
}

pub(super) struct PropertySnapshot {
    pub evidence: Value,
    pub captured_at: DateTime<Utc>,
}

pub(super) async fn property_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Uuid,
    snapshot_id: Uuid,
) -> Result<PropertySnapshot, HttpError> {
    let snapshot = property_snapshot_unaged_tx(tx, company_id, source_id, snapshot_id).await?;
    if snapshot.captured_at > Utc::now() {
        return Err(policy::refusal(
            "source_snapshot_stale",
            StatusCode::UNPROCESSABLE_ENTITY,
            "property evidence snapshot capture time is in the future",
        ));
    }
    Ok(snapshot)
}

// The bound compiler checks its own explicit freshness contract, including
// future timestamps. Legacy callers retain their existing future-date refusal.
pub(super) async fn property_snapshot_unaged_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Uuid,
    snapshot_id: Uuid,
) -> Result<PropertySnapshot, HttpError> {
    let snapshot: SnapshotRow = sqlx::query_as(
        "SELECT source_id,captured_at,evidence_state,manifest FROM company_business_source_snapshots WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(snapshot_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("property evidence snapshot", error))?
    .ok_or_else(|| {
        policy::refusal(
            "source_snapshot_mismatch",
            StatusCode::CONFLICT,
            "the exact property evidence snapshot is unavailable in the admitted company",
        )
    })?;
    if snapshot.source_id != source_id {
        return Err(policy::refusal(
            "source_snapshot_mismatch",
            StatusCode::CONFLICT,
            "property evidence snapshot does not belong to the compiled source",
        ));
    }
    if snapshot.evidence_state != "asserted" {
        return Err(policy::refusal(
            "source_snapshot_verification_unavailable",
            StatusCode::CONFLICT,
            "property evidence remains asserted until a retained-byte verifier is available",
        ));
    }
    let evidence = snapshot
        .manifest
        .0
        .get("property_evidence")
        .filter(|evidence| evidence.is_object())
        .cloned()
        .ok_or_else(|| {
            policy::refusal(
                "property_evidence_missing",
                StatusCode::BAD_REQUEST,
                "the pinned source snapshot has no typed property_evidence manifest",
            )
        })?;
    Ok(PropertySnapshot {
        evidence,
        captured_at: snapshot.captured_at,
    })
}
