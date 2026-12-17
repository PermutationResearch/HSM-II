//! Durable approval, connector delivery, synchronization, and explicit task promotion.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    company_os::{
        http_api::{
            lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
        },
        review_artifacts::ReviewArtifact,
        review_delivery::{
            build_delivery_preview, ConnectorDeliveryReceipt, ConnectorIdentity,
            ConnectorResolution, DeliveryDestination, OutboundFinding, ReviewDeliveryConnector,
            ReviewDeliveryPreview,
        },
        review_intelligence::authorize_artifact_read,
        tool_catalog::record_governed_receipt_tx,
        work_package_governance::{PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS},
    },
    console::ConsoleState,
};

mod connector;
use connector::{configured_connector, current_identity_tx};
mod validation;
#[cfg(test)]
use validation::promotable_outcome;
use validation::{validate_persisted_findings, validate_stored_map};

#[derive(sqlx::FromRow)]
struct BatchRow {
    task_id: Uuid,
    run_id: Uuid,
    review_artifact_id: Uuid,
    review_map_id: Uuid,
    patch_digest: String,
    map_digest: String,
    payload_digest: String,
    summary: String,
    findings: SqlxJson<Vec<OutboundFinding>>,
    destination: SqlxJson<DeliveryDestination>,
    connector: SqlxJson<ConnectorIdentity>,
}

impl BatchRow {
    fn preview(&self) -> ReviewDeliveryPreview {
        ReviewDeliveryPreview {
            schema: "company-os.review-delivery-preview/v1",
            review_artifact_id: self.review_artifact_id,
            review_map_id: self.review_map_id,
            patch_digest: self.patch_digest.clone(),
            map_digest: self.map_digest.clone(),
            summary: self.summary.clone(),
            findings: self.findings.0.clone(),
            destination: self.destination.0.clone(),
            connector: self.connector.0.clone(),
            payload_digest: self.payload_digest.clone(),
            external_effect_requires_approval: true,
            task_mutation_authority: false,
        }
    }
}

const BATCH_COLUMNS: &str = "task_id,run_id,review_artifact_id,review_map_id,patch_digest,map_digest,payload_digest,summary,findings,destination,connector";

async fn batch_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    batch_id: Uuid,
) -> Result<BatchRow, String> {
    let query = format!(
        "SELECT {BATCH_COLUMNS} FROM company_review_delivery_batches WHERE company_id=$1 AND id=$2 FOR SHARE"
    );
    sqlx::query_as(&query)
        .bind(company_id)
        .bind(batch_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "review delivery batch was not found in company scope".into())
}

pub(crate) async fn require_human_owner_admin(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal_token_id: Uuid,
    actor: &str,
    action: &str,
) -> Result<(), String> {
    // company_review_live_human_owner_admin is SECURITY DEFINER as
    // hsm_review_ledger_owner, which is subject to the company_isolation RLS
    // policy on company_principal_tokens (20260810177000). The signed tenant
    // context is bound to the current transaction id, so it must be set here.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    let allowed: bool =
        sqlx::query_scalar("SELECT company_review_live_human_owner_admin($1,$2,$3)")
            .bind(company_id)
            .bind(principal_token_id)
            .bind(actor)
            .fetch_one(&mut **tx)
            .await
            .map_err(|error| error.to_string())?;
    if !allowed {
        return Err(format!(
            "{action} requires an authenticated human owner/admin"
        ));
    }
    Ok(())
}

pub async fn persist_delivery_preview(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    preview: &ReviewDeliveryPreview,
    actor: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let id = persist_delivery_preview_tx(&mut tx, artifact, preview, actor).await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(id)
}

async fn persist_delivery_preview_tx(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    preview: &ReviewDeliveryPreview,
    actor: &str,
) -> Result<Uuid, String> {
    if actor.trim().is_empty()
        || actor.len() > 256
        || preview.review_artifact_id != artifact.id
        || preview.patch_digest != artifact.patch_digest
        || !preview.external_effect_requires_approval
        || preview.task_mutation_authority
    {
        return Err("review delivery preview has invalid authority or artifact binding".into());
    }
    let map: Option<(Uuid, String, String, String, String, SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT projection_id,patch_digest,manifest_digest,map_digest,
                  company_review_jsonb_digest(review_map),manifest,review_map FROM company_review_maps
           WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 AND id=$5"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(preview.review_map_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    let (
        projection,
        patch,
        manifest_digest,
        map_digest,
        recomputed_map_digest,
        manifest,
        review_map,
    ) = map.ok_or_else(|| {
        "review delivery preview is not bound to the exact persisted map".to_string()
    })?;
    let (manifest, review_map) = validate_stored_map(
        artifact,
        preview.review_map_id,
        projection,
        &patch,
        &manifest_digest,
        &map_digest,
        &recomputed_map_digest,
        manifest.0,
        review_map.0,
    )?;
    let current_connector =
        current_identity_tx(tx, artifact.company_id, &preview.destination).await?;
    if current_connector != preview.connector {
        return Err("review delivery connector configuration changed before persistence".into());
    }
    let rebuilt = build_delivery_preview(
        artifact.id,
        preview.review_map_id,
        &patch,
        &map_digest,
        &manifest,
        &review_map,
        &preview.summary,
        preview.findings.clone(),
        preview.destination.clone(),
        preview.connector.clone(),
    )?;
    if rebuilt != *preview {
        return Err("review delivery preview does not match its recomputed immutable proof".into());
    }
    validate_persisted_findings(tx, artifact, preview).await?;
    sqlx::query_scalar(
        r#"SELECT company_review_create_delivery_batch(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(preview.review_map_id)
    .bind(&preview.patch_digest)
    .bind(&preview.map_digest)
    .bind(&preview.payload_digest)
    .bind(&preview.summary)
    .bind(SqlxJson(&preview.findings))
    .bind(SqlxJson(&preview.destination))
    .bind(SqlxJson(&preview.connector))
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())
}

pub async fn approve_delivery(
    pool: &PgPool,
    company_id: Uuid,
    batch_id: Uuid,
    approval_key: Uuid,
    expected_payload_digest: &str,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let id = approve_delivery_tx(
        &mut tx,
        company_id,
        batch_id,
        approval_key,
        expected_payload_digest,
        principal_token_id,
        principal_token,
        actor,
        reason,
    )
    .await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(id)
}

async fn approve_delivery_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    batch_id: Uuid,
    approval_key: Uuid,
    expected_payload_digest: &str,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    require_human_owner_admin(
        tx,
        company_id,
        principal_token_id,
        actor,
        "review delivery approval",
    )
    .await?;
    sqlx::query_scalar(r#"SELECT company_review_approve_delivery($1,$2,$3,$4,$5,$6,$7,$8)"#)
        .bind(company_id)
        .bind(batch_id)
        .bind(approval_key)
        .bind(expected_payload_digest)
        .bind(principal_token_id)
        .bind(principal_token)
        .bind(actor)
        .bind(reason)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| error.to_string())
}

pub async fn deliver_approved_batch<C: ReviewDeliveryConnector>(
    pool: &PgPool,
    company_id: Uuid,
    batch_id: Uuid,
    attempt_key: Uuid,
    connector: &mut C,
) -> Result<ConnectorDeliveryReceipt, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let (batch, attempt, durable) =
        claim_delivery_tx(&mut tx, company_id, batch_id, attempt_key).await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    if let Some(receipt) = durable {
        return Ok(receipt);
    }
    deliver_claimed_batch(
        pool,
        company_id,
        batch_id,
        batch,
        attempt.ok_or_else(|| "delivery claim did not become durable".to_string())?,
        connector,
    )
    .await
}

async fn claim_delivery_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    batch_id: Uuid,
    attempt_key: Uuid,
) -> Result<
    (
        BatchRow,
        Option<(Uuid, i64)>,
        Option<ConnectorDeliveryReceipt>,
    ),
    String,
> {
    let batch = batch_tx(tx, company_id, batch_id).await?;
    if current_identity_tx(tx, company_id, &batch.destination.0).await? != batch.connector.0 {
        return Err("review delivery connector configuration changed after approval".into());
    }
    let approved: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM company_review_delivery_approvals
           WHERE company_id=$1 AND delivery_batch_id=$2 AND payload_digest=$3)"#,
    )
    .bind(company_id)
    .bind(batch_id)
    .bind(&batch.payload_digest)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    if !approved {
        return Err("review delivery requires explicit approval of the exact payload".into());
    }
    if let Some(stored) = receipt_tx(tx, company_id, batch_id).await? {
        return Ok((batch, None, Some(stored)));
    }
    let idempotency_key = format!("review-delivery:{company_id}:{batch_id}");
    let attempt: (Uuid, i64) = sqlx::query_as(
        r#"INSERT INTO company_review_delivery_attempts
           (company_id,delivery_batch_id,attempt_key,connector_idempotency_key,status,lease_expires_at,
            connector_id,account_id,provider,connector_config_digest)
           VALUES($1,$2,$3,$4,'started',now()+interval '5 minutes',$5,$6,$7,$8)
           ON CONFLICT(company_id,delivery_batch_id,connector_idempotency_key)
           DO UPDATE SET status='started',error=NULL,completed_at=NULL,
                         lease_expires_at=now()+interval '5 minutes',
                         started_at=now(),
                         lease_generation=company_review_delivery_attempts.lease_generation+1
           WHERE (company_review_delivery_attempts.status IN ('failed','unknown')
                  OR (company_review_delivery_attempts.status='started'
                      AND company_review_delivery_attempts.lease_expires_at<clock_timestamp()))
             AND company_review_delivery_attempts.connector_id=EXCLUDED.connector_id
             AND company_review_delivery_attempts.account_id=EXCLUDED.account_id
             AND company_review_delivery_attempts.provider=EXCLUDED.provider
             AND company_review_delivery_attempts.connector_config_digest=EXCLUDED.connector_config_digest
           RETURNING id,lease_generation"#,
    )
    .bind(company_id)
    .bind(batch_id)
    .bind(attempt_key)
    .bind(&idempotency_key)
    .bind(batch.connector.0.connector_id)
    .bind(batch.connector.0.account_id)
    .bind(&batch.connector.0.provider)
    .bind(&batch.connector.0.config_digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?
    .ok_or_else(|| "delivery claim is already terminal or has a different connector identity".to_string())?;
    Ok((batch, Some(attempt), None))
}

async fn deliver_claimed_batch<C: ReviewDeliveryConnector>(
    pool: &PgPool,
    company_id: Uuid,
    batch_id: Uuid,
    batch: BatchRow,
    attempt: (Uuid, i64),
    connector: &mut C,
) -> Result<ConnectorDeliveryReceipt, String> {
    let idempotency_key = format!("review-delivery:{company_id}:{batch_id}");
    let preview = batch.preview();
    let delivered = connector.deliver(&idempotency_key, &preview).await;
    let mut settle = pool.begin().await.map_err(|error| error.to_string())?;
    match delivered {
        Ok(receipt) => {
            if let Err(error) = validate_receipt(&receipt, &batch.connector.0) {
                settle_unknown(&mut settle, company_id, attempt, &error).await?;
                settle
                    .commit()
                    .await
                    .map_err(|db_error| db_error.to_string())?;
                return Err(format!("connector delivery outcome is unknown: {error}"));
            }
            // A competing settlement for the same batch may already have
            // recorded its receipt (a lease reclaimed at the boundary). Keep
            // the first durable receipt, as the pre-ledger table did, and
            // judge this one against it below instead of failing on
            // uq_review_delivery_governance_batch.
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,origin,family)
                   VALUES($1,'review_delivery_connector','review_delivery_connector_receipt',
                          'review_delivery_batch',$2,$3,'system','review_delivery')
                   ON CONFLICT (company_id,subject_id)
                      WHERE action='review_delivery_connector_receipt' AND origin='system'
                   DO NOTHING"#,
            )
            .bind(company_id)
            .bind(batch_id.to_string())
            .bind(SqlxJson(json!({
                "schema": "company-os.review-delivery-receipt/v1",
                "delivery_batch_id": batch_id,
                "delivery_attempt_id": attempt.0,
                "delivery_attempt_generation": attempt.1,
                "connector_idempotency_key": idempotency_key,
                "connector_id": batch.connector.0.connector_id,
                "account_id": batch.connector.0.account_id,
                "connector_config_digest": batch.connector.0.config_digest,
                "provider": receipt.provider,
                "remote_id": receipt.remote_id,
                "acknowledged": receipt.acknowledged,
                "resolved": receipt.resolved,
                "receipt": receipt,
            })))
            .execute(&mut *settle)
            .await
            .map_err(|error| error.to_string())?;
            let durable = receipt_tx(&mut settle, company_id, batch_id)
                .await?
                .ok_or_else(|| "connector receipt did not become durable".to_string())?;
            if durable != receipt {
                return Err(
                    "connector retry returned a receipt inconsistent with durable identity".into(),
                );
            }
            sqlx::query(
                "UPDATE company_review_delivery_attempts SET status='delivered',error=NULL,completed_at=now() WHERE company_id=$1 AND id=$2 AND lease_generation=$3 AND status<>'delivered'",
            )
            .bind(company_id)
            .bind(attempt.0)
            .bind(attempt.1)
            .execute(&mut *settle)
            .await
            .map_err(|error| error.to_string())?;
            settle.commit().await.map_err(|error| error.to_string())?;
            Ok(durable)
        }
        Err(error) => {
            settle_unknown(&mut settle, company_id, attempt, &error).await?;
            settle
                .commit()
                .await
                .map_err(|db_error| db_error.to_string())?;
            Err(format!(
                "connector delivery outcome is unknown; retry only with durable idempotency: {error}"
            ))
        }
    }
}

async fn settle_unknown(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    attempt: (Uuid, i64),
    error: &str,
) -> Result<(), String> {
    sqlx::query(
        r#"UPDATE company_review_delivery_attempts a
           SET status='unknown',error=$3,completed_at=now()
           WHERE a.company_id=$1 AND a.id=$2 AND a.lease_generation=$4
             AND a.status<>'delivered'
             AND NOT EXISTS(SELECT 1 FROM company_review_delivery_receipts r
               WHERE r.company_id=a.company_id AND r.delivery_attempt_id=a.id)"#,
    )
    .bind(company_id)
    .bind(attempt.0)
    .bind(error.chars().take(4096).collect::<String>())
    .bind(attempt.1)
    .execute(&mut **tx)
    .await
    .map_err(|db_error| db_error.to_string())?;
    Ok(())
}

async fn receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    batch_id: Uuid,
) -> Result<Option<ConnectorDeliveryReceipt>, String> {
    let stored: Option<SqlxJson<ConnectorDeliveryReceipt>> = sqlx::query_scalar(
        "SELECT receipt FROM company_review_delivery_receipts WHERE company_id=$1 AND delivery_batch_id=$2",
    )
    .bind(company_id)
    .bind(batch_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    Ok(stored.map(|value| value.0))
}

fn validate_receipt(
    receipt: &ConnectorDeliveryReceipt,
    expected: &ConnectorIdentity,
) -> Result<(), String> {
    for (label, value, max) in [
        ("connector provider", receipt.provider.as_str(), 128),
        ("connector remote id", receipt.remote_id.as_str(), 512),
    ] {
        if value.trim().is_empty() || value.len() > max || value.chars().any(char::is_control) {
            return Err(format!("{label} is invalid"));
        }
    }
    if receipt.provider != expected.provider {
        return Err("connector receipt provider does not match configured provider".into());
    }
    Ok(())
}

pub async fn synchronize_delivery<C: ReviewDeliveryConnector>(
    pool: &PgPool,
    company_id: Uuid,
    batch_id: Uuid,
    actor: &str,
    connector: &mut C,
) -> Result<ConnectorResolution, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let (claim, batch, receipt) = claim_sync_tx(&mut tx, company_id, batch_id, actor).await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    synchronize_claimed_delivery(
        pool, company_id, batch_id, claim, batch, receipt, actor, connector,
    )
    .await
}

async fn claim_sync_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    batch_id: Uuid,
    actor: &str,
) -> Result<((Uuid, i64), BatchRow, ConnectorDeliveryReceipt), String> {
    if actor.trim().is_empty() || actor.len() > 256 {
        return Err("review synchronization actor is invalid".into());
    }
    let batch = batch_tx(tx, company_id, batch_id).await?;
    if current_identity_tx(tx, company_id, &batch.destination.0).await? != batch.connector.0 {
        return Err(
            "review delivery connector configuration changed before synchronization".into(),
        );
    }
    let receipt = receipt_tx(tx, company_id, batch_id)
        .await?
        .ok_or_else(|| "review delivery has no durable provider receipt".to_string())?;
    if receipt.provider != batch.connector.0.provider {
        return Err("durable receipt provider does not match pinned connector".into());
    }
    let claim: (Uuid, i64) = sqlx::query_as(
        r#"INSERT INTO company_review_delivery_sync_claims
           (company_id,delivery_batch_id,connector_id,account_id,provider,
            connector_config_digest,remote_id,claimed_by,status,lease_expires_at)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,'claimed',now()+interval '5 minutes')
           ON CONFLICT(company_id,delivery_batch_id,connector_config_digest) WHERE status='claimed'
           DO UPDATE SET claimed_by=EXCLUDED.claimed_by,claimed_at=now(),
                         lease_expires_at=now()+interval '5 minutes',error=NULL,completed_at=NULL,
                         fence_generation=company_review_delivery_sync_claims.fence_generation+1
           WHERE company_review_delivery_sync_claims.lease_expires_at<clock_timestamp()
             AND company_review_delivery_sync_claims.connector_id=EXCLUDED.connector_id
             AND company_review_delivery_sync_claims.account_id=EXCLUDED.account_id
             AND company_review_delivery_sync_claims.provider=EXCLUDED.provider
             AND company_review_delivery_sync_claims.remote_id=EXCLUDED.remote_id
           RETURNING id,fence_generation"#,
    )
    .bind(company_id)
    .bind(batch_id)
    .bind(batch.connector.0.connector_id)
    .bind(batch.connector.0.account_id)
    .bind(&batch.connector.0.provider)
    .bind(&batch.connector.0.config_digest)
    .bind(&receipt.remote_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?
    .ok_or_else(|| "review synchronization already has a live claim".to_string())?;
    Ok((claim, batch, receipt))
}

async fn synchronize_claimed_delivery<C: ReviewDeliveryConnector>(
    pool: &PgPool,
    company_id: Uuid,
    batch_id: Uuid,
    claim: (Uuid, i64),
    batch: BatchRow,
    receipt: ConnectorDeliveryReceipt,
    actor: &str,
    connector: &mut C,
) -> Result<ConnectorResolution, String> {
    let resolution = match connector.synchronize(&receipt.remote_id).await {
        Ok(resolution) => resolution,
        Err(error) => {
            sqlx::query(
                "UPDATE company_review_delivery_sync_claims SET status='unknown',error=$4,completed_at=now() WHERE company_id=$1 AND id=$2 AND fence_generation=$3 AND claimed_by=$5 AND status='claimed'",
            )
            .bind(company_id)
            .bind(claim.0)
            .bind(claim.1)
            .bind(error.chars().take(4096).collect::<String>())
            .bind(actor)
            .execute(pool)
            .await
            .map_err(|db_error| db_error.to_string())?;
            return Err(format!(
                "connector synchronization outcome is unknown: {error}"
            ));
        }
    };
    if let Err(error) = validate_resolution(&resolution, &receipt, &batch, actor) {
        sqlx::query(
            "UPDATE company_review_delivery_sync_claims SET status='unknown',error=$4,completed_at=now() WHERE company_id=$1 AND id=$2 AND fence_generation=$3 AND claimed_by=$5 AND status='claimed'",
        )
        .bind(company_id)
        .bind(claim.0)
        .bind(claim.1)
        .bind(error.chars().take(4096).collect::<String>())
        .bind(actor)
        .execute(pool)
        .await
        .map_err(|db_error| db_error.to_string())?;
        return Err(format!(
            "connector synchronization outcome is unknown: {error}"
        ));
    }
    let mut settle = pool.begin().await.map_err(|error| error.to_string())?;
    for finding in &resolution.findings {
        // The governed ledger is the only sync-event store
        // (20261006041000); company_review_delivery_sync_events projects it.
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,origin,family)
               VALUES($1,$2,'review_delivery_sync_event','review_delivery_batch',$3,$4,
                      'system','review_delivery')"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(batch_id.to_string())
        .bind(SqlxJson(json!({
            "schema": "company-os.review-delivery-sync-event/v1",
            "delivery_batch_id": batch_id,
            "sync_claim_id": claim.0,
            "sync_claim_generation": claim.1,
            "finding_outcome_id": finding.finding_outcome_id,
            "connector_id": batch.connector.0.connector_id,
            "account_id": batch.connector.0.account_id,
            "provider": batch.connector.0.provider,
            "connector_config_digest": batch.connector.0.config_digest,
            "remote_id": resolution.remote_id,
            "acknowledged": finding.acknowledged,
            "resolved": finding.resolved,
            "resolution_ref": finding.resolution_ref,
            "synchronized_by": actor,
        })))
        .execute(&mut *settle)
        .await
        .map_err(|error| error.to_string())?;
    }
    sqlx::query(
        "UPDATE company_review_delivery_sync_claims SET status='completed',completed_at=now() WHERE company_id=$1 AND id=$2 AND fence_generation=$3 AND claimed_by=$4 AND status='claimed'",
    )
    .bind(company_id)
    .bind(claim.0)
    .bind(claim.1)
    .bind(actor)
    .execute(&mut *settle)
    .await
    .map_err(|error| error.to_string())?;
    settle.commit().await.map_err(|error| error.to_string())?;
    Ok(resolution)
}

fn validate_resolution(
    resolution: &ConnectorResolution,
    receipt: &ConnectorDeliveryReceipt,
    batch: &BatchRow,
    actor: &str,
) -> Result<(), String> {
    if resolution.remote_id != receipt.remote_id
        || resolution.provider != receipt.provider
        || resolution.provider != batch.connector.0.provider
        || resolution.config_digest != batch.connector.0.config_digest
        || actor.trim().is_empty()
        || actor.len() > 256
    {
        return Err("connector synchronization does not match the durable remote identity".into());
    }
    validate_resolution_ref(resolution.resolution_ref.as_deref())?;
    let expected = batch
        .findings
        .0
        .iter()
        .map(|finding| finding.finding_outcome_id)
        .collect::<std::collections::BTreeSet<_>>();
    let actual = resolution
        .findings
        .iter()
        .map(|finding| finding.finding_outcome_id)
        .collect::<std::collections::BTreeSet<_>>();
    if actual != expected || actual.len() != resolution.findings.len() {
        return Err("connector synchronization must resolve every exact finding once".into());
    }
    for finding in &resolution.findings {
        validate_resolution_ref(finding.resolution_ref.as_deref())?;
    }
    if resolution.resolved != resolution.findings.iter().all(|finding| finding.resolved)
        || resolution.acknowledged
            != resolution
                .findings
                .iter()
                .all(|finding| finding.acknowledged)
    {
        return Err("connector synchronization aggregate state is inconsistent".into());
    }
    Ok(())
}

fn validate_resolution_ref(value: Option<&str>) -> Result<(), String> {
    if value.is_some_and(|value| {
        value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control)
    }) {
        return Err("connector resolution reference is invalid".into());
    }
    Ok(())
}

pub async fn promote_unresolved_finding(
    pool: &PgPool,
    company_id: Uuid,
    batch_id: Uuid,
    finding_outcome_id: Uuid,
    promotion_key: Uuid,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|error| error.to_string())?;
    let task_id = promote_unresolved_finding_tx(
        &mut tx,
        company_id,
        batch_id,
        finding_outcome_id,
        promotion_key,
        principal_token_id,
        principal_token,
        actor,
        reason,
    )
    .await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(task_id)
}

async fn promote_unresolved_finding_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    batch_id: Uuid,
    finding_outcome_id: Uuid,
    promotion_key: Uuid,
    principal_token_id: Uuid,
    principal_token: &str,
    actor: &str,
    reason: &str,
) -> Result<Uuid, String> {
    require_human_owner_admin(
        tx,
        company_id,
        principal_token_id,
        actor,
        "review finding task promotion",
    )
    .await?;
    sqlx::query_scalar(r#"SELECT company_review_promote_finding_task($1,$2,$3,$4,$5,$6,$7,$8)"#)
        .bind(company_id)
        .bind(batch_id)
        .bind(finding_outcome_id)
        .bind(promotion_key)
        .bind(principal_token_id)
        .bind(principal_token)
        .bind(actor)
        .bind(reason)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| error.to_string())
}

mod http;
pub use http::router;

#[cfg(test)]
#[path = "review_delivery_store/tests.rs"]
mod tests;
