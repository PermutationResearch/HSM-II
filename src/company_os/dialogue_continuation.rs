//! Durable Compact & Continue orchestration for canonical dialogue sidecars.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    extract::{Extension, Path as AxumPath, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use hsm_core::dialogue_event::{DialogueEvent, DialogueEventId, DialogueEventPayload};
use hsm_core::CompanyId;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::dialogue_api::{
    company_sessions_root, lock_dialogue_sessions, open_scoped_store, safe_session_id, store_dir,
    ApiError,
};
use super::dialogue_store::DialogueStore;
use super::http_api::VerifiedMutationAdmission;
use super::work_package_governance::{redact_text, redact_value, resolve_principal_tx};

const MAX_SUMMARY_BYTES: usize = 64 * 1024;
const MAX_LOSS_REPORT_BYTES: usize = 16 * 1024;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;
const CLAIM_LEASE_SECONDS: i64 = 300;
const COMPACTION_EVENT_DOMAIN: &[u8] = b"company-os.dialogue-compact-continue-event.v1\0";
const CLAIM_TOKEN_DOMAIN: &[u8] = b"company-os.dialogue-compact-continue-claim.v1\0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ContinuationState {
    Prepared,
    Claimed,
    Committing,
    Committed,
    ReconciliationRequired,
    Aborted,
}

impl ContinuationState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Claimed => "claimed",
            Self::Committing => "committing",
            Self::Committed => "committed",
            Self::ReconciliationRequired => "reconciliation_required",
            Self::Aborted => "aborted",
        }
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        match raw {
            "prepared" => Ok(Self::Prepared),
            "claimed" => Ok(Self::Claimed),
            "committing" => Ok(Self::Committing),
            "committed" => Ok(Self::Committed),
            "reconciliation_required" => Ok(Self::ReconciliationRequired),
            "aborted" => Ok(Self::Aborted),
            _ => Err(internal("stored dialogue continuation state is invalid")),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EventMatch {
    Missing,
    Exact,
    Conflicting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TargetMatch {
    Missing,
    Exact,
    Conflicting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecoveryAction {
    AppendAndFork,
    Fork,
    Finalize,
    Reconcile,
}

fn deterministic_compaction_event_id(operation_id: Uuid) -> Uuid {
    let mut digest = Sha256::new();
    digest.update(COMPACTION_EVENT_DOMAIN);
    digest.update(operation_id.as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest.finalize()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn validate_compact_text(summary: &str, loss_report: &str) -> Result<(), &'static str> {
    if summary.trim().is_empty() {
        return Err("summary is required");
    }
    if summary.len() > MAX_SUMMARY_BYTES {
        return Err("summary exceeds byte limit");
    }
    if loss_report.len() > MAX_LOSS_REPORT_BYTES {
        return Err("loss_report exceeds byte limit");
    }
    Ok(())
}

fn digest_hex(domain: &[u8], fields: &[&[u8]]) -> String {
    let mut digest = Sha256::new();
    digest.update(domain);
    for field in fields {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field);
    }
    format!("{:x}", digest.finalize())
}

fn claim_token(operation_id: Uuid, generation: i64, actor: &str) -> String {
    digest_hex(
        CLAIM_TOKEN_DOMAIN,
        &[
            operation_id.as_bytes(),
            &generation.to_be_bytes(),
            actor.as_bytes(),
        ],
    )
}

fn claim_token_digest(token: &str) -> String {
    digest_hex(CLAIM_TOKEN_DOMAIN, &[token.as_bytes()])
}

fn classify_recovery(source: EventMatch, target: TargetMatch) -> RecoveryAction {
    match (source, target) {
        (EventMatch::Missing, TargetMatch::Missing) => RecoveryAction::AppendAndFork,
        (EventMatch::Exact, TargetMatch::Missing) => RecoveryAction::Fork,
        (EventMatch::Exact, TargetMatch::Exact) => RecoveryAction::Finalize,
        _ => RecoveryAction::Reconcile,
    }
}

#[cfg(test)]
fn transition_allowed(from: ContinuationState, to: ContinuationState) -> bool {
    matches!(
        (from, to),
        (ContinuationState::Prepared, ContinuationState::Claimed)
            | (ContinuationState::Prepared, ContinuationState::Aborted)
            | (ContinuationState::Claimed, ContinuationState::Claimed)
            | (ContinuationState::Claimed, ContinuationState::Committing)
            | (ContinuationState::Claimed, ContinuationState::Aborted)
            | (ContinuationState::Committing, ContinuationState::Committing)
            | (ContinuationState::Committing, ContinuationState::Committed)
            | (
                ContinuationState::Committing,
                ContinuationState::ReconciliationRequired
            )
    )
}

#[derive(Debug, Deserialize)]
struct CompactContinueBody {
    idempotency_key: String,
    summary: String,
    #[serde(default)]
    loss_report: String,
    #[serde(default)]
    target_session_id: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
struct ContinuationRow {
    operation_id: Uuid,
    company_id: Uuid,
    source_session_id: String,
    target_session_id: String,
    idempotency_key: String,
    source_active_leaf_id: Uuid,
    source_chain_head: String,
    compaction_event_id: Uuid,
    source_event_ids: Vec<Uuid>,
    summary: String,
    loss_report: String,
    compaction_payload_hash: String,
    authority_actor: String,
    governance: SqlxJson<Value>,
    state: String,
    state_version: i64,
    claimed_by: Option<String>,
    claim_token_digest: Option<String>,
    claim_generation: i64,
    claim_expires_at: Option<DateTime<Utc>>,
    target_chain_head: Option<String>,
    latest_receipt_id: Uuid,
    last_error: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    committed_at: Option<DateTime<Utc>>,
}

const CONTINUATION_COLUMNS: &str = r#"operation_id,company_id,source_session_id,target_session_id,
    idempotency_key,source_active_leaf_id,source_chain_head,compaction_event_id,
    source_event_ids,summary,loss_report,compaction_payload_hash,authority_actor,
    governance,state,state_version,claimed_by,claim_token_digest,claim_generation,
    claim_expires_at,target_chain_head,latest_receipt_id,last_error,created_at,
    updated_at,committed_at"#;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/dialogue/sessions/:source_session_id/compact-continue",
            post(post_compact_continue),
        )
        .route(
            "/api/company/companies/:company_id/dialogue/sessions/:source_session_id/compact-continue/:operation_id",
            get(get_compact_continue),
        )
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn not_found(message: impl Into<String>) -> ApiError {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": message.into() })),
    )
}

fn conflict(message: impl Into<String>) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": message.into() })),
    )
}

fn internal(message: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": message.to_string() })),
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn compaction_payload(row: &ContinuationRow) -> DialogueEventPayload {
    DialogueEventPayload::Compaction {
        summary: row.summary.clone(),
        source_event_ids: row
            .source_event_ids
            .iter()
            .copied()
            .map(DialogueEventId)
            .collect(),
        loss_report: row.loss_report.clone(),
    }
}

fn public_projection(row: &ContinuationRow) -> Value {
    json!({
        "schema": "company_os.dialogue_compact_continue.v1",
        "operation_id": row.operation_id,
        "company_id": row.company_id,
        "source_session_id": row.source_session_id,
        "target_session_id": row.target_session_id,
        "source_active_leaf_id": row.source_active_leaf_id,
        "source_chain_head": row.source_chain_head,
        "compaction_event_id": row.compaction_event_id,
        "compaction_payload_hash": row.compaction_payload_hash,
        "state": row.state,
        "state_version": row.state_version,
        "claim_generation": row.claim_generation,
        "claim_expires_at": row.claim_expires_at,
        "target_chain_head": row.target_chain_head,
        "latest_receipt_id": row.latest_receipt_id,
        "last_error": row.last_error,
        "created_at": row.created_at,
        "updated_at": row.updated_at,
        "committed_at": row.committed_at,
    })
}

async fn load_by_idempotency_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    idempotency_key: &str,
) -> Result<Option<ContinuationRow>, ApiError> {
    sqlx::query_as::<_, ContinuationRow>(&format!(
        "SELECT {CONTINUATION_COLUMNS} FROM company_dialogue_continuations \
         WHERE company_id=$1 AND idempotency_key=$2 FOR UPDATE"
    ))
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

async fn load_operation(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    operation_id: Uuid,
) -> Result<Option<ContinuationRow>, ApiError> {
    sqlx::query_as::<_, ContinuationRow>(&format!(
        "SELECT {CONTINUATION_COLUMNS} FROM company_dialogue_continuations \
         WHERE company_id=$1 AND operation_id=$2"
    ))
    .bind(company_id)
    .bind(operation_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)
}

fn receipt_payload(row: &ContinuationRow, state: ContinuationState, version: i64) -> Value {
    json!({
        "schema": "company_os.dialogue_compact_continue_receipt.v1",
        "operation_id": row.operation_id,
        "source_session_id": row.source_session_id,
        "target_session_id": row.target_session_id,
        "source_active_leaf_id": row.source_active_leaf_id,
        "source_chain_head": row.source_chain_head,
        "compaction_event_id": row.compaction_event_id,
        "compaction_payload_hash": row.compaction_payload_hash,
        "state": state.as_str(),
        "state_version": version,
        "claim_generation": row.claim_generation,
        "target_chain_head": row.target_chain_head,
        "last_error": row.last_error,
        "raw_summary_excluded": true,
        "raw_claim_token_excluded": true,
    })
}

async fn append_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    row: &ContinuationRow,
    state: ContinuationState,
    version: i64,
) -> Result<Uuid, ApiError> {
    let payload = super::work_package_governance::with_governance(
        receipt_payload(row, state, version),
        &row.governance.0,
    );
    sqlx::query_scalar(
        r#"INSERT INTO governance_events
              (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,$3,'dialogue_continuation',$4,$5,'info','system')
           RETURNING id"#,
    )
    .bind(row.company_id)
    .bind(&row.authority_actor)
    .bind(format!(
        "authored_dialogue_compact_continue_{}",
        state.as_str()
    ))
    .bind(row.operation_id.to_string())
    .bind(SqlxJson(payload))
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)
}

fn exact_retry_matches(
    row: &ContinuationRow,
    source_session_id: &str,
    requested_target: Option<&str>,
    body: &CompactContinueBody,
    actor: &str,
) -> bool {
    row.source_session_id == source_session_id
        && requested_target.is_none_or(|target| row.target_session_id == target)
        && row.idempotency_key == body.idempotency_key.trim()
        && row.summary == body.summary
        && row.loss_report == body.loss_report
        && row.authority_actor == actor
}

async fn prepare_operation(
    pool: &PgPool,
    root: &Path,
    company_id: Uuid,
    source_session_id: &str,
    target_session_id: &str,
    requested_target: Option<&str>,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: &CompactContinueBody,
) -> Result<ContinuationRow, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (_, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _) = resolve_principal_tx(
        &mut tx,
        company_id,
        headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;

    if let Some(existing) =
        load_by_idempotency_tx(&mut tx, company_id, body.idempotency_key.trim()).await?
    {
        if !exact_retry_matches(&existing, source_session_id, requested_target, body, &actor) {
            return Err(conflict(
                "idempotency key is already bound to a different continuation",
            ));
        }
        tx.commit().await.map_err(internal)?;
        return Ok(existing);
    }

    if store_dir(root, target_session_id).exists() {
        return Err(conflict("target dialogue session already exists"));
    }
    let source = open_scoped_store(root, source_session_id, company_id)?;
    let active = source
        .materialize()
        .map_err(|error| internal(format!("materialize source dialogue: {error}")))?;
    let Some(active_leaf) = active.last() else {
        return Err(conflict("source dialogue has no active leaf"));
    };
    let operation_id = Uuid::new_v4();
    let compaction_event_id = deterministic_compaction_event_id(operation_id);
    let source_event_ids = active
        .iter()
        .map(|event| event.event_id.0)
        .collect::<Vec<_>>();
    let payload = DialogueEventPayload::Compaction {
        summary: body.summary.clone(),
        source_event_ids: source_event_ids
            .iter()
            .copied()
            .map(DialogueEventId)
            .collect(),
        loss_report: body.loss_report.clone(),
    };
    let now = Utc::now();
    let mut row = ContinuationRow {
        operation_id,
        company_id,
        source_session_id: source_session_id.to_string(),
        target_session_id: target_session_id.to_string(),
        idempotency_key: body.idempotency_key.trim().to_string(),
        source_active_leaf_id: active_leaf.event_id.0,
        source_chain_head: source.chain_head().to_string(),
        compaction_event_id,
        source_event_ids,
        summary: body.summary.clone(),
        loss_report: body.loss_report.clone(),
        compaction_payload_hash: payload.content_hash(),
        authority_actor: actor,
        governance: SqlxJson(redact_value(&governance)),
        state: ContinuationState::Prepared.as_str().to_string(),
        state_version: 1,
        claimed_by: None,
        claim_token_digest: None,
        claim_generation: 0,
        claim_expires_at: None,
        target_chain_head: None,
        latest_receipt_id: Uuid::nil(),
        last_error: None,
        created_at: now,
        updated_at: now,
        committed_at: None,
    };
    row.latest_receipt_id =
        append_receipt_tx(&mut tx, &row, ContinuationState::Prepared, 1).await?;
    let inserted = sqlx::query_as::<_, ContinuationRow>(&format!(
        r#"INSERT INTO company_dialogue_continuations(
               operation_id,company_id,source_session_id,target_session_id,idempotency_key,
               source_active_leaf_id,source_chain_head,compaction_event_id,source_event_ids,
               summary,loss_report,compaction_payload_hash,authority_actor,governance,
               state,state_version,claim_generation,latest_receipt_id)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,
                  'prepared',1,0,$15)
           RETURNING {CONTINUATION_COLUMNS}"#
    ))
    .bind(row.operation_id)
    .bind(row.company_id)
    .bind(&row.source_session_id)
    .bind(&row.target_session_id)
    .bind(&row.idempotency_key)
    .bind(row.source_active_leaf_id)
    .bind(&row.source_chain_head)
    .bind(row.compaction_event_id)
    .bind(&row.source_event_ids)
    .bind(&row.summary)
    .bind(&row.loss_report)
    .bind(&row.compaction_payload_hash)
    .bind(&row.authority_actor)
    .bind(&row.governance)
    .bind(row.latest_receipt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if error
            .as_database_error()
            .and_then(|database| database.code())
            .as_deref()
            == Some("23505")
        {
            conflict("target session or idempotency key is already reserved")
        } else {
            internal(error)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(inserted)
}

async fn authorize_transition_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    expected_actor: &str,
) -> Result<(), ApiError> {
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _) = resolve_principal_tx(tx, company_id, headers, "", "operator").await?;
    if actor != expected_actor {
        return Err(conflict(
            "continuation recovery requires the preparing principal",
        ));
    }
    Ok(())
}

async fn claim_operation(
    pool: &PgPool,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    prepared: &ContinuationRow,
) -> Result<(ContinuationRow, String), ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, prepared.company_id)
        .await
        .map_err(internal)?;
    authorize_transition_tx(
        &mut tx,
        prepared.company_id,
        headers,
        admission,
        &prepared.authority_actor,
    )
    .await?;
    let mut row = sqlx::query_as::<_, ContinuationRow>(&format!(
        "SELECT {CONTINUATION_COLUMNS} FROM company_dialogue_continuations \
         WHERE company_id=$1 AND operation_id=$2 FOR UPDATE"
    ))
    .bind(prepared.company_id)
    .bind(prepared.operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let state = ContinuationState::parse(&row.state)?;
    if matches!(state, ContinuationState::Committed) {
        tx.commit().await.map_err(internal)?;
        return Ok((row, String::new()));
    }
    if matches!(
        state,
        ContinuationState::ReconciliationRequired | ContinuationState::Aborted
    ) {
        return Err(conflict(format!(
            "continuation is terminal in state {}",
            state.as_str()
        )));
    }
    if matches!(
        state,
        ContinuationState::Claimed | ContinuationState::Committing
    ) {
        if row.claimed_by.as_deref() != Some(row.authority_actor.as_str()) {
            return Err(conflict("continuation is claimed by another principal"));
        }
        if row
            .claim_expires_at
            .is_some_and(|expires_at| expires_at > Utc::now())
        {
            let token = claim_token(row.operation_id, row.claim_generation, &row.authority_actor);
            let token_digest = claim_token_digest(&token);
            if row.claim_token_digest.as_deref() != Some(token_digest.as_str()) {
                return Err(conflict("continuation claim digest is invalid"));
            }
            tx.commit().await.map_err(internal)?;
            return Ok((row, token));
        }
        let prior_state = state;
        let prior_generation = row.claim_generation;
        row.state_version += 1;
        row.claim_generation += 1;
        let token = claim_token(row.operation_id, row.claim_generation, &row.authority_actor);
        row.claim_token_digest = Some(claim_token_digest(&token));
        row.claim_expires_at = Some(Utc::now() + Duration::seconds(CLAIM_LEASE_SECONDS));
        row.latest_receipt_id =
            append_receipt_tx(&mut tx, &row, prior_state, row.state_version).await?;
        let reclaimed = sqlx::query_as::<_, ContinuationRow>(&format!(
            r#"UPDATE company_dialogue_continuations
                  SET state_version=$3,claim_token_digest=$4,claim_generation=$5,
                      claim_expires_at=$6,latest_receipt_id=$7,last_error=NULL
                WHERE company_id=$1 AND operation_id=$2 AND state=$8
                  AND claim_generation=$9 AND claim_expires_at<=clock_timestamp()
                RETURNING {CONTINUATION_COLUMNS}"#
        ))
        .bind(row.company_id)
        .bind(row.operation_id)
        .bind(row.state_version)
        .bind(&row.claim_token_digest)
        .bind(row.claim_generation)
        .bind(row.claim_expires_at)
        .bind(row.latest_receipt_id)
        .bind(prior_state.as_str())
        .bind(prior_generation)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        return Ok((reclaimed, token));
    }

    let next_generation = 1;
    let token = claim_token(row.operation_id, next_generation, &row.authority_actor);
    row.state = ContinuationState::Claimed.as_str().to_string();
    row.state_version += 1;
    row.claim_generation = next_generation;
    row.claimed_by = Some(row.authority_actor.clone());
    row.claim_token_digest = Some(claim_token_digest(&token));
    row.claim_expires_at = Some(Utc::now() + Duration::seconds(CLAIM_LEASE_SECONDS));
    row.latest_receipt_id =
        append_receipt_tx(&mut tx, &row, ContinuationState::Claimed, row.state_version).await?;
    let claimed = sqlx::query_as::<_, ContinuationRow>(&format!(
        r#"UPDATE company_dialogue_continuations
              SET state='claimed',state_version=$3,claimed_by=$4,
                  claim_token_digest=$5,claim_generation=$6,claim_expires_at=$7,
                  latest_receipt_id=$8,last_error=NULL
            WHERE company_id=$1 AND operation_id=$2 AND state='prepared'
            RETURNING {CONTINUATION_COLUMNS}"#
    ))
    .bind(row.company_id)
    .bind(row.operation_id)
    .bind(row.state_version)
    .bind(&row.claimed_by)
    .bind(&row.claim_token_digest)
    .bind(row.claim_generation)
    .bind(row.claim_expires_at)
    .bind(row.latest_receipt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((claimed, token))
}

async fn enter_committing(
    pool: &PgPool,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    claimed: &ContinuationRow,
    token: &str,
) -> Result<ContinuationRow, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, claimed.company_id)
        .await
        .map_err(internal)?;
    authorize_transition_tx(
        &mut tx,
        claimed.company_id,
        headers,
        admission,
        &claimed.authority_actor,
    )
    .await?;
    let mut row = sqlx::query_as::<_, ContinuationRow>(&format!(
        "SELECT {CONTINUATION_COLUMNS} FROM company_dialogue_continuations \
         WHERE company_id=$1 AND operation_id=$2 FOR UPDATE"
    ))
    .bind(claimed.company_id)
    .bind(claimed.operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let state = ContinuationState::parse(&row.state)?;
    if matches!(
        state,
        ContinuationState::Committed | ContinuationState::Committing
    ) {
        tx.commit().await.map_err(internal)?;
        return Ok(row);
    }
    if state != ContinuationState::Claimed
        || row.claim_token_digest.as_deref() != Some(claim_token_digest(token).as_str())
    {
        return Err(conflict("live continuation claim is required"));
    }
    row.state = ContinuationState::Committing.as_str().to_string();
    row.state_version += 1;
    row.claim_expires_at = Some(Utc::now() + Duration::seconds(CLAIM_LEASE_SECONDS));
    row.latest_receipt_id = append_receipt_tx(
        &mut tx,
        &row,
        ContinuationState::Committing,
        row.state_version,
    )
    .await?;
    let committing = sqlx::query_as::<_, ContinuationRow>(&format!(
        r#"UPDATE company_dialogue_continuations
              SET state='committing',state_version=$3,claim_expires_at=$4,
                  latest_receipt_id=$5,last_error=NULL
            WHERE company_id=$1 AND operation_id=$2 AND state='claimed'
              AND claim_token_digest=$6 AND claim_generation=$7
            RETURNING {CONTINUATION_COLUMNS}"#
    ))
    .bind(row.company_id)
    .bind(row.operation_id)
    .bind(row.state_version)
    .bind(row.claim_expires_at)
    .bind(row.latest_receipt_id)
    .bind(claim_token_digest(token))
    .bind(row.claim_generation)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(committing)
}

fn observe_source(row: &ContinuationRow, source: &DialogueStore) -> Result<EventMatch, String> {
    let events = source
        .load_events()
        .map_err(|error| format!("read source dialogue: {error}"))?;
    if let Some(event) = events
        .iter()
        .find(|event| event.event_id.0 == row.compaction_event_id)
    {
        let exact = event.parent_id.map(|id| id.0) == Some(row.source_active_leaf_id)
            && event.company_id.0 == row.company_id
            && event.payload_hash == row.compaction_payload_hash
            && event.payload == compaction_payload(row);
        return Ok(if exact {
            EventMatch::Exact
        } else {
            EventMatch::Conflicting
        });
    }
    let active_leaf = source
        .active_leaf_id()
        .map_err(|error| format!("read source active leaf: {error}"))?;
    Ok(
        if active_leaf.map(|event_id| event_id.0) == Some(row.source_active_leaf_id)
            && source.chain_head() == row.source_chain_head
        {
            EventMatch::Missing
        } else {
            EventMatch::Conflicting
        },
    )
}

fn observe_target(
    row: &ContinuationRow,
    source_dir: &Path,
    target_dir: &Path,
) -> Result<TargetMatch, String> {
    if !target_dir.exists() {
        return Ok(TargetMatch::Missing);
    }
    if !target_dir.is_dir() {
        return Ok(TargetMatch::Conflicting);
    }
    let target = DialogueStore::open(target_dir)
        .map_err(|error| format!("open target dialogue: {error}"))?;
    let events = target
        .load_events()
        .map_err(|error| format!("read target dialogue: {error}"))?;
    let provenance_exact = target.fork_provenance().is_some_and(|provenance| {
        provenance.source_dir == source_dir && provenance.source_event.0 == row.compaction_event_id
    });
    let event_exact = events.last().is_some_and(|event| {
        event.event_id.0 == row.compaction_event_id
            && event.parent_id.map(|id| id.0) == Some(row.source_active_leaf_id)
            && event.company_id.0 == row.company_id
            && event.payload_hash == row.compaction_payload_hash
            && event.payload == compaction_payload(row)
    });
    let exact_count = events.len() == row.source_event_ids.len() + 1;
    Ok(if provenance_exact && event_exact && exact_count {
        TargetMatch::Exact
    } else {
        TargetMatch::Conflicting
    })
}

fn append_compaction(row: &ContinuationRow, source: &mut DialogueStore) -> Result<(), String> {
    let events = source
        .load_events()
        .map_err(|error| format!("read source dialogue: {error}"))?;
    let parent = events
        .iter()
        .find(|event| event.event_id.0 == row.source_active_leaf_id)
        .ok_or_else(|| "prepared source leaf is absent".to_string())?;
    let sequence = events
        .iter()
        .map(|event| event.sequence)
        .max()
        .map_or(0, |sequence| sequence + 1);
    let event = DialogueEvent::new(
        DialogueEventId(row.compaction_event_id),
        Some(parent.event_id),
        sequence,
        now_ms(),
        CompanyId(row.company_id),
        parent.thread_id,
        compaction_payload(row),
    );
    if event.payload_hash != row.compaction_payload_hash {
        return Err("prepared compaction payload digest mismatch".into());
    }
    source
        .append(&event)
        .map_err(|error| format!("append compaction event: {error}"))
}

fn target_chain_head(target_dir: &Path) -> Result<String, String> {
    let target = DialogueStore::open(target_dir)
        .map_err(|error| format!("open committed target dialogue: {error}"))?;
    Ok(target.chain_head().to_string())
}

fn commit_filesystem(root: &Path, row: &ContinuationRow) -> Result<String, String> {
    let source_dir = store_dir(root, &row.source_session_id);
    let target_dir = store_dir(root, &row.target_session_id);
    let mut source =
        open_scoped_store(root, &row.source_session_id, row.company_id).map_err(|error| {
            error.1 .0["error"]
                .as_str()
                .unwrap_or("source open failed")
                .to_string()
        })?;
    let source_match = observe_source(row, &source)?;
    let target_match = observe_target(row, &source_dir, &target_dir)?;
    match classify_recovery(source_match, target_match) {
        RecoveryAction::AppendAndFork => {
            append_compaction(row, &mut source)?;
            let fork_result = source
                .fork_to(&target_dir, DialogueEventId(row.compaction_event_id))
                .map(drop);
            if let Err(error) = fork_result {
                if observe_target(row, &source_dir, &target_dir)? != TargetMatch::Exact {
                    return Err(format!("fork target outcome is ambiguous: {error}"));
                }
            }
            target_chain_head(&target_dir)
        }
        RecoveryAction::Fork => {
            let fork_result = source
                .fork_to(&target_dir, DialogueEventId(row.compaction_event_id))
                .map(drop);
            if let Err(error) = fork_result {
                if observe_target(row, &source_dir, &target_dir)? != TargetMatch::Exact {
                    return Err(format!("fork target outcome is ambiguous: {error}"));
                }
            }
            target_chain_head(&target_dir)
        }
        RecoveryAction::Finalize => target_chain_head(&target_dir),
        RecoveryAction::Reconcile => {
            Err("source or target dialogue state contradicts the prepared continuation".into())
        }
    }
}

async fn settle_operation(
    pool: &PgPool,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    committing: &ContinuationRow,
    token: &str,
    outcome: Result<String, String>,
) -> Result<ContinuationRow, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, committing.company_id)
        .await
        .map_err(internal)?;
    authorize_transition_tx(
        &mut tx,
        committing.company_id,
        headers,
        admission,
        &committing.authority_actor,
    )
    .await?;
    let mut row = sqlx::query_as::<_, ContinuationRow>(&format!(
        "SELECT {CONTINUATION_COLUMNS} FROM company_dialogue_continuations \
         WHERE company_id=$1 AND operation_id=$2 FOR UPDATE"
    ))
    .bind(committing.company_id)
    .bind(committing.operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let current = ContinuationState::parse(&row.state)?;
    if current == ContinuationState::Committed {
        tx.commit().await.map_err(internal)?;
        return Ok(row);
    }
    let token_digest = claim_token_digest(token);
    if current != ContinuationState::Committing
        || row.claim_token_digest.as_deref() != Some(token_digest.as_str())
        || row.claim_generation != committing.claim_generation
    {
        return Err(conflict("committing continuation claim is stale"));
    }
    let next = if outcome.is_ok() {
        ContinuationState::Committed
    } else {
        ContinuationState::ReconciliationRequired
    };
    row.state = next.as_str().to_string();
    row.state_version += 1;
    match outcome {
        Ok(chain_head) => {
            row.target_chain_head = Some(chain_head);
            row.committed_at = Some(Utc::now());
            row.last_error = None;
        }
        Err(error) => {
            row.last_error = Some(redact_text(&error).chars().take(2048).collect());
            row.target_chain_head = None;
            row.committed_at = None;
        }
    }
    row.latest_receipt_id = append_receipt_tx(&mut tx, &row, next, row.state_version).await?;
    let settled = sqlx::query_as::<_, ContinuationRow>(&format!(
        r#"UPDATE company_dialogue_continuations
              SET state=$3,state_version=$4,target_chain_head=$5,committed_at=$6,
                  last_error=$7,latest_receipt_id=$8
            WHERE company_id=$1 AND operation_id=$2 AND state='committing'
              AND claim_token_digest=$9 AND claim_generation=$10
            RETURNING {CONTINUATION_COLUMNS}"#
    ))
    .bind(row.company_id)
    .bind(row.operation_id)
    .bind(&row.state)
    .bind(row.state_version)
    .bind(&row.target_chain_head)
    .bind(row.committed_at)
    .bind(&row.last_error)
    .bind(row.latest_receipt_id)
    .bind(token_digest)
    .bind(row.claim_generation)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(settled)
}

async fn post_compact_continue(
    State(st): State<ConsoleState>,
    AxumPath((company_id, source_session_id)): AxumPath<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(mut body): Json<CompactContinueBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "company database not configured" })),
        ));
    };
    admission.require_company(company_id)?;
    let source_session_id = safe_session_id(&source_session_id)
        .ok_or_else(|| bad_request("invalid source session id"))?
        .to_string();
    body.idempotency_key = body.idempotency_key.trim().to_string();
    if body.idempotency_key.is_empty() || body.idempotency_key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(bad_request("idempotency_key must contain 1..256 bytes"));
    }
    validate_compact_text(&body.summary, &body.loss_report).map_err(bad_request)?;
    let requested_target = body
        .target_session_id
        .as_deref()
        .map(|target| {
            safe_session_id(target)
                .map(str::to_string)
                .ok_or_else(|| bad_request("invalid target_session_id"))
        })
        .transpose()?;
    let target_session_id = requested_target
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    if source_session_id == target_session_id {
        return Err(bad_request("target session must differ from source"));
    }
    let root = company_sessions_root(pool, company_id).await?;

    let prepare_target = target_session_id.clone();
    let prepare_guards = lock_dialogue_sessions(
        company_id,
        &[source_session_id.as_str(), prepare_target.as_str()],
    )
    .await;
    let prepared = prepare_operation(
        pool,
        &root,
        company_id,
        &source_session_id,
        &target_session_id,
        requested_target.as_deref(),
        &headers,
        &admission,
        &body,
    )
    .await?;
    drop(prepare_guards);

    if ContinuationState::parse(&prepared.state)? == ContinuationState::Committed {
        return Ok((StatusCode::OK, Json(public_projection(&prepared))));
    }
    let session_guards = lock_dialogue_sessions(
        company_id,
        &[
            prepared.source_session_id.as_str(),
            prepared.target_session_id.as_str(),
        ],
    )
    .await;
    let (claimed, token) = claim_operation(pool, &headers, &admission, &prepared).await?;
    if ContinuationState::parse(&claimed.state)? == ContinuationState::Committed {
        return Ok((StatusCode::OK, Json(public_projection(&claimed))));
    }
    let committing = enter_committing(pool, &headers, &admission, &claimed, &token).await?;
    let outcome = commit_filesystem(&root, &committing);
    let settled =
        settle_operation(pool, &headers, &admission, &committing, &token, outcome).await?;
    drop(session_guards);
    let status = if ContinuationState::parse(&settled.state)? == ContinuationState::Committed {
        StatusCode::CREATED
    } else {
        StatusCode::CONFLICT
    };
    Ok((status, Json(public_projection(&settled))))
}

async fn get_compact_continue(
    State(st): State<ConsoleState>,
    AxumPath((company_id, source_session_id, operation_id)): AxumPath<(Uuid, String, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "company database not configured" })),
        ));
    };
    let source_session_id = safe_session_id(&source_session_id)
        .ok_or_else(|| bad_request("invalid source session id"))?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    let row = load_operation(&mut tx, company_id, operation_id)
        .await?
        .ok_or_else(|| not_found("dialogue continuation not found"))?;
    if row.source_session_id != source_session_id {
        return Err(not_found("dialogue continuation not found"));
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(public_projection(&row)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_core::dialogue_event::ThreadId;
    use serde_json::json;
    use uuid::Uuid;

    fn seeded_source(root: &Path, company_id: Uuid, session_id: &str) -> ContinuationRow {
        let source_dir = store_dir(root, session_id);
        let mut source = DialogueStore::open(&source_dir).expect("open source");
        let event = DialogueEvent::new(
            DialogueEventId(Uuid::from_u128(11)),
            None,
            1,
            1_700_000_000_000,
            CompanyId(company_id),
            ThreadId(Uuid::from_u128(12)),
            DialogueEventPayload::UserMessage {
                text: "source turn".into(),
            },
        );
        source.append(&event).expect("seed source");
        let operation_id = Uuid::from_u128(13);
        let compaction_event_id = deterministic_compaction_event_id(operation_id);
        let summary = "compact handoff".to_string();
        let loss_report = "none".to_string();
        let payload = DialogueEventPayload::Compaction {
            summary: summary.clone(),
            source_event_ids: vec![event.event_id],
            loss_report: loss_report.clone(),
        };
        let now = Utc::now();
        ContinuationRow {
            operation_id,
            company_id,
            source_session_id: session_id.into(),
            target_session_id: "target".into(),
            idempotency_key: "test-key".into(),
            source_active_leaf_id: event.event_id.0,
            source_chain_head: source.chain_head().into(),
            compaction_event_id,
            source_event_ids: vec![event.event_id.0],
            summary,
            loss_report,
            compaction_payload_hash: payload.content_hash(),
            authority_actor: "operator".into(),
            governance: SqlxJson(json!({})),
            state: "committing".into(),
            state_version: 3,
            claimed_by: Some("operator".into()),
            claim_token_digest: Some("0".repeat(64)),
            claim_generation: 1,
            claim_expires_at: Some(now + Duration::minutes(5)),
            target_chain_head: None,
            latest_receipt_id: Uuid::from_u128(14),
            last_error: None,
            created_at: now,
            updated_at: now,
            committed_at: None,
        }
    }

    #[test]
    fn compaction_event_identity_is_deterministic_and_operation_bound() {
        let operation = Uuid::from_u128(1);
        let first = deterministic_compaction_event_id(operation);
        assert_eq!(first, deterministic_compaction_event_id(operation));
        assert_ne!(first, deterministic_compaction_event_id(Uuid::from_u128(2)));
        assert_eq!(first.get_version_num(), 5);
    }

    #[test]
    fn compact_text_limits_are_utf8_byte_bounded() {
        assert!(validate_compact_text("summary", "loss").is_ok());
        assert!(validate_compact_text(&"x".repeat(MAX_SUMMARY_BYTES + 1), "loss").is_err());
        assert!(validate_compact_text("summary", &"x".repeat(MAX_LOSS_REPORT_BYTES + 1)).is_err());
        assert!(validate_compact_text("", "loss").is_err());
    }

    #[test]
    fn recovery_classification_only_replays_proven_safe_states() {
        assert_eq!(
            classify_recovery(EventMatch::Missing, TargetMatch::Missing),
            RecoveryAction::AppendAndFork
        );
        assert_eq!(
            classify_recovery(EventMatch::Exact, TargetMatch::Missing),
            RecoveryAction::Fork
        );
        assert_eq!(
            classify_recovery(EventMatch::Exact, TargetMatch::Exact),
            RecoveryAction::Finalize
        );
        for (source, target) in [
            (EventMatch::Conflicting, TargetMatch::Missing),
            (EventMatch::Missing, TargetMatch::Exact),
            (EventMatch::Exact, TargetMatch::Conflicting),
        ] {
            assert_eq!(classify_recovery(source, target), RecoveryAction::Reconcile);
        }
    }

    #[test]
    fn continuation_transition_matrix_is_fail_closed() {
        assert!(transition_allowed(
            ContinuationState::Prepared,
            ContinuationState::Claimed
        ));
        assert!(transition_allowed(
            ContinuationState::Claimed,
            ContinuationState::Committing
        ));
        assert!(transition_allowed(
            ContinuationState::Committing,
            ContinuationState::Committed
        ));
        assert!(transition_allowed(
            ContinuationState::Committing,
            ContinuationState::ReconciliationRequired
        ));
        assert!(!transition_allowed(
            ContinuationState::Prepared,
            ContinuationState::Committed
        ));
        assert!(!transition_allowed(
            ContinuationState::Committed,
            ContinuationState::Committing
        ));
    }

    #[test]
    fn filesystem_commit_recovers_intent_compaction_and_completed_fork() {
        let temp = tempfile::tempdir().expect("tempdir");
        let row = seeded_source(temp.path(), Uuid::from_u128(10), "source");

        let first_head = commit_filesystem(temp.path(), &row).expect("intent-only commit");
        assert!(!first_head.is_empty());
        let source = DialogueStore::open(&store_dir(temp.path(), "source")).expect("source");
        assert_eq!(observe_source(&row, &source).unwrap(), EventMatch::Exact);
        assert_eq!(
            observe_target(
                &row,
                &store_dir(temp.path(), "source"),
                &store_dir(temp.path(), "target")
            )
            .unwrap(),
            TargetMatch::Exact
        );

        drop(source);
        let retry_head = commit_filesystem(temp.path(), &row).expect("fork-complete recovery");
        assert_eq!(retry_head, first_head);

        let second_temp = tempfile::tempdir().expect("second tempdir");
        let second = seeded_source(second_temp.path(), Uuid::from_u128(20), "source");
        let mut source =
            DialogueStore::open(&store_dir(second_temp.path(), "source")).expect("source");
        append_compaction(&second, &mut source).expect("append only");
        drop(source);
        assert!(commit_filesystem(second_temp.path(), &second).is_ok());
    }

    #[test]
    fn conflicting_target_fails_to_reconciliation_path() {
        let temp = tempfile::tempdir().expect("tempdir");
        let row = seeded_source(temp.path(), Uuid::from_u128(30), "source");
        DialogueStore::open(&store_dir(temp.path(), "target")).expect("empty conflicting target");
        let error = commit_filesystem(temp.path(), &row).expect_err("must refuse ambiguity");
        assert!(error.contains("contradicts"));
    }
}
