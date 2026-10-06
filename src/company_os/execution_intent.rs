//! Canonical, server-sealed execution intent normalization.
//!
//! Wire payloads are proposals. Transport authentication supplies the tenant
//! and principal attestation, then this module compiles both into one stable
//! semantic identity before handler-owned admission. Normalization never
//! authorizes an operation, acquires a lease, changes lifecycle state, or
//! starts an effect.

use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::fmt;
use uuid::Uuid;

pub(crate) const EXECUTION_INTENT_SCHEMA_V1: &str = "hsm.company_os.execution_intent.v1";
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;
const MAX_MACHINE_CODE_BYTES: usize = 128;
const MAX_PRINCIPAL_BYTES: usize = 256;
const MAX_EXTERNAL_REFERENCE_BYTES: usize = 1_024;
const MAX_PAYLOAD_BYTES: usize = 256 * 1_024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EffectClass {
    #[cfg_attr(not(test), allow(dead_code))]
    ReadOnly,
    Mutation,
    Execution,
    #[cfg_attr(not(test), allow(dead_code))]
    ExternalEffect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TargetRequirement {
    #[cfg_attr(not(test), allow(dead_code))]
    Company,
    Work,
    #[cfg_attr(not(test), allow(dead_code))]
    Run,
    CompanyOrExternal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BudgetPolicy {
    NoSpend,
    #[cfg_attr(not(test), allow(dead_code))]
    GovernedDefault,
    Narrowable,
}

/// Server-owned operation declaration. Callers select a reviewed constant;
/// clients cannot invent scopes, effect classes, or budget semantics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OperationSpec {
    pub key: &'static str,
    pub authority_scope: &'static str,
    pub effect: EffectClass,
    pub target: TargetRequirement,
    pub budget: BudgetPolicy,
    pub requires_idempotency: bool,
}

pub(crate) const EXECUTE_WORKER_OPERATION: OperationSpec = OperationSpec {
    key: "execute_worker",
    authority_scope: "company_os:tasks",
    effect: EffectClass::Execution,
    target: TargetRequirement::Work,
    budget: BudgetPolicy::Narrowable,
    requires_idempotency: true,
};

/// An inbound connector message (Slack, Discord, email) admitted through the
/// gateway. It mutates company state (creates or extends a thread and task)
/// and spends nothing itself; the run it may trigger has its own intent.
pub(crate) const GATEWAY_INBOUND_OPERATION: OperationSpec = OperationSpec {
    key: "gateway_inbound",
    authority_scope: "company_os:tasks",
    effect: EffectClass::Mutation,
    target: TargetRequirement::CompanyOrExternal,
    budget: BudgetPolicy::NoSpend,
    requires_idempotency: true,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum IntentTarget {
    #[cfg_attr(not(test), allow(dead_code))]
    Company,
    Work {
        work_id: Uuid,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    Run {
        work_id: Uuid,
        run_id: Uuid,
    },
    External {
        namespace: String,
        stable_id: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum EntryOrigin {
    HttpMutation,
    Gateway {
        connector_ref: String,
    },
    Scheduler {
        scheduler_ref: String,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    Native {
        caller_ref: String,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    Branch {
        parent_run_id: Uuid,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    Subagent {
        parent_run_id: Uuid,
        grant_ref: String,
    },
}

/// Authenticated server evidence. It is deliberately not deserializable and
/// has no fieldwise constructor outside this module.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AttestedEntry {
    company_id: Uuid,
    principal: String,
    principal_subject_ref: String,
    principal_token_ref: Option<String>,
    scopes: Vec<String>,
    on_behalf_of: Option<String>,
    delegation_ref: Option<String>,
    origin: EntryOrigin,
}

impl AttestedEntry {
    pub(crate) fn http(
        company_id: Uuid,
        principal: impl Into<String>,
        principal_subject_ref: impl Into<String>,
        principal_token_ref: Option<String>,
        scopes: Vec<String>,
        on_behalf_of: Option<String>,
        delegation_ref: Option<String>,
    ) -> Self {
        Self {
            company_id,
            principal: principal.into(),
            principal_subject_ref: principal_subject_ref.into(),
            principal_token_ref,
            scopes,
            on_behalf_of,
            delegation_ref,
            origin: EntryOrigin::HttpMutation,
        }
    }

    pub(crate) fn server(
        company_id: Uuid,
        principal: impl Into<String>,
        origin: EntryOrigin,
    ) -> Self {
        // Origin refs can each use the full external-reference budget, so a
        // Debug rendering can exceed the limit and truncating it would make
        // distinct long origins collide. Keep a bounded, deterministic
        // subject reference without losing origin identity.
        let origin_ref = format!("{origin:?}");
        let principal_subject_ref = format!("server:{}", sha256(origin_ref.as_bytes()));
        Self {
            company_id,
            principal: principal.into(),
            principal_subject_ref,
            principal_token_ref: None,
            scopes: Vec::new(),
            on_behalf_of: None,
            delegation_ref: None,
            origin,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum BudgetRequest {
    NoSpend,
    GovernedDefault,
    #[cfg_attr(not(test), allow(dead_code))]
    AtMost {
        #[serde(skip_serializing_if = "Option::is_none")]
        spend_cents: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tool_calls: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        wall_clock_ms: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct CorrelationHints {
    pub causation_id: Option<Uuid>,
    pub correlation_id: Option<Uuid>,
}

pub(crate) struct IntentProposal<'a, P> {
    pub operation: &'static OperationSpec,
    pub target: IntentTarget,
    pub idempotency_key: Option<&'a str>,
    pub correlation: CorrelationHints,
    /// Compatibility-only attribution claim. It may agree with the attested
    /// principal or use the neutral `operator` sentinel, but cannot override
    /// transport evidence.
    pub actor_claim: Option<&'a str>,
    pub budget: BudgetRequest,
    pub payload: &'a P,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RequestLineage {
    causation_id: Uuid,
    correlation_id: Uuid,
    idempotency_key: String,
}

impl RequestLineage {
    pub(crate) fn new(
        causation_id: Uuid,
        correlation_id: Uuid,
        idempotency_key: impl Into<String>,
    ) -> Self {
        Self {
            causation_id,
            correlation_id,
            idempotency_key: idempotency_key.into(),
        }
    }

    pub(crate) fn causation_id(&self) -> Uuid {
        self.causation_id
    }

    pub(crate) fn correlation_id(&self) -> Uuid {
        self.correlation_id
    }

    pub(crate) fn idempotency_key(&self) -> &str {
        &self.idempotency_key
    }

    pub(crate) fn redacted_projection(&self) -> Value {
        json!({
            "causation_id": self.causation_id,
            "correlation_id": self.correlation_id,
            "idempotency_key_digest": sha256(self.idempotency_key.as_bytes()),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AuthorityRequirement {
    principal: String,
    principal_subject_ref: String,
    principal_token_ref: Option<String>,
    scopes: Vec<String>,
    on_behalf_of: Option<String>,
    delegation_ref: Option<String>,
    authority_scope: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NormalizedExecutionIntent {
    schema: &'static str,
    intent_id: String,
    company_id: Uuid,
    operation: &'static str,
    effect: EffectClass,
    target: IntentTarget,
    origin: EntryOrigin,
    authority: AuthorityRequirement,
    budget: BudgetRequest,
    lineage: RequestLineage,
    payload_digest: String,
    request_fingerprint: String,
}

impl NormalizedExecutionIntent {
    pub(crate) fn intent_id(&self) -> &str {
        &self.intent_id
    }

    pub(crate) fn company_id(&self) -> Uuid {
        self.company_id
    }

    pub(crate) fn operation(&self) -> &str {
        self.operation
    }

    pub(crate) fn target(&self) -> &IntentTarget {
        &self.target
    }

    pub(crate) fn lineage(&self) -> &RequestLineage {
        &self.lineage
    }

    pub(crate) fn payload_digest(&self) -> &str {
        &self.payload_digest
    }

    pub(crate) fn request_fingerprint(&self) -> &str {
        &self.request_fingerprint
    }

    /// Stable portion suitable for frozen execution snapshots and replay
    /// comparison. Request-local causation/correlation UUIDs deliberately stay
    /// out of this projection so an otherwise exact retry cannot perturb the
    /// post-admission execution envelope.
    pub(crate) fn stable_projection(&self) -> Value {
        json!({
            "schema": self.schema,
            "intent_id": self.intent_id,
            "company_id": self.company_id(),
            "operation": self.operation(),
            "effect": self.effect,
            "target": self.target(),
            "origin": self.origin,
            "authority": {
                "principal_subject_ref": self.authority.principal_subject_ref,
                "delegation_ref": self.authority.delegation_ref,
                "required_scope": self.authority.authority_scope,
                "admitted": false,
            },
            "budget": self.budget,
            "idempotency_key_digest": sha256(self.lineage.idempotency_key.as_bytes()),
            "payload_digest": self.payload_digest(),
            "request_fingerprint": self.request_fingerprint,
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn replay_relation(&self, other: &Self) -> ReplayRelation {
        if self.intent_id != other.intent_id {
            ReplayRelation::Unrelated
        } else if self.request_fingerprint == other.request_fingerprint {
            ReplayRelation::Exact
        } else {
            ReplayRelation::Conflict
        }
    }

    /// Redaction-safe evidence projection. The payload, token material, and
    /// caller-provided secrets are represented only by digests or references.
    pub(crate) fn receipt_projection(&self) -> Value {
        json!({
            "schema": self.schema,
            "intent_id": self.intent_id,
            "company_id": self.company_id,
            "operation": self.operation,
            "effect": self.effect,
            "target": self.target,
            "origin": self.origin,
            "authority": {
                "principal": self.authority.principal,
                "principal_subject_ref": self.authority.principal_subject_ref,
                "principal_token_ref": self.authority.principal_token_ref,
                "scopes": self.authority.scopes,
                "on_behalf_of": self.authority.on_behalf_of,
                "delegation_ref": self.authority.delegation_ref,
                "required_scope": self.authority.authority_scope,
                "admitted": false,
            },
            "budget": self.budget,
            "lineage": self.lineage.redacted_projection(),
            "payload_digest": self.payload_digest,
            "request_fingerprint": self.request_fingerprint,
        })
    }

    pub(crate) fn refusal_projection(&self) -> Value {
        let mut projection = self.lineage.redacted_projection();
        projection["intent_id"] = json!(self.intent_id);
        projection["request_fingerprint"] = json!(self.request_fingerprint);
        projection
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayRelation {
    Exact,
    Conflict,
    Unrelated,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NormalizeError {
    InvalidAttestation,
    InvalidOperation,
    InvalidTarget,
    MissingIdempotency,
    InvalidIdempotency,
    ActorClaimMismatch,
    InvalidBudget,
    PayloadTooLarge,
    PayloadSerializationFailed,
}

impl NormalizeError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidAttestation => "execution_intent_invalid_attestation",
            Self::InvalidOperation => "execution_intent_invalid_operation",
            Self::InvalidTarget => "execution_intent_invalid_target",
            Self::MissingIdempotency => "execution_intent_stable_idempotency_required",
            Self::InvalidIdempotency => "execution_intent_invalid_idempotency_key",
            Self::ActorClaimMismatch => "execution_intent_actor_claim_mismatch",
            Self::InvalidBudget => "execution_intent_invalid_budget_requirement",
            Self::PayloadTooLarge => "execution_intent_payload_too_large",
            Self::PayloadSerializationFailed => "execution_intent_canonicalization_failed",
        }
    }
}

impl fmt::Display for NormalizeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

/// The deep normalization module. Postgres admission remains downstream; this
/// pure step is deterministic apart from server-minted lineage UUIDs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ExecutionIntents;

impl ExecutionIntents {
    pub(crate) fn normalize<P: Serialize>(
        &self,
        attested: AttestedEntry,
        proposal: IntentProposal<'_, P>,
    ) -> Result<NormalizedExecutionIntent, NormalizeError> {
        validate_attestation(&attested)?;
        validate_operation(proposal.operation)?;
        validate_target(proposal.operation.target, &proposal.target)?;
        validate_actor_claim(&attested.principal, proposal.actor_claim)?;
        validate_budget(proposal.operation.budget, &proposal.budget)?;

        let idempotency_key = normalize_idempotency(
            proposal.idempotency_key,
            proposal.operation.requires_idempotency,
        )?;
        let payload = serde_json::to_value(proposal.payload)
            .map_err(|_| NormalizeError::PayloadSerializationFailed)?;
        let payload = canonicalize(payload);
        let payload_bytes =
            serde_json::to_vec(&payload).map_err(|_| NormalizeError::PayloadSerializationFailed)?;
        if payload_bytes.len() > MAX_PAYLOAD_BYTES {
            return Err(NormalizeError::PayloadTooLarge);
        }
        let payload_digest = sha256(&payload_bytes);

        let mut scopes = attested.scopes;
        scopes.sort();
        scopes.dedup();
        let authority = AuthorityRequirement {
            principal: attested.principal,
            principal_subject_ref: attested.principal_subject_ref,
            principal_token_ref: attested.principal_token_ref,
            scopes,
            on_behalf_of: attested.on_behalf_of,
            delegation_ref: attested.delegation_ref,
            authority_scope: proposal.operation.authority_scope,
        };
        let lineage = RequestLineage::new(
            proposal
                .correlation
                .causation_id
                .unwrap_or_else(Uuid::new_v4),
            proposal
                .correlation
                .correlation_id
                .unwrap_or_else(Uuid::new_v4),
            idempotency_key,
        );
        let intent_id = sha256(
            format!(
                "{}\0{}\0{}",
                attested.company_id, proposal.operation.key, lineage.idempotency_key
            )
            .as_bytes(),
        );
        let fingerprint = canonicalize(json!({
            "schema": EXECUTION_INTENT_SCHEMA_V1,
            "company_id": attested.company_id,
            "principal_subject_ref": authority.principal_subject_ref,
            "delegation_ref": authority.delegation_ref,
            "operation": proposal.operation.key,
            "authority_scope": proposal.operation.authority_scope,
            "effect": proposal.operation.effect,
            "target": proposal.target,
            "budget": proposal.budget,
            "payload_digest": payload_digest,
        }));
        let fingerprint_bytes = serde_json::to_vec(&fingerprint)
            .map_err(|_| NormalizeError::PayloadSerializationFailed)?;

        Ok(NormalizedExecutionIntent {
            schema: EXECUTION_INTENT_SCHEMA_V1,
            intent_id,
            company_id: attested.company_id,
            operation: proposal.operation.key,
            effect: proposal.operation.effect,
            target: proposal.target,
            origin: attested.origin,
            authority,
            budget: proposal.budget,
            lineage,
            payload_digest,
            request_fingerprint: sha256(&fingerprint_bytes),
        })
    }
}

fn validate_attestation(attested: &AttestedEntry) -> Result<(), NormalizeError> {
    if attested.company_id.is_nil()
        || !bounded_identity(&attested.principal, MAX_PRINCIPAL_BYTES)
        || !bounded_identity(
            &attested.principal_subject_ref,
            MAX_EXTERNAL_REFERENCE_BYTES,
        )
        || attested
            .principal_token_ref
            .as_deref()
            .is_some_and(|value| !bounded_identity(value, MAX_PRINCIPAL_BYTES))
        || attested
            .delegation_ref
            .as_deref()
            .is_some_and(|value| !bounded_identity(value, MAX_EXTERNAL_REFERENCE_BYTES))
        || attested
            .on_behalf_of
            .as_deref()
            .is_some_and(|value| !bounded_identity(value, MAX_PRINCIPAL_BYTES))
        || attested
            .scopes
            .iter()
            .any(|scope| !valid_machine_code(scope))
        || !valid_origin(&attested.origin)
    {
        return Err(NormalizeError::InvalidAttestation);
    }
    Ok(())
}

fn validate_operation(operation: &OperationSpec) -> Result<(), NormalizeError> {
    if !valid_machine_code(operation.key) || !valid_machine_code(operation.authority_scope) {
        return Err(NormalizeError::InvalidOperation);
    }
    Ok(())
}

fn validate_target(
    requirement: TargetRequirement,
    target: &IntentTarget,
) -> Result<(), NormalizeError> {
    let shape_matches = matches!(
        (requirement, target),
        (TargetRequirement::Company, IntentTarget::Company)
            | (TargetRequirement::Work, IntentTarget::Work { .. })
            | (TargetRequirement::Run, IntentTarget::Run { .. })
            | (TargetRequirement::CompanyOrExternal, IntentTarget::Company)
            | (
                TargetRequirement::CompanyOrExternal,
                IntentTarget::External { .. }
            )
    );
    let identity_valid = match target {
        IntentTarget::Company => true,
        IntentTarget::Work { work_id } => !work_id.is_nil(),
        IntentTarget::Run { work_id, run_id } => !work_id.is_nil() && !run_id.is_nil(),
        IntentTarget::External {
            namespace,
            stable_id,
        } => valid_machine_code(namespace) && bounded_text(stable_id, MAX_EXTERNAL_REFERENCE_BYTES),
    };
    if !shape_matches || !identity_valid {
        return Err(NormalizeError::InvalidTarget);
    }
    Ok(())
}

fn validate_actor_claim(principal: &str, claim: Option<&str>) -> Result<(), NormalizeError> {
    let Some(claim) = claim.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    if claim != "operator" && claim != principal {
        return Err(NormalizeError::ActorClaimMismatch);
    }
    Ok(())
}

fn validate_budget(policy: BudgetPolicy, budget: &BudgetRequest) -> Result<(), NormalizeError> {
    let valid = match (policy, budget) {
        (BudgetPolicy::NoSpend, BudgetRequest::NoSpend) => true,
        (BudgetPolicy::GovernedDefault, BudgetRequest::GovernedDefault) => true,
        (BudgetPolicy::Narrowable, BudgetRequest::GovernedDefault) => true,
        (
            BudgetPolicy::Narrowable,
            BudgetRequest::AtMost {
                spend_cents,
                model_tokens,
                tool_calls,
                wall_clock_ms,
            },
        ) => {
            let values = [
                *spend_cents,
                *model_tokens,
                tool_calls.map(u64::from),
                *wall_clock_ms,
            ];
            values.iter().any(Option::is_some) && values.iter().flatten().all(|value| *value > 0)
        }
        _ => false,
    };
    if !valid {
        return Err(NormalizeError::InvalidBudget);
    }
    Ok(())
}

fn normalize_idempotency(value: Option<&str>, required: bool) -> Result<String, NormalizeError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return if required {
            Err(NormalizeError::MissingIdempotency)
        } else {
            // Non-idempotent operations must never share an idempotency key:
            // `intent_id` hashes `company_id + operation.key + idempotency_key`,
            // so a fixed empty string here would collide every distinct
            // non-idempotent call for the same company/operation into one
            // intent instead of leaving each call independent. Mint a
            // per-call unique value rather than reusing a constant sentinel.
            Ok(format!("auto:{}", Uuid::new_v4()))
        };
    };
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(NormalizeError::InvalidIdempotency);
    }
    Ok(value.to_string())
}

fn valid_origin(origin: &EntryOrigin) -> bool {
    match origin {
        EntryOrigin::HttpMutation => true,
        EntryOrigin::Gateway { connector_ref } => {
            bounded_text(connector_ref, MAX_EXTERNAL_REFERENCE_BYTES)
        }
        EntryOrigin::Scheduler { scheduler_ref } => {
            bounded_text(scheduler_ref, MAX_EXTERNAL_REFERENCE_BYTES)
        }
        EntryOrigin::Native { caller_ref } => {
            bounded_text(caller_ref, MAX_EXTERNAL_REFERENCE_BYTES)
        }
        EntryOrigin::Branch { parent_run_id } => !parent_run_id.is_nil(),
        EntryOrigin::Subagent {
            parent_run_id,
            grant_ref,
        } => !parent_run_id.is_nil() && bounded_text(grant_ref, MAX_EXTERNAL_REFERENCE_BYTES),
    }
}

fn bounded_identity(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

fn bounded_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

fn valid_machine_code(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MACHINE_CODE_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
}

fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries = map.into_iter().collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, canonicalize(value)))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize).collect()),
        other => other,
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Validate the bounded stable projection after it has crossed a persistence
/// boundary. This is intentionally shape-focused: authorization is always
/// re-evaluated by the live handler and never inferred from this receipt.
pub(crate) fn stable_projection_valid(value: &Value) -> bool {
    let valid_digest = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .is_some_and(|digest| {
                digest.len() == "sha256:".len() + 64
                    && digest.starts_with("sha256:")
                    && digest["sha256:".len()..]
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit())
            })
    };
    value.get("schema").and_then(Value::as_str) == Some(EXECUTION_INTENT_SCHEMA_V1)
        && value
            .get("company_id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .is_some_and(|id| !id.is_nil())
        && value
            .get("operation")
            .and_then(Value::as_str)
            .is_some_and(valid_machine_code)
        && value
            .pointer("/authority/admitted")
            .and_then(Value::as_bool)
            == Some(false)
        && valid_digest("intent_id")
        && valid_digest("idempotency_key_digest")
        && valid_digest("payload_digest")
        && valid_digest("request_fingerprint")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company_id() -> Uuid {
        Uuid::from_u128(1)
    }

    fn work_id() -> Uuid {
        Uuid::from_u128(2)
    }

    fn attested() -> AttestedEntry {
        AttestedEntry::http(
            company_id(),
            "worker-a",
            "company_agent:00000000-0000-0000-0000-00000000000a",
            Some("principal-token-7".into()),
            vec!["company_os:tools".into(), "company_os:tasks".into()],
            None,
            None,
        )
    }

    fn proposal<'a>(payload: &'a Value, key: Option<&'a str>) -> IntentProposal<'a, Value> {
        IntentProposal {
            operation: &EXECUTE_WORKER_OPERATION,
            target: IntentTarget::Work { work_id: work_id() },
            idempotency_key: key,
            correlation: CorrelationHints::default(),
            actor_claim: Some("operator"),
            budget: BudgetRequest::GovernedDefault,
            payload,
        }
    }

    #[test]
    fn same_semantic_retry_has_stable_identity_and_fingerprint() {
        let compiler = ExecutionIntents;
        let payload = json!({"prompt":"inspect","options":{"b":2,"a":1}});

        let first = compiler
            .normalize(attested(), proposal(&payload, Some("exec-1")))
            .unwrap();
        let second = compiler
            .normalize(attested(), proposal(&payload, Some("exec-1")))
            .unwrap();

        assert_eq!(first.intent_id(), second.intent_id());
        assert_eq!(first.request_fingerprint(), second.request_fingerprint());
        assert_eq!(first.replay_relation(&second), ReplayRelation::Exact);
        assert_ne!(
            first.lineage().correlation_id(),
            second.lineage().correlation_id(),
            "server-minted correlation is request-local until durable replay restores it"
        );
        assert_eq!(
            first.stable_projection(),
            second.stable_projection(),
            "request-local lineage must not perturb a frozen execution snapshot"
        );
        assert!(first.stable_projection().get("correlation_id").is_none());
        assert!(stable_projection_valid(&first.stable_projection()));
    }

    #[test]
    fn same_key_with_changed_payload_is_an_exact_replay_conflict() {
        let compiler = ExecutionIntents;
        let first_payload = json!({"prompt":"inspect"});
        let changed_payload = json!({"prompt":"mutate"});
        let first = compiler
            .normalize(attested(), proposal(&first_payload, Some("exec-1")))
            .unwrap();
        let changed = compiler
            .normalize(attested(), proposal(&changed_payload, Some("exec-1")))
            .unwrap();

        assert_eq!(first.intent_id(), changed.intent_id());
        assert_ne!(first.request_fingerprint(), changed.request_fingerprint());
        assert_eq!(first.replay_relation(&changed), ReplayRelation::Conflict);
    }

    #[test]
    fn credential_rotation_does_not_change_semantic_replay_identity() {
        let payload = json!({"prompt":"inspect"});
        let first = ExecutionIntents
            .normalize(attested(), proposal(&payload, Some("exec-rotation")))
            .unwrap();
        let rotated = ExecutionIntents
            .normalize(
                AttestedEntry::http(
                    company_id(),
                    "worker-a",
                    "company_agent:00000000-0000-0000-0000-00000000000a",
                    Some("principal-token-8".into()),
                    vec!["company_os:tasks".into()],
                    None,
                    None,
                ),
                proposal(&payload, Some("exec-rotation")),
            )
            .unwrap();

        assert_eq!(first.replay_relation(&rotated), ReplayRelation::Exact);
        assert_eq!(first.stable_projection(), rotated.stable_projection());
        assert_ne!(first.receipt_projection(), rotated.receipt_projection());
    }

    #[test]
    fn immutable_subject_identity_survives_rename_and_rejects_name_reuse() {
        let payload = json!({"prompt":"inspect"});
        let first = ExecutionIntents
            .normalize(attested(), proposal(&payload, Some("exec-subject")))
            .unwrap();
        let renamed = ExecutionIntents
            .normalize(
                AttestedEntry::http(
                    company_id(),
                    "worker-renamed",
                    "company_agent:00000000-0000-0000-0000-00000000000a",
                    Some("principal-token-8".into()),
                    vec!["company_os:tasks".into()],
                    None,
                    None,
                ),
                proposal(&payload, Some("exec-subject")),
            )
            .unwrap();
        let replacement = ExecutionIntents
            .normalize(
                AttestedEntry::http(
                    company_id(),
                    "worker-a",
                    "company_agent:00000000-0000-0000-0000-00000000000b",
                    Some("principal-token-9".into()),
                    vec!["company_os:tasks".into()],
                    None,
                    None,
                ),
                proposal(&payload, Some("exec-subject")),
            )
            .unwrap();

        assert_eq!(first.replay_relation(&renamed), ReplayRelation::Exact);
        assert_eq!(first.stable_projection(), renamed.stable_projection());
        assert_eq!(
            first.replay_relation(&replacement),
            ReplayRelation::Conflict
        );
    }

    #[test]
    fn mutating_intent_requires_a_caller_stable_idempotency_key() {
        let error = ExecutionIntents
            .normalize(attested(), proposal(&json!({"prompt":"inspect"}), None))
            .unwrap_err();
        assert_eq!(error, NormalizeError::MissingIdempotency);
        assert_eq!(error.code(), "execution_intent_stable_idempotency_required");
    }

    #[test]
    fn client_actor_claim_cannot_override_transport_attestation() {
        let payload = json!({"prompt":"inspect"});
        let mut proposed = proposal(&payload, Some("exec-1"));
        proposed.actor_claim = Some("different-worker");

        assert_eq!(
            ExecutionIntents.normalize(attested(), proposed),
            Err(NormalizeError::ActorClaimMismatch)
        );
    }

    #[test]
    fn company_or_external_target_does_not_require_a_work_id() {
        const INBOUND: OperationSpec = OperationSpec {
            key: "gateway_inbound",
            authority_scope: "company_os:tasks",
            effect: EffectClass::Mutation,
            target: TargetRequirement::CompanyOrExternal,
            budget: BudgetPolicy::NoSpend,
            requires_idempotency: true,
        };
        let payload = json!({"message":"hello"});
        let proposed = IntentProposal {
            operation: &INBOUND,
            target: IntentTarget::External {
                namespace: "slack".into(),
                stable_id: "team-1:event-7".into(),
            },
            idempotency_key: Some("slack:event-7"),
            correlation: CorrelationHints::default(),
            actor_claim: None,
            budget: BudgetRequest::NoSpend,
            payload: &payload,
        };

        let normalized = ExecutionIntents
            .normalize(
                AttestedEntry::server(
                    company_id(),
                    "gateway-service",
                    EntryOrigin::Gateway {
                        connector_ref: "slack:team-1".into(),
                    },
                ),
                proposed,
            )
            .unwrap();
        assert!(matches!(normalized.target(), IntentTarget::External { .. }));
    }

    #[test]
    fn budget_request_can_only_narrow_a_narrowable_operation() {
        let payload = json!({"prompt":"inspect"});
        let mut bounded = proposal(&payload, Some("exec-1"));
        bounded.budget = BudgetRequest::AtMost {
            spend_cents: Some(100),
            model_tokens: Some(1_000),
            tool_calls: None,
            wall_clock_ms: None,
        };
        assert!(ExecutionIntents.normalize(attested(), bounded).is_ok());

        let mut empty = proposal(&payload, Some("exec-2"));
        empty.budget = BudgetRequest::AtMost {
            spend_cents: None,
            model_tokens: None,
            tool_calls: None,
            wall_clock_ms: None,
        };
        assert_eq!(
            ExecutionIntents.normalize(attested(), empty),
            Err(NormalizeError::InvalidBudget)
        );
    }

    #[test]
    fn receipt_projection_contains_only_payload_digest() {
        let secret = "do-not-project-this-secret";
        let payload = json!({"prompt":secret});
        let normalized = ExecutionIntents
            .normalize(
                attested(),
                proposal(&payload, Some("exec-secret-looking-key")),
            )
            .unwrap();
        let projection = normalized.receipt_projection().to_string();

        assert!(!projection.contains(secret));
        assert!(!projection.contains("exec-secret-looking-key"));
        assert!(projection.contains("payload_digest"));
        assert!(projection.contains("idempotency_key_digest"));
        assert_eq!(projection.matches("admitted").count(), 1);
    }

    #[test]
    fn operation_target_shape_fails_closed() {
        let payload = json!({"prompt":"inspect"});
        let mut proposed = proposal(&payload, Some("exec-1"));
        proposed.target = IntentTarget::Company;
        assert_eq!(
            ExecutionIntents.normalize(attested(), proposed),
            Err(NormalizeError::InvalidTarget)
        );
    }
}
