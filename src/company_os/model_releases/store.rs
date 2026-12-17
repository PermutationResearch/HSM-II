use super::evidence::ReleaseEvidence;
use super::{failure, HttpError};
use crate::company_os::{db_err, not_found};
use axum::http::StatusCode;
use hsm_api_contract::extension::canonical_input_digest;
use serde::Serialize;
use serde_json::json;
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, FromRow)]
pub(super) struct StoredRelease {
    pub id: Uuid,
    pub dataset_id: Uuid,
    pub evidence_digest: String,
    pub checkpoint_digest: String,
    pub evidence: SqlxJson<ReleaseEvidence>,
    pub proposed_by: String,
}

#[derive(Debug, FromRow, Serialize)]
pub(super) struct ReleaseHead {
    pub sequence: i64,
    pub release_id: Uuid,
    pub previous_release_id: Option<Uuid>,
    pub kind: String,
    pub decision_by: String,
}

pub(super) fn next_position(
    head: Option<&ReleaseHead>,
    expected: Option<Uuid>,
    target: Uuid,
) -> Result<(i64, Option<Uuid>), HttpError> {
    let previous = head.map(|head| head.release_id);
    if expected != previous || previous == Some(target) {
        return Err(failure(StatusCode::CONFLICT, "local_release_head_changed"));
    }
    let sequence = head
        .map_or(0, |head| head.sequence)
        .checked_add(1)
        .ok_or_else(|| failure(StatusCode::CONFLICT, "local_release_history_exhausted"))?;
    Ok((sequence, previous))
}

pub(super) async fn load_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    id: Uuid,
) -> Result<StoredRelease, HttpError> {
    let row = sqlx::query_as::<_, StoredRelease>(
        "SELECT id,dataset_id,evidence_digest,checkpoint_digest,evidence,proposed_by FROM company_model_releases WHERE company_id=$1 AND id=$2",
    )
    .bind(company).bind(id).fetch_optional(&mut **tx).await
    .map_err(|error| db_err("load local model release", error))?
    .ok_or_else(|| not_found("model release not found"))?;
    if row.evidence.0.company_id != company
        || row.evidence.0.checkpoint_digest != row.checkpoint_digest
        || canonical_input_digest(&json!(row.evidence.0)) != row.evidence_digest
    {
        return Err(failure(
            StatusCode::CONFLICT,
            "local_release_evidence_digest_mismatch",
        ));
    }
    Ok(row)
}

pub(super) async fn head_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
) -> Result<Option<ReleaseHead>, HttpError> {
    sqlx::query_as::<_, ReleaseHead>(
        r#"SELECT sequence,release_id,previous_release_id,kind,decision_by
             FROM company_model_release_events WHERE company_id=$1 ORDER BY sequence DESC LIMIT 1"#,
    )
    .bind(company)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load active local model release", error))
}

pub(super) async fn has_served_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    id: Uuid,
) -> Result<bool, HttpError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_model_release_events WHERE company_id=$1 AND release_id=$2)")
        .bind(company).bind(id).fetch_one(&mut **tx).await
        .map_err(|error| db_err("check previously activated local release", error))
}
