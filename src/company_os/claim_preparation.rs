//! Selector-neutral preparation of governed Beads claim intents.
//!
//! Selection decisions are optional advisory provenance. Claim legality is
//! derived exclusively from current Company OS task, identity, capability,
//! Beads evidence, policy, capacity, and budget state in this transaction.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

use super::bead_outbox::{Operation, OutboxOperation, PrepareRequest};

const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;

#[derive(Clone, Debug)]
pub(crate) struct ClaimPreparationRequest<'a> {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub bead_id: &'a str,
    pub idempotency_key: &'a str,
    pub actor: &'a str,
    pub principal_token_id: Uuid,
    pub principal_id: Uuid,
    pub selection_decision_id: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub(crate) struct ClaimPreparationOutcome {
    pub operation: OutboxOperation,
    pub created: bool,
}

#[derive(Debug)]
pub(crate) enum ClaimPreparationError {
    BadRequest(&'static str),
    NotFound(&'static str),
    Forbidden(&'static str),
    Conflict {
        message: &'static str,
        reason: Option<String>,
    },
    Internal(String),
}

impl ClaimPreparationError {
    fn internal(error: impl ToString) -> Self {
        Self::Internal(error.to_string())
    }

    fn conflict(message: &'static str) -> Self {
        Self::Conflict {
            message,
            reason: None,
        }
    }
}

#[derive(sqlx::FromRow)]
struct AgentRow {
    capabilities: Option<String>,
    adapter_config: SqlxJson<Value>,
    budget_monthly_cents: Option<i32>,
}

#[derive(sqlx::FromRow)]
struct DecisionRow {
    task_id: Uuid,
    agent_ref: Option<String>,
    company_agent_id: Option<Uuid>,
    bead_id: Option<String>,
    created_at: DateTime<Utc>,
}

fn valid_idempotency_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDEMPOTENCY_KEY_BYTES
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn preparation_request_hash_with_decision(
    request: &ClaimPreparationRequest<'_>,
    selection_decision_id: Option<Uuid>,
) -> String {
    let body = json!({
        "company_id":request.company_id,
        "task_id":request.task_id,
        "bead_id":request.bead_id.trim(),
        "idempotency_key":request.idempotency_key.trim(),
        "principal_kind":"company_agent",
        "principal_id":request.principal_id,
        "selection_decision_id":selection_decision_id,
    });
    format!("{:x}", Sha256::digest(body.to_string().as_bytes()))
}

fn preparation_request_hash(request: &ClaimPreparationRequest<'_>) -> String {
    preparation_request_hash_with_decision(request, request.selection_decision_id)
}

fn normalized(values: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    values
        .into_iter()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}

fn required_skills(value: &Value) -> BTreeSet<String> {
    let values = value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|reference| reference.get("kind").and_then(Value::as_str) == Some("skill"))
        .filter_map(|reference| reference.get("ref").and_then(Value::as_str))
        .map(ToOwned::to_owned);
    normalized(values)
}

fn agent_skills(capabilities: Option<&str>, adapter_config: &Value) -> BTreeSet<String> {
    let capabilities = capabilities
        .unwrap_or_default()
        .split(',')
        .map(ToOwned::to_owned);
    let adapter_skills = adapter_config
        .pointer("/paperclip/skills")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned);
    normalized(capabilities.chain(adapter_skills))
}

async fn persist_refusal(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimPreparationRequest<'_>,
    reason: &str,
) -> Result<ClaimPreparationError, ClaimPreparationError> {
    let request_hash = preparation_request_hash(request);
    let (subject_type, subject_id) = request
        .selection_decision_id
        .map(|id| ("flywheel_selection", id.to_string()))
        .unwrap_or_else(|| ("task", request.task_id.to_string()));
    sqlx::query(
        r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'authored_flywheel_claim_refused',$3,$4,$5,'warning','system')"#,
    )
    .bind(request.company_id)
    .bind(request.actor)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(json!({
        "schema":"hsm.flywheel.claim_refusal.v1",
        "decision_id":request.selection_decision_id,
        "task_id":request.task_id,
        "bead_id":request.bead_id,
        "idempotency_key":request.idempotency_key.trim(),
        "request_hash":request_hash,
        "reason":reason,
    })))
    .execute(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    Ok(ClaimPreparationError::Conflict {
        message: "flywheel claim refused",
        reason: Some(reason.to_string()),
    })
}

async fn existing_refusal_for_key_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    idempotency_key: &str,
) -> Result<Option<(Option<String>, Option<String>)>, ClaimPreparationError> {
    sqlx::query_as(
        r#"SELECT payload->>'request_hash',payload->>'reason'
           FROM governance_events
           WHERE company_id=$1 AND action='authored_flywheel_claim_refused'
             AND payload->>'idempotency_key'=$2
           ORDER BY created_at DESC,id DESC LIMIT 1
           FOR SHARE"#,
    )
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)
}

async fn governed_operation_hash_tx(
    tx: &mut Transaction<'_, Postgres>,
    operation: &OutboxOperation,
) -> Result<Option<String>, ClaimPreparationError> {
    sqlx::query_scalar(
        r#"SELECT payload->>'claim_preparation_request_hash'
           FROM governance_events
           WHERE company_id=$1 AND id=$2
           FOR SHARE"#,
    )
    .bind(operation.company_id)
    .bind(operation.receipt_id)
    .fetch_optional(&mut **tx)
    .await
    .map(|value| value.flatten())
    .map_err(ClaimPreparationError::internal)
}

async fn existing_operation_for_key_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    idempotency_key: &str,
) -> Result<Option<OutboxOperation>, ClaimPreparationError> {
    sqlx::query_as::<_, OutboxOperation>(
        r#"SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,
                  request_hash,status,receipt_id,created_by,external_observation,resolution_hash
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND idempotency_key=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)
}

async fn validate_decision_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimPreparationRequest<'_>,
) -> Result<(Option<Uuid>, Option<DateTime<Utc>>), ClaimPreparationError> {
    let Some(decision_id) = request.selection_decision_id else {
        return Ok((None, None));
    };
    let decision = sqlx::query_as::<_, DecisionRow>(
        r#"SELECT task_id,agent_ref,company_agent_id,
                  recommendation->'bead_evidence'->>'bead_id' AS bead_id,
                  created_at
           FROM company_flywheel_selection_decisions
           WHERE company_id=$1 AND id=$2
           FOR SHARE"#,
    )
    .bind(request.company_id)
    .bind(decision_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?
    .ok_or(ClaimPreparationError::NotFound(
        "selection decision not found",
    ))?;
    if decision.task_id != request.task_id {
        return Err(ClaimPreparationError::conflict(
            "selection decision is bound to a different task",
        ));
    }
    if decision.company_agent_id != Some(request.principal_id)
        || decision.agent_ref.as_deref() != Some(request.actor.trim())
    {
        return Err(ClaimPreparationError::Forbidden(
            "selection decision belongs to another principal",
        ));
    }
    if !decision
        .bead_id
        .as_deref()
        .is_some_and(|bead_id| bead_id.trim() == request.bead_id.trim())
    {
        return Err(ClaimPreparationError::conflict(
            "claim Bead does not match selection decision provenance",
        ));
    }
    let handoff = sqlx::query_scalar(
        "SELECT operation_id FROM company_flywheel_claim_handoffs WHERE company_id=$1 AND decision_id=$2",
    )
    .bind(request.company_id)
    .bind(decision_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    Ok((handoff, Some(decision.created_at)))
}

fn operation_matches(operation: &OutboxOperation, request: &ClaimPreparationRequest<'_>) -> bool {
    operation.task_id == request.task_id
        && operation.bead_id == request.bead_id.trim()
        && operation.operation == "claim"
}

async fn exact_active_agent_token_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimPreparationRequest<'_>,
) -> Result<bool, ClaimPreparationError> {
    let principal_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT token.principal_id
           FROM company_principal_tokens token
           JOIN company_agents agent
             ON agent.company_id=token.company_id AND agent.id=token.principal_id
           WHERE token.company_id=$1 AND token.id=$2 AND token.principal_id=$3
             AND token.principal_kind='company_agent' AND token.status='active'
             AND (token.expires_at IS NULL OR token.expires_at>now())
             AND agent.status='active' AND agent.name=$4
           FOR SHARE OF token,agent"#,
    )
    .bind(request.company_id)
    .bind(request.principal_token_id)
    .bind(request.principal_id)
    .bind(request.actor.trim())
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    Ok(principal_id == Some(request.principal_id))
}

/// Prepare a claim outbox operation without consulting selector output.
pub(crate) async fn prepare_claim_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: ClaimPreparationRequest<'_>,
) -> Result<ClaimPreparationOutcome, ClaimPreparationError> {
    let bead_id = request.bead_id.trim();
    let actor = request.actor.trim();
    let key = request.idempotency_key.trim();
    if bead_id.is_empty() || bead_id.len() > 128 {
        return Err(ClaimPreparationError::BadRequest("invalid bead_id"));
    }
    if actor.is_empty() || !valid_idempotency_key(key) {
        return Err(ClaimPreparationError::BadRequest(
            "bounded idempotency_key and actor required",
        ));
    }

    // The task is always the first domain lock. This keeps claim preparation
    // aligned with canonical task admission and Beads evidence recording.
    let task_context: Option<(SqlxJson<Value>, Option<String>, Option<DateTime<Utc>>)> =
        sqlx::query_as(
            r#"SELECT capability_refs,checked_out_by,checked_out_until
           FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE"#,
        )
        .bind(request.company_id)
        .bind(request.task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(ClaimPreparationError::internal)?;
    let Some((capability_refs, checked_out_by, checked_out_until)) = task_context else {
        return Err(ClaimPreparationError::NotFound("task not found"));
    };

    // Serialize the bounded key after the task lock, then honor exact replay
    // even if mutable admission evidence has changed since preparation.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(format!("bead_outbox:{key}"))
        .execute(&mut **tx)
        .await
        .map_err(ClaimPreparationError::internal)?;
    let request_hash = preparation_request_hash(&request);
    if let Some(existing) = existing_operation_for_key_tx(tx, request.company_id, key).await? {
        let governed_hash = governed_operation_hash_tx(tx, &existing).await?;
        if governed_hash.as_deref() != Some(&request_hash) {
            let is_retrofit = request.selection_decision_id.is_some()
                && governed_hash.as_deref()
                    == Some(preparation_request_hash_with_decision(&request, None).as_str());
            if is_retrofit {
                if !exact_active_agent_token_tx(tx, &request).await? {
                    return Err(ClaimPreparationError::Forbidden(
                        "claim preparation requires an active company-agent principal token",
                    ));
                }
                validate_decision_tx(tx, &request).await?;
                return Err(ClaimPreparationError::conflict(
                    "existing direct claim operation cannot acquire selection provenance",
                ));
            }
            return Err(ClaimPreparationError::conflict(
                "idempotency key is not bound to this governed claim request",
            ));
        }
        if !exact_active_agent_token_tx(tx, &request).await? {
            return Err(ClaimPreparationError::Forbidden(
                "claim preparation requires an active company-agent principal token",
            ));
        }
        if !operation_matches(&existing, &request) {
            return Err(ClaimPreparationError::conflict(
                "idempotency key is bound to a different Beads operation",
            ));
        }
        let existing_handoff: Option<Uuid> = if let Some(decision_id) =
            request.selection_decision_id
        {
            sqlx::query_scalar(
                "SELECT operation_id FROM company_flywheel_claim_handoffs WHERE company_id=$1 AND decision_id=$2",
            )
            .bind(request.company_id)
            .bind(decision_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(ClaimPreparationError::internal)?
        } else {
            None
        };
        if let Some(operation_id) = existing_handoff {
            if operation_id != existing.id {
                return Err(ClaimPreparationError::conflict(
                    "selection decision is bound to a different claim handoff",
                ));
            }
        } else if request.selection_decision_id.is_some() {
            // Provenance is created atomically with a genuinely guided claim.
            // Never retrofit a selection decision onto a direct operation.
            return Err(ClaimPreparationError::conflict(
                "existing direct claim operation cannot acquire selection provenance",
            ));
        }
        return Ok(ClaimPreparationOutcome {
            operation: existing,
            created: false,
        });
    }
    if let Some((bound_hash, reason)) =
        existing_refusal_for_key_tx(tx, request.company_id, key).await?
    {
        if bound_hash.as_deref() != Some(&request_hash) {
            return Err(ClaimPreparationError::conflict(
                "idempotency key is bound to a different governed claim request",
            ));
        }
        return Err(ClaimPreparationError::Conflict {
            message: "flywheel claim refused",
            reason,
        });
    }
    let (existing_handoff, decision_created_at) = validate_decision_tx(tx, &request).await?;
    if existing_handoff.is_some() {
        return Err(ClaimPreparationError::conflict(
            "selection decision is bound to a different claim handoff",
        ));
    }

    if checked_out_until.is_some_and(|expires_at| expires_at > Utc::now())
        && checked_out_by.as_deref().map(str::trim) != Some(actor)
    {
        return Err(persist_refusal(tx, &request, "task_checked_out").await?);
    }

    match super::task_admission::check_task_readiness_tx(
        tx,
        request.company_id,
        request.task_id,
        actor,
    )
    .await
    .map_err(ClaimPreparationError::internal)?
    {
        Ok(super::task_admission::TaskAdmissionKind::Fresh) => {}
        Ok(super::task_admission::TaskAdmissionKind::Renewal) => {
            return Err(persist_refusal(tx, &request, "task_not_fresh").await?);
        }
        Err(refusal) => {
            return Err(persist_refusal(tx, &request, refusal.code()).await?);
        }
    }

    // The shared helper is the company-scoped slot mutex for every canonical
    // writer. Task is already locked, preserving task -> policy -> agent.
    let Some(capacity) =
        super::company_capacity::lock_company_capacity_tx(tx, request.company_id, request.task_id)
            .await
            .map_err(ClaimPreparationError::internal)?
    else {
        return Err(persist_refusal(tx, &request, "capacity_policy_missing").await?);
    };
    if !capacity.available() {
        return Err(persist_refusal(tx, &request, "company_capacity_unavailable").await?);
    }
    let daily_budget_cents = capacity.daily_budget_cents;

    let agent = sqlx::query_as::<_, AgentRow>(
        r#"SELECT agent.capabilities,agent.adapter_config,agent.budget_monthly_cents
           FROM company_principal_tokens token
           JOIN company_agents agent
             ON agent.company_id=token.company_id AND agent.id=token.principal_id
           WHERE token.company_id=$1 AND token.id=$2
             AND token.principal_id=$3
             AND token.principal_kind='company_agent' AND token.status='active'
             AND (token.expires_at IS NULL OR token.expires_at>now())
             AND agent.status='active'
             AND agent.name=$4
           FOR SHARE OF token,agent"#,
    )
    .bind(request.company_id)
    .bind(request.principal_token_id)
    .bind(request.principal_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    let Some(agent) = agent else {
        return Err(persist_refusal(tx, &request, "active_agent_required").await?);
    };
    let required = required_skills(&capability_refs.0);
    let available = agent_skills(agent.capabilities.as_deref(), &agent.adapter_config.0);
    if !required.is_subset(&available) {
        return Err(persist_refusal(tx, &request, "required_skill_unavailable").await?);
    }

    let linked: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM bead_task_correlations
           WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND phase='linked')"#,
    )
    .bind(request.company_id)
    .bind(bead_id)
    .bind(request.task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    if !linked {
        return Err(persist_refusal(tx, &request, "bead_task_not_linked").await?);
    }

    // This is intentionally identical to record_bead_evidence's advisory key.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(bead_id)
        .execute(&mut **tx)
        .await
        .map_err(ClaimPreparationError::internal)?;
    let evidence: Option<(DateTime<Utc>, DateTime<Utc>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT captured_at,expires_at,gate_summary
           FROM company_flywheel_bead_evidence
           WHERE company_id=$1 AND task_id=$2 AND bead_id=$3
           ORDER BY captured_at DESC,id DESC LIMIT 1
           FOR SHARE"#,
    )
    .bind(request.company_id)
    .bind(request.task_id)
    .bind(bead_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    let Some((captured_at, expires_at, gates)) = evidence else {
        return Err(persist_refusal(tx, &request, "beads_evidence_missing").await?);
    };
    if expires_at <= Utc::now()
        || gates.0.get("all_required_passed").and_then(Value::as_bool) != Some(true)
        || gates.0.get("critical").and_then(Value::as_i64) != Some(0)
    {
        let reason = if decision_created_at.is_some_and(|created_at| captured_at > created_at) {
            "beads_evidence_superseded"
        } else {
            "beads_evidence_not_current"
        };
        return Err(persist_refusal(tx, &request, reason).await?);
    }

    // Claim offers carry no monetary estimate, so they cannot reserve spend.
    // These are current-spend gates under the policy mutex; trusted execution
    // must recheck budget before incurring downstream cost.
    let daily_spend_cents: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(round(sum(amount)*100),0)::bigint FROM spend_events
           WHERE company_id=$1 AND created_at >= date_trunc('day',now())"#,
    )
    .bind(request.company_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    if daily_budget_cents.is_some_and(|limit| daily_spend_cents >= limit) {
        return Err(persist_refusal(tx, &request, "company_daily_budget_exhausted").await?);
    }

    let agent_spend_cents: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(round(sum(amount)*100),0)::bigint FROM spend_events
           WHERE company_id=$1 AND lower(agent_ref)=lower($2) AND created_at >= date_trunc('month',now())"#,
    )
    .bind(request.company_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    if agent
        .budget_monthly_cents
        .is_some_and(|limit| limit > 0 && agent_spend_cents >= i64::from(limit))
    {
        return Err(persist_refusal(tx, &request, "agent_monthly_budget_exhausted").await?);
    }

    let (operation, created) = super::bead_outbox::prepare_claim_tx(
        tx,
        PrepareRequest {
            company_id: request.company_id,
            bead_id,
            task_id: request.task_id,
            run_id: None,
            operation: Operation::Claim,
            idempotency_key: key,
            actor,
        },
        &request_hash,
    )
    .await
    .map_err(ClaimPreparationError::Internal)?;
    if let Some(decision_id) = request.selection_decision_id {
        sqlx::query(
            "INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) VALUES($1,$2,$3)",
        )
        .bind(decision_id)
        .bind(request.company_id)
        .bind(operation.id)
        .execute(&mut **tx)
        .await
        .map_err(ClaimPreparationError::internal)?;
    }
    Ok(ClaimPreparationOutcome { operation, created })
}
