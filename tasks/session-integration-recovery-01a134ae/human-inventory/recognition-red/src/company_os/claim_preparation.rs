//! Selector-neutral preparation of governed Beads claim intents.
//!
//! Selection decisions are optional advisory provenance. Claim legality is
//! derived exclusively from current Company OS task, identity, capability,
//! Beads evidence, policy, capacity, and budget state in this transaction.

mod eligibility;

use eligibility::evaluate_claim_eligibility_after_task_lock_tx;
pub(crate) use eligibility::evaluate_claim_eligibility_tx;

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
    pub principal_token: Option<&'a str>,
    pub selection_decision_id: Option<Uuid>,
    pub not_after: Option<DateTime<Utc>>,
}

/// Identity and work scope required to evaluate whether a governed external
/// claim is legal now. Unlike [`ClaimPreparationRequest`], this carries no
/// idempotency key because evaluation never records a refusal or creates an
/// outbox effect.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClaimEligibilityRequest<'a> {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub bead_id: &'a str,
    pub actor: &'a str,
    pub principal_token_id: Uuid,
    pub principal_id: Uuid,
    pub selection_decision_id: Option<Uuid>,
}

impl<'a> From<&ClaimPreparationRequest<'a>> for ClaimEligibilityRequest<'a> {
    fn from(request: &ClaimPreparationRequest<'a>) -> Self {
        Self {
            company_id: request.company_id,
            task_id: request.task_id,
            bead_id: request.bead_id,
            actor: request.actor,
            principal_token_id: request.principal_token_id,
            principal_id: request.principal_id,
            selection_decision_id: request.selection_decision_id,
        }
    }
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

    fn eligibility_refusal(reason: &'static str) -> Self {
        Self::Conflict {
            message: "flywheel claim refused",
            reason: Some(reason.to_string()),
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

struct ClaimTaskContext {
    capability_refs: SqlxJson<Value>,
    checked_out_by: Option<String>,
    checked_out_until: Option<DateTime<Utc>>,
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
    // Mirror `capability_integrity::required_capability_refs` exactly: kind
    // defaults to "skill" and is matched case-insensitively, and a role of
    // optional/advisory/related is not required of the agent. Otherwise this
    // gate and the capability-integrity gate disagree on the same
    // `capability_refs` input.
    let values = value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|reference| {
            let kind = reference
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("skill")
                .trim()
                .to_ascii_lowercase();
            if kind != "skill" {
                return false;
            }
            let role = reference
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("required")
                .trim()
                .to_ascii_lowercase();
            !matches!(role.as_str(), "optional" | "advisory" | "related")
        })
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

/// Append the reason-coded refusal receipt. Every claim refusal must land
/// here regardless of which error shape it surfaces as
/// (hsm-refusal-receipts-g3ki: no silent zeros).
async fn append_refusal_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimPreparationRequest<'_>,
    reason: &str,
) -> Result<(), ClaimPreparationError> {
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
    Ok(())
}

async fn persist_refusal(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimPreparationRequest<'_>,
    reason: &str,
) -> Result<ClaimPreparationError, ClaimPreparationError> {
    append_refusal_event_tx(tx, request, reason).await?;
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
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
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
           WHERE company_id=$1 AND id=$2"#,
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
           WHERE company_id=$1 AND idempotency_key=$2"#,
    )
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)
}

async fn validate_decision_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimEligibilityRequest<'_>,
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
    if decision
        .bead_id
        .as_deref()
        .is_none_or(|bead_id| bead_id.trim() != request.bead_id.trim())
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
    request: &ClaimEligibilityRequest<'_>,
) -> Result<bool, ClaimPreparationError> {
    // Through a SECURITY DEFINER routine because the row lock this needs
    // (`FOR SHARE`) requires UPDATE privilege, which hsm-7pr8 slice 2 revoked
    // from the runtime role. The lock is transaction-scoped and the routine
    // runs inside this transaction, so it still pins the token and agent rows
    // for the rest of the claim — dropping it would open a TOCTOU window
    // between eligibility and the claim being written.
    let principal_id: Option<Uuid> =
        sqlx::query_scalar("SELECT principal_id FROM company_claim_principal_lock($1,$2,$3,$4)")
            .bind(request.company_id)
            .bind(request.principal_token_id)
            .bind(request.principal_id)
            .bind(request.actor.trim())
            .fetch_optional(&mut **tx)
            .await
            .map_err(ClaimPreparationError::internal)?;
    Ok(principal_id == Some(request.principal_id))
}

async fn lock_claim_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<ClaimTaskContext, ClaimPreparationError> {
    // This must remain the first domain row lock in both evaluation and
    // preparation. The canonical admission scope globally orders the current
    // task and both predecessor representations before policy, identity, and
    // external-evidence locks.
    if !super::task_admission::lock_task_admission_scope_tx(tx, company_id, task_id)
        .await
        .map_err(ClaimPreparationError::internal)?
    {
        return Err(ClaimPreparationError::NotFound("task not found"));
    }
    let task_context: Option<(SqlxJson<Value>, Option<String>, Option<DateTime<Utc>>)> =
        sqlx::query_as(
            r#"SELECT capability_refs,checked_out_by,checked_out_until
               FROM tasks WHERE company_id=$1 AND id=$2"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(ClaimPreparationError::internal)?;
    let Some((capability_refs, checked_out_by, checked_out_until)) = task_context else {
        return Err(ClaimPreparationError::NotFound("task not found"));
    };
    Ok(ClaimTaskContext {
        capability_refs,
        checked_out_by,
        checked_out_until,
    })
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

    let eligibility_request = ClaimEligibilityRequest::from(&request);

    // The task is always the first domain lock. This keeps claim preparation
    // aligned with canonical task admission and Beads evidence recording.
    let task = lock_claim_task_tx(tx, request.company_id, request.task_id).await?;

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
                if !exact_active_agent_token_tx(tx, &eligibility_request).await? {
                    return Err(ClaimPreparationError::Forbidden(
                        "claim preparation requires an active company-agent principal token",
                    ));
                }
                validate_decision_tx(tx, &eligibility_request).await?;
                return Err(ClaimPreparationError::conflict(
                    "existing direct claim operation cannot acquire selection provenance",
                ));
            }
            return Err(ClaimPreparationError::conflict(
                "idempotency key is not bound to this governed claim request",
            ));
        }
        if !exact_active_agent_token_tx(tx, &eligibility_request).await? {
            append_refusal_event_tx(tx, &request, "principal_token_inactive").await?;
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
    if let Err(error) =
        evaluate_claim_eligibility_after_task_lock_tx(tx, &eligibility_request, task).await
    {
        match error {
            ClaimPreparationError::Conflict {
                reason: Some(reason),
                ..
            } => return Err(persist_refusal(tx, &request, &reason).await?),
            other => return Err(other),
        }
    }

    // Re-attest wall-clock-bounded authority after every admission wait and
    // gate, immediately before the external-effect intent is created.
    if !exact_active_agent_token_tx(tx, &eligibility_request).await? {
        append_refusal_event_tx(tx, &request, "principal_token_inactive").await?;
        return Err(ClaimPreparationError::Forbidden(
            "claim preparation requires an active company-agent principal token",
        ));
    }
    if request
        .not_after
        .is_some_and(|not_after| Utc::now() >= not_after)
    {
        return Err(persist_refusal(tx, &request, "claim_offer_expired").await?);
    }

    let (operation, created) = match super::bead_outbox::prepare_claim_tx(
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
        request.not_after,
    )
    .await
    {
        Ok(result) => result,
        // Same reason as the pre-check above (line ~540): every claim
        // refusal must persist its refusal receipt, including this race
        // where the offer expired between the pre-check and the outbox
        // insert.
        Err(message) if message == "claim_offer_expired" => {
            return Err(persist_refusal(tx, &request, "claim_offer_expired").await?);
        }
        Err(message) => return Err(ClaimPreparationError::Internal(message)),
    };
    if let Some(decision_id) = request.selection_decision_id {
        let principal_token = request
            .principal_token
            .ok_or(ClaimPreparationError::Forbidden(
                "guided claim preparation requires the authenticated principal token",
            ))?;
        sqlx::query(r#"SELECT company_bind_flywheel_claim_handoff($1,$2,$3,$4,$5,$6)"#)
            .bind(decision_id)
            .bind(request.company_id)
            .bind(operation.id)
            .bind(request.actor)
            .bind(principal_token)
            .bind(request.principal_token_id)
            .execute(&mut **tx)
            .await
            .map_err(ClaimPreparationError::internal)?;
    }
    Ok(ClaimPreparationOutcome { operation, created })
}
