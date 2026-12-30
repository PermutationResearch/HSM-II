//! Durable scheduler for [`hsm_api_contract::ExecutablePlanV1`].
//!
//! The scheduler is deliberately a thin interpreter over the canonical plan
//! graph.  It does not invent a second effect ledger: CompanyOp and
//! WorkspaceEffect adapters return their existing receipts, while this module
//! records step artifacts, evidence, checkpoints, and suspension cursors in
//! `task_events`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use company_os_core::step_policy::{AttemptDecision, FailureClass, RetryPolicy};
use futures::future::{join_all, BoxFuture};
use hsm_api_contract::{
    canonical_input_digest, canonical_json_bytes, evaluate_plan_expression,
    plan_attempt_invocation_key, CompanyOp, CompanyOpReceipt, CompanyOpStatus, ExecutablePlanNode,
    ExecutablePlanRetryPolicy, ExecutablePlanV1, PlanEvaluationLimits, PlanEvidenceArtifactKind,
    PlanRetryableFailure, PlanStepEffectRef, PlanStepEvidenceV1, WorkspacePublishSemantics,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use uuid::Uuid;

use super::execution_log::{
    self, ExecutablePlanCheckpointV1, EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT,
    EXECUTABLE_PLAN_STEP_RESULT_EVENT, EXECUTABLE_PLAN_STEP_RETRY_SCHEDULED_EVENT,
    EXECUTABLE_PLAN_SUSPENDED_EVENT, EXECUTABLE_PLAN_TERMINAL_EVENT,
};
use super::workspace_effect::{
    execute_workspace_effect, WorkspaceEffect, WorkspaceEffectAuthority, WorkspaceEffectReceipt,
};
use super::workspace_publish_journal::{
    self, WorkspacePublishJournalIdentityV1, WorkspacePublishJournalTerminalStatus,
};

pub const MAX_RUNTIME_CHILD_DEPTH: usize = 8;

mod replay;
pub use replay::replay_executable_plan;

/// Async host seam for effectful leaves and child-plan lookup.  Implementors
/// are expected to perform authority admission before executing a CompanyOp;
/// this scheduler only materializes the typed operation and persists the
/// returned receipt.
#[async_trait]
pub trait ExecutablePlanEffectExecutor: Send + Sync {
    async fn execute_company_op(&self, operation: CompanyOp) -> Result<CompanyOpReceipt, String>;

    async fn execute_workspace_effect(
        &self,
        effect: WorkspaceEffect,
    ) -> Result<WorkspaceEffectReceipt, String>;

    async fn resolve_child_plan(
        &self,
        _company_id: Uuid,
        _plan_digest: &str,
    ) -> Result<ExecutablePlanV1, String> {
        Err("child-plan lookup is not configured".into())
    }

    /// Classify a CompanyOp receipt that settled as `Failed`, for the leaf's
    /// declared retry policy. A retryable class asserts that the failed
    /// operation had no effect; an adapter that cannot tell must settle the op
    /// as `ReconciliationRequired`, which is never retried. The default calls
    /// every failure permanent, so nothing retries unless an adapter opts in.
    fn classify_company_op_failure(&self, _receipt: &CompanyOpReceipt) -> FailureClass {
        FailureClass::Permanent
    }
}

/// Production adapter for the local governed workspace seam.  CompanyOp
/// execution remains an application-provided adapter because capabilities have
/// different authority grants and systems of record.
pub struct PostgresWorkspaceEffectExecutor {
    pub pool: PgPool,
    pub workspace_root: PathBuf,
}

#[async_trait]
impl ExecutablePlanEffectExecutor for PostgresWorkspaceEffectExecutor {
    async fn execute_company_op(&self, _operation: CompanyOp) -> Result<CompanyOpReceipt, String> {
        Err("CompanyOp executor is not configured for this workspace adapter".into())
    }

    async fn execute_workspace_effect(
        &self,
        effect: WorkspaceEffect,
    ) -> Result<WorkspaceEffectReceipt, String> {
        Ok(execute_workspace_effect(&self.pool, &self.workspace_root, &effect).await)
    }

    async fn resolve_child_plan(
        &self,
        company_id: Uuid,
        plan_digest: &str,
    ) -> Result<ExecutablePlanV1, String> {
        super::executable_plan_store::load_executable_plan(&self.pool, company_id, plan_digest)
            .await
    }
}

/// Optional approval supplied while resuming a suspended run.  The approval
/// value is data; the caller's principal and policy decision remain in the
/// surrounding run admission and governance event stream.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanResumeApproval {
    pub approval_key: String,
    pub value: Value,
}

#[derive(Clone, Debug)]
pub struct ExecutablePlanRunRequest {
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub actor: String,
    pub workspace_root: Option<PathBuf>,
    pub evaluator_limits: PlanEvaluationLimits,
    pub resume_approval: Option<PlanResumeApproval>,
}

impl ExecutablePlanRunRequest {
    pub fn new(task_id: Uuid, run_id: Uuid, actor: impl Into<String>) -> Self {
        Self {
            task_id,
            run_id,
            actor: actor.into(),
            workspace_root: None,
            evaluator_limits: PlanEvaluationLimits::default(),
            resume_approval: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanTerminalStatus {
    Succeeded,
    Failed,
    Suspended,
    ReconciliationRequired,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutablePlanRunResult {
    pub plan_digest: String,
    pub input_digest: String,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub status: PlanTerminalStatus,
    pub output: Value,
    pub bindings: BTreeMap<String, Value>,
    pub completed_node_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspension: Option<PlanSuspension>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSuspension {
    pub node_id: String,
    pub invocation_key: String,
    pub approval_key: String,
    pub prompt: String,
    pub checkpoint_digest: String,
}

/// Canonical, task-event-derived receipt set for one settled child plan.  The
/// parent stores this as part of its child-plan evidence artifact, so nested
/// plans compose by content identity rather than by a mutable source path or a
/// model-generated summary.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildPlanReceiptSetV1 {
    pub schema: String,
    pub plan_digest: String,
    pub input_digest: String,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub entries: Vec<ChildPlanReceiptSetEntryV1>,
    pub receipt_set_digest: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildPlanReceiptSetEntryV1 {
    pub evidence_event_id: Uuid,
    pub evidence_event_sequence: u64,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub invocation_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_receipt_digest: Option<String>,
}

pub const CHILD_PLAN_RECEIPT_SET_SCHEMA_V1: &str = "hsm.company_os.child_plan_receipt_set.v1";

impl ChildPlanReceiptSetV1 {
    pub fn seal(mut self) -> Result<Self, String> {
        self.entries
            .sort_by_key(|entry| entry.evidence_event_sequence);
        self.receipt_set_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != CHILD_PLAN_RECEIPT_SET_SCHEMA_V1 {
            return Err("unsupported child-plan receipt-set schema".into());
        }
        if self.task_id.is_nil() || self.run_id.is_nil() {
            return Err("child-plan receipt-set task and run ids must be non-nil".into());
        }
        validate_runtime_digest("plan_digest", &self.plan_digest)?;
        validate_runtime_digest("input_digest", &self.input_digest)?;
        if self.entries.len() > 1_024 {
            return Err("child-plan receipt-set exceeds its entry limit".into());
        }
        let mut event_ids = BTreeSet::new();
        let mut evidence_ids = BTreeSet::new();
        let mut invocation_keys = BTreeSet::new();
        let mut prior_sequence = None;
        for entry in &self.entries {
            if entry.evidence_event_id.is_nil()
                || entry.evidence_id.is_nil()
                || entry.evidence_event_sequence == 0
                || entry.invocation_key.trim().is_empty()
            {
                return Err("child-plan receipt-set entry has an invalid identity".into());
            }
            if prior_sequence.is_some_and(|prior| prior >= entry.evidence_event_sequence)
                || !event_ids.insert(entry.evidence_event_id)
                || !evidence_ids.insert(entry.evidence_id)
                || !invocation_keys.insert(&entry.invocation_key)
            {
                return Err("child-plan receipt-set entries must be uniquely ordered".into());
            }
            prior_sequence = Some(entry.evidence_event_sequence);
            validate_runtime_digest("evidence_digest", &entry.evidence_digest)?;
            if let Some(receipt_digest) = &entry.settled_receipt_digest {
                validate_runtime_digest("settled_receipt_digest", receipt_digest)?;
            }
        }
        let expected = self.canonical_digest()?;
        if self.receipt_set_digest != expected {
            return Err(format!(
                "child-plan receipt-set digest mismatch; expected {expected}"
            ));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, String> {
        let mut value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        if let Value::Object(object) = &mut value {
            object.remove("receiptSetDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlanRuntimeError {
    #[error("plan contract error: {0}")]
    Contract(String),
    #[error("plan persistence error: {0}")]
    Persistence(#[from] sqlx::Error),
    #[error("plan execution error: {0}")]
    Execution(String),
}

#[derive(Clone)]
struct RuntimeState {
    bindings: BTreeMap<String, Value>,
    completed_node_ids: BTreeSet<String>,
    completed_node_outputs: BTreeMap<String, Value>,
    status: PlanTerminalStatus,
    suspension: Option<PlanSuspension>,
    /// A resume approval is bound to one persisted suspension cursor. It is
    /// never ambient data that later gates can consume merely because the
    /// keys happen to match.
    resume_approval_available: bool,
    resume_target_invocation_key: Option<String>,
}

/// A deterministic identity for one *occurrence* of a static graph node.
///
/// Static `node_id`s are unique in a sealed plan, but a node below a
/// `for_each` is evaluated once per bounded item.  Treating those occurrences
/// as one checkpoint key would make a later item look like a replay of an
/// earlier one.  The path is never model-supplied at resume time: it is
/// derived from the sealed graph and zero-based declaration/item positions.
#[derive(Clone, Debug, Default)]
struct InvocationPath {
    segments: Vec<String>,
}

impl InvocationPath {
    fn root() -> Self {
        Self {
            segments: vec!["root".into()],
        }
    }

    fn parallel_branch(&self, node_id: &str, branch_index: usize) -> Self {
        self.with_segment(format!("parallel:{node_id}:{branch_index}"))
    }

    fn for_each_item(&self, node_id: &str, item_index: usize) -> Self {
        self.with_segment(format!("for_each:{node_id}:{item_index}"))
    }

    fn key_for(&self, node_id: &str) -> String {
        canonical_input_digest(&json!({
            "schema": "hsm.company_os.plan_node_invocation.v1",
            "path": self.segments,
            "nodeId": node_id,
        }))
    }

    fn with_segment(&self, segment: String) -> Self {
        let mut segments = self.segments.clone();
        segments.push(segment);
        Self { segments }
    }
}

/// Derive the identity that crosses an effect boundary from both the sealed
/// leaf ID and the deterministic occurrence key.  This makes independently
/// evaluated `for_each` items distinct while keeping a resumed occurrence
/// idempotent at the host seam.
fn derive_invocation_uuid(base_id: Uuid, invocation_key: &str) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"hsm.company_os.plan_effect_invocation.v1\0");
    hasher.update(base_id.as_bytes());
    hasher.update(invocation_key.as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&hasher.finalize()[..16]);
    // Mark the derived identifier as RFC 4122 version 5-shaped without using
    // SHA-1 or conflating it with a random UUID.
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

impl RuntimeState {
    fn from_request(
        plan: &ExecutablePlanV1,
        request: &ExecutablePlanRunRequest,
        resume_checkpoint: Option<&ExecutablePlanCheckpointV1>,
        merged_completed_outputs: Option<BTreeMap<String, Value>>,
    ) -> Result<Self, PlanRuntimeError> {
        if let Some(checkpoint) = resume_checkpoint {
            if checkpoint.task_id != request.task_id
                || checkpoint.run_id != request.run_id
                || checkpoint.plan_digest != plan.plan_digest
                || checkpoint.input_digest != plan.input_digest
            {
                return Err(PlanRuntimeError::Contract(
                    "resume checkpoint does not bind this plan, input, task, and run".into(),
                ));
            }
            if !matches!(checkpoint.status.as_str(), "suspended" | "running") {
                return Err(PlanRuntimeError::Contract(
                    "a supplied resume checkpoint must be suspended or running".into(),
                ));
            }
            checkpoint.validate().map_err(PlanRuntimeError::Contract)?;
            if checkpoint.status == "suspended" && checkpoint.next_invocation_key.is_none() {
                return Err(PlanRuntimeError::Contract(
                    "suspended history lacks an occurrence identity; reconciliation required"
                        .into(),
                ));
            }
            let bindings = checkpoint
                .bindings
                .as_object()
                .ok_or_else(|| {
                    PlanRuntimeError::Contract("checkpoint bindings must be an object".into())
                })?
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<BTreeMap<_, _>>();
            if bindings.get("inputs") != Some(&plan.frozen_inputs) {
                return Err(PlanRuntimeError::Contract(
                    "resume checkpoint inputs do not match the sealed plan inputs".into(),
                ));
            }
            return Ok(Self {
                bindings,
                completed_node_ids: merged_completed_outputs.as_ref().map_or_else(
                    || checkpoint.completed_node_ids.iter().cloned().collect(),
                    |outputs| outputs.keys().cloned().collect(),
                ),
                completed_node_outputs: merged_completed_outputs
                    .unwrap_or_else(|| checkpoint.completed_node_outputs.clone()),
                status: PlanTerminalStatus::Suspended,
                suspension: checkpoint.approval_key.as_ref().map(|key| PlanSuspension {
                    node_id: checkpoint.next_node_id.clone().unwrap_or_default(),
                    invocation_key: checkpoint.next_invocation_key.clone().unwrap_or_default(),
                    approval_key: key.clone(),
                    prompt: checkpoint.suspend_prompt.clone().unwrap_or_default(),
                    checkpoint_digest: checkpoint.checkpoint_digest.clone(),
                }),
                resume_approval_available: request.resume_approval.is_some(),
                resume_target_invocation_key: checkpoint.next_invocation_key.clone(),
            });
        }
        let mut bindings = BTreeMap::new();
        bindings.insert("inputs".to_owned(), plan.frozen_inputs.clone());
        Ok(Self {
            bindings,
            completed_node_ids: BTreeSet::new(),
            completed_node_outputs: BTreeMap::new(),
            status: PlanTerminalStatus::Succeeded,
            suspension: None,
            resume_approval_available: false,
            resume_target_invocation_key: None,
        })
    }

    fn bindings_value(&self) -> Value {
        Value::Object(self.bindings.clone().into_iter().collect())
    }

    fn record_completed(&mut self, invocation_key: &str, output: Value) -> Result<(), String> {
        if let Some(existing) = self.completed_node_outputs.get(invocation_key) {
            if existing != &output {
                return Err(format!(
                    "completed invocation {invocation_key:?} has conflicting persisted outputs"
                ));
            }
        }
        self.completed_node_ids.insert(invocation_key.to_owned());
        self.completed_node_outputs
            .insert(invocation_key.to_owned(), output);
        Ok(())
    }

    fn merge_completed_from(&mut self, other: &Self) -> Result<(), String> {
        for invocation_key in &other.completed_node_ids {
            let output = other
                .completed_node_outputs
                .get(invocation_key)
                .cloned()
                .ok_or_else(|| {
                    format!("completed invocation {invocation_key:?} has no persisted output")
                })?;
            self.record_completed(invocation_key, output)?;
        }
        Ok(())
    }
}

/// Execute and persist a validated executable plan.  Every settled node is
/// represented by a result event, an evidence event, and a following
/// checkpoint.  A suspension returns `Ok` with `status = Suspended`; database
/// failures return `Err` because the scheduler cannot safely claim progress.
pub async fn execute_executable_plan(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    executor: &dyn ExecutablePlanEffectExecutor,
) -> Result<ExecutablePlanRunResult, PlanRuntimeError> {
    let lock = lock_plan_run(pool, plan, request).await?;
    if replay_executable_plan(pool, plan, request.task_id, request.run_id)
        .await?
        .is_some()
    {
        return Err(PlanRuntimeError::Contract(
            "this plan/run already has admitted events; use authoritative recovery".into(),
        ));
    }
    let result = execute_inner(pool, plan, request, executor, None, None, 0).await;
    if let Err(rollback_err) = lock.rollback().await {
        tracing::warn!(
            error = %rollback_err,
            "plan-run advisory lock rollback failed after execution; connection is likely already gone"
        );
    }
    result
}

// A transaction-scoped lock survives suspension of the Rust future, and is
// released on cancellation/process death. It prevents two recovered schedulers
// from interpreting the same run concurrently, without holding task-row locks.
async fn lock_plan_run<'a>(
    pool: &'a PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
) -> Result<sqlx::Transaction<'a, sqlx::Postgres>, PlanRuntimeError> {
    let mut tx = pool.begin().await?;
    let locked: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 113))")
            .bind(format!(
                "{}:{}:{}:{}",
                plan.company_id, request.task_id, request.run_id, plan.plan_digest
            ))
            .fetch_one(&mut *tx)
            .await?;
    if !locked {
        return Err(PlanRuntimeError::Contract(
            "this plan/run already has an active scheduler".into(),
        ));
    }
    Ok(tx)
}

/// Resume by folding settled events in sequence order; checkpoints are caches.
/// A caller may supply only the approval value and key; it cannot replace the
/// cursor or bindings with a fabricated model-side snapshot.
pub async fn resume_executable_plan(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: ExecutablePlanRunRequest,
    executor: &dyn ExecutablePlanEffectExecutor,
) -> Result<ExecutablePlanRunResult, PlanRuntimeError> {
    let lock = lock_plan_run(pool, plan, &request).await?;
    let result = resume_executable_plan_at_depth(pool, plan, request, executor, 0).await;
    if let Err(rollback_err) = lock.rollback().await {
        tracing::warn!(
            error = %rollback_err,
            "plan-run advisory lock rollback failed after resume; connection is likely already gone"
        );
    }
    result
}

async fn resume_executable_plan_at_depth(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: ExecutablePlanRunRequest,
    executor: &dyn ExecutablePlanEffectExecutor,
    child_depth: usize,
) -> Result<ExecutablePlanRunResult, PlanRuntimeError> {
    let checkpoint = replay_executable_plan(pool, plan, request.task_id, request.run_id)
        .await?
        .ok_or_else(|| {
            PlanRuntimeError::Contract("no admitted event history exists for this run".into())
        })?;
    if !matches!(checkpoint.status.as_str(), "suspended" | "running") {
        return Err(PlanRuntimeError::Contract(
            "the latest checkpoint is not suspended or running and cannot be resumed".into(),
        ));
    }
    if checkpoint.status == "running" {
        let admission: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM task_events WHERE company_id=$1 AND task_id=$2
             AND event_type=$3 AND payload->>'runId'=$4 AND payload->>'planDigest'=$5
             AND payload->>'kind'='runtime' AND payload->>'protocol'='1')",
        )
        .bind(plan.company_id)
        .bind(request.task_id)
        .bind(execution_log::EXECUTABLE_PLAN_EFFECT_STARTED_EVENT)
        .bind(request.run_id.to_string())
        .bind(&plan.plan_digest)
        .fetch_one(pool)
        .await?;
        if !admission || request.resume_approval.is_some() {
            return Err(PlanRuntimeError::Contract("running plan has no crash-safe start protocol, or an unexpected approval; reconciliation required".into()));
        }
    }
    let completed_outputs = checkpoint.completed_node_outputs.clone();
    execute_inner(
        pool,
        plan,
        &request,
        executor,
        Some(&checkpoint),
        Some(completed_outputs),
        child_depth,
    )
    .await
}

fn workspace_publish_journal_identity(
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
) -> Result<Option<WorkspacePublishJournalIdentityV1>, String> {
    match &plan.workspace_publish {
        WorkspacePublishSemantics::ExplicitlyPartial => Ok(None),
        WorkspacePublishSemantics::Journaled { journal_key } => {
            WorkspacePublishJournalIdentityV1::new(
                plan.company_id,
                request.task_id,
                plan.plan_digest.clone(),
                plan.input_digest.clone(),
                journal_key.clone(),
            )
            .map(Some)
        }
    }
}

fn execute_inner<'a>(
    pool: &'a PgPool,
    plan: &'a ExecutablePlanV1,
    request: &'a ExecutablePlanRunRequest,
    executor: &'a dyn ExecutablePlanEffectExecutor,
    resume_checkpoint: Option<&'a ExecutablePlanCheckpointV1>,
    merged_completed_outputs: Option<BTreeMap<String, Value>>,
    child_depth: usize,
) -> BoxFuture<'a, Result<ExecutablePlanRunResult, PlanRuntimeError>> {
    Box::pin(async move {
        plan.validate()
            .map_err(|error| PlanRuntimeError::Contract(error.to_string()))?;
        if plan.company_id.is_nil()
            || plan
                .task_id
                .is_some_and(|task_id| task_id != request.task_id)
            || request.task_id.is_nil()
            || request.run_id.is_nil()
        {
            return Err(PlanRuntimeError::Contract(
                "plan/task/run identity is not bound to the runtime request".into(),
            ));
        }
        if child_depth > MAX_RUNTIME_CHILD_DEPTH {
            return Err(PlanRuntimeError::Contract(
                "child-plan depth exceeds the runtime limit".into(),
            ));
        }
        if resume_checkpoint.is_none() && request.resume_approval.is_some() {
            return Err(PlanRuntimeError::Contract(
                "an approval value may only be supplied while resuming a persisted suspension"
                    .into(),
            ));
        }

        let mut state =
            RuntimeState::from_request(plan, request, resume_checkpoint, merged_completed_outputs)?;
        // A persisted suspended checkpoint is a cursor, not the execution
        // status of its resumed continuation.  The actual suspend node will
        // consume a matching approval or issue a fresh suspension below.
        if resume_checkpoint.is_some() {
            state.status = PlanTerminalStatus::Succeeded;
            state.suspension = None;
        }
        let journal_identity = workspace_publish_journal_identity(plan, request)
            .map_err(PlanRuntimeError::Contract)?;
        if let Some(identity) = &journal_identity {
            workspace_publish_journal::ensure_workspace_publish_journal(
                pool,
                identity,
                request.run_id,
                &request.actor,
            )
            .await
            .map_err(PlanRuntimeError::Contract)?;
        }
        // A new run gets an initial checkpoint before any effect. This makes an
        // interrupted run distinguishable from a plan that was never admitted.
        if resume_checkpoint.is_none() {
            execution_log::append(
                pool,
                request.task_id,
                plan.company_id,
                execution_log::EXECUTABLE_PLAN_EFFECT_STARTED_EVENT,
                &request.actor,
                json!({"kind": "runtime", "protocol": 1, "runId": request.run_id,
                    "planDigest": plan.plan_digest, "inputDigest": plan.input_digest}),
            )
            .await?;
            persist_checkpoint(pool, plan, request, &state, None).await?;
        }

        let root_invocation = InvocationPath::root();
        let node_result = run_node(
            pool,
            plan,
            &plan.root,
            request,
            executor,
            &mut state,
            &root_invocation,
            child_depth,
        )
        .await;
        match node_result {
            Ok(NodeRun::Completed(output)) => {
                state.status = PlanTerminalStatus::Succeeded;
                state
                    .bindings
                    .insert("__plan_output".into(), output.clone());
                persist_terminal(pool, plan, request, &state, &output).await?;
            }
            Ok(NodeRun::Suspended(suspension)) => {
                state.status = PlanTerminalStatus::Suspended;
                state.suspension = Some(suspension.clone());
                persist_suspension(pool, plan, request, &state, &suspension).await?;
            }
            Err(error) => {
                let (status, output) = match error {
                    NodeError::Terminal {
                        status,
                        message,
                        output,
                    } => (status, json!({"error": message, "output": output})),
                    NodeError::Persistence(error) => {
                        return Err(PlanRuntimeError::Persistence(error));
                    }
                    NodeError::Contract(message) => {
                        // The initial checkpoint was already committed, so a
                        // runtime contract failure (for example, a missing
                        // field in sealed inputs) is a durable terminal
                        // outcome rather than an invisible caller error.  The
                        // caller still receives the contract error below;
                        // the task ledger retains the exact failure frontier
                        // for recovery and audit.
                        let output = json!({
                            "error": message,
                            "output": Value::Null,
                        });
                        state.status = PlanTerminalStatus::Failed;
                        state
                            .bindings
                            .insert("__plan_output".into(), output.clone());
                        persist_terminal(pool, plan, request, &state, &output).await?;
                        return Err(PlanRuntimeError::Contract(message));
                    }
                };
                state.status = status;
                state
                    .bindings
                    .insert("__plan_output".into(), output.clone());
                persist_terminal(pool, plan, request, &state, &output).await?;
            }
        }

        let output = state
            .bindings
            .get("__plan_output")
            .cloned()
            .unwrap_or(Value::Null);
        let bindings = state
            .bindings
            .iter()
            .filter(|(key, _)| !key.starts_with("__"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        Ok(ExecutablePlanRunResult {
            plan_digest: plan.plan_digest.clone(),
            input_digest: plan.input_digest.clone(),
            task_id: request.task_id,
            run_id: request.run_id,
            status: state.status,
            output,
            bindings,
            completed_node_ids: state.completed_node_ids.into_iter().collect(),
            suspension: state.suspension,
        })
    })
}

enum NodeRun {
    Completed(Value),
    Suspended(PlanSuspension),
}

#[derive(Debug)]
enum NodeError {
    Terminal {
        status: PlanTerminalStatus,
        message: String,
        output: Value,
    },
    Persistence(sqlx::Error),
    Contract(String),
}

impl From<sqlx::Error> for NodeError {
    fn from(error: sqlx::Error) -> Self {
        Self::Persistence(error)
    }
}

fn run_node<'a>(
    pool: &'a PgPool,
    plan: &'a ExecutablePlanV1,
    node: &'a ExecutablePlanNode,
    request: &'a ExecutablePlanRunRequest,
    executor: &'a dyn ExecutablePlanEffectExecutor,
    state: &'a mut RuntimeState,
    invocation: &'a InvocationPath,
    child_depth: usize,
) -> BoxFuture<'a, Result<NodeRun, NodeError>> {
    Box::pin(async move {
        let invocation_key = invocation.key_for(node.node_id());
        if state.completed_node_ids.contains(&invocation_key) {
            let output = state
                .completed_node_outputs
                .get(&invocation_key)
                .cloned()
                .ok_or_else(|| {
                    NodeError::Contract(format!(
                        "completed invocation {invocation_key:?} has no checkpointed output"
                    ))
                })?;
            restore_completed_node_bindings(node, state, &output)?;
            return Ok(NodeRun::Completed(output));
        }
        match node {
            ExecutablePlanNode::Sequence { steps, .. } => {
                let mut last = Value::Null;
                for step in steps {
                    match run_node(
                        pool,
                        plan,
                        step,
                        request,
                        executor,
                        state,
                        invocation,
                        child_depth,
                    )
                    .await?
                    {
                        NodeRun::Completed(value) => last = value,
                        suspended @ NodeRun::Suspended(_) => return Ok(suspended),
                    }
                }
                state.bindings.insert("__plan_output".into(), last.clone());
                Ok(NodeRun::Completed(last))
            }
            ExecutablePlanNode::Let {
                node_id,
                binding,
                value,
            } => {
                let evaluated = evaluate(value, &state.bindings, request.evaluator_limits)?;
                state.bindings.insert(binding.clone(), evaluated.clone());
                settle_control(
                    pool,
                    plan,
                    request,
                    state,
                    node_id,
                    &invocation_key,
                    evaluated.clone(),
                )
                .await?;
                Ok(NodeRun::Completed(evaluated))
            }
            ExecutablePlanNode::Call { node_id, call } => {
                let args = evaluate(&call.arguments, &state.bindings, request.evaluator_limits)?;
                let retry = call.retry.as_ref().map(step_retry_policy);
                // Attempts are counted from the durable retry records, so a
                // resumed run continues the same count and honours the wait
                // the failed attempt scheduled.
                let (mut attempt, mut not_before) = match retry {
                    Some(_) => last_scheduled_retry(pool, plan, request, &invocation_key)
                        .await?
                        .map_or((1, None), |(attempt, not_before)| {
                            (attempt + 1, Some(not_before))
                        }),
                    None => (1, None),
                };
                loop {
                    if let Some(not_before) = not_before.take() {
                        wait_until(not_before).await;
                    }
                    // A leaf without a policy keeps its single original
                    // identity. With one, every attempt is its own effect.
                    let attempt_key = if retry.is_some() {
                        plan_attempt_invocation_key(&invocation_key, attempt)
                    } else {
                        invocation_key.clone()
                    };
                    let mut operation = call
                        .materialize_company_op(args.clone(), Vec::new())
                        .map_err(|error| NodeError::Contract(error.to_string()))?;
                    operation.op_id = derive_invocation_uuid(operation.op_id, &attempt_key);
                    operation
                        .validate()
                        .map_err(|error| NodeError::Contract(error.to_string()))?;
                    let op_id = operation.op_id;
                    if !begin_effect(
                        pool,
                        plan,
                        request,
                        &attempt_key,
                        &serde_json::to_value(&operation)
                            .map_err(|error| NodeError::Contract(error.to_string()))?,
                    )
                    .await?
                    {
                        return Err(uncertain_started_effect(&attempt_key));
                    }
                    let receipt =
                        executor
                            .execute_company_op(operation)
                            .await
                            .map_err(|error| NodeError::Terminal {
                                status: PlanTerminalStatus::ReconciliationRequired,
                                message: error,
                                output: Value::Null,
                            })?;
                    let output = receipt.output.clone();
                    let receipt_digest = canonical_input_digest(
                        &serde_json::to_value(&receipt)
                            .map_err(|error| NodeError::Contract(error.to_string()))?,
                    );
                    let mut gave_up = None;
                    // Only a plainly `Failed` receipt can retry. An adapter
                    // error, `ReconciliationRequired`, or `VerificationFailed`
                    // means the effect may have landed.
                    if let (Some(policy), CompanyOpStatus::Failed) = (&retry, receipt.status) {
                        let class = executor.classify_company_op_failure(&receipt);
                        match policy.decide(attempt, class, None) {
                            AttemptDecision::Retry {
                                next_attempt,
                                backoff_ms,
                            } => {
                                not_before = Some(
                                    settle_retried_attempt(
                                        pool,
                                        plan,
                                        request,
                                        RetriedAttempt {
                                            node_id,
                                            invocation_key: &invocation_key,
                                            attempt_key: &attempt_key,
                                            attempt,
                                            max_attempts: policy.max_attempts,
                                            class,
                                            backoff_ms,
                                        },
                                        op_id,
                                        json!({"receipt": receipt, "output": output}),
                                        output,
                                        receipt_digest,
                                    )
                                    .await?,
                                );
                                attempt = next_attempt;
                                continue;
                            }
                            AttemptDecision::GiveUp { reason } => {
                                gave_up = Some(format!(
                                    "; gave up after attempt {attempt} of {} ({}, {})",
                                    policy.max_attempts,
                                    class.as_str(),
                                    reason.as_str()
                                ));
                            }
                        }
                    }
                    if let Some(binding) = &call.result_binding {
                        state.bindings.insert(binding.clone(), output.clone());
                    }
                    settle_effect(
                        pool,
                        plan,
                        request,
                        state,
                        node_id,
                        &invocation_key,
                        PlanStepEffectRef::CompanyOp { op_id },
                        PlanEvidenceArtifactKind::ToolResult,
                        output.clone(),
                        json!({"receipt": receipt, "output": output}),
                        Some(receipt_digest),
                        None,
                    )
                    .await?;
                    if !matches!(receipt.status, CompanyOpStatus::Succeeded) {
                        let status =
                            if matches!(receipt.status, CompanyOpStatus::ReconciliationRequired) {
                                PlanTerminalStatus::ReconciliationRequired
                            } else {
                                PlanTerminalStatus::Failed
                            };
                        return Err(NodeError::Terminal {
                            status,
                            message: format!(
                                "CompanyOp {} settled as {:?}{}",
                                op_id,
                                receipt.status,
                                gave_up.unwrap_or_default()
                            ),
                            output,
                        });
                    }
                    return Ok(NodeRun::Completed(output));
                }
            }
            ExecutablePlanNode::WorkspaceEffect {
                node_id,
                effect_id,
                operation,
                result_binding,
            } => {
                let root = request.workspace_root.as_deref().ok_or_else(|| {
                    NodeError::Contract("workspace effect requires a workspace root".into())
                })?;
                let authority = WorkspaceEffectAuthority::for_workspace(
                    plan.company_id,
                    request.task_id,
                    Some(request.run_id),
                    request.actor.clone(),
                    root,
                )
                .map_err(NodeError::Contract)?;
                let materialized_effect_id = derive_invocation_uuid(*effect_id, &invocation_key);
                let effect = WorkspaceEffect::with_effect_id_for_runtime(
                    materialized_effect_id,
                    authority,
                    operation.clone(),
                )
                .map_err(NodeError::Contract)?;
                let first_start = begin_effect(
                    pool,
                    plan,
                    request,
                    &invocation_key,
                    &serde_json::to_value(&effect)
                        .map_err(|error| NodeError::Contract(error.to_string()))?,
                )
                .await?;
                let receipt = if first_start {
                    executor
                        .execute_workspace_effect(effect)
                        .await
                        .map_err(|error| NodeError::Terminal {
                            status: PlanTerminalStatus::ReconciliationRequired,
                            message: error,
                            output: Value::Null,
                        })?
                } else {
                    super::workspace_effect::load_persisted_workspace_effect_receipt(pool, &effect)
                        .await
                        .map_err(|message| NodeError::Terminal {
                            status: PlanTerminalStatus::ReconciliationRequired,
                            message,
                            output: Value::Null,
                        })?
                        .ok_or_else(|| uncertain_started_effect(&invocation_key))?
                };
                let output = receipt.output.clone().unwrap_or_else(|| receipt.metadata());
                if let Some(binding) = result_binding {
                    state.bindings.insert(binding.clone(), output.clone());
                }
                let status = receipt.status;
                settle_effect(
                    pool,
                    plan,
                    request,
                    state,
                    node_id,
                    &invocation_key,
                    PlanStepEffectRef::WorkspaceEffect {
                        effect_id: materialized_effect_id,
                    },
                    PlanEvidenceArtifactKind::WorkspaceReceipt,
                    output.clone(),
                    serde_json::to_value(&receipt)
                        .map_err(|error| NodeError::Contract(error.to_string()))?,
                    Some(receipt.receipt_digest.clone()),
                    Some(&receipt),
                )
                .await?;
                if !matches!(
                    status,
                    super::workspace_effect::WorkspaceEffectStatus::Published
                ) {
                    let terminal = if matches!(
                        status,
                        super::workspace_effect::WorkspaceEffectStatus::ReconciliationRequired
                    ) {
                        PlanTerminalStatus::ReconciliationRequired
                    } else {
                        PlanTerminalStatus::Failed
                    };
                    return Err(NodeError::Terminal {
                        status: terminal,
                        message: receipt.model_message(),
                        output,
                    });
                }
                Ok(NodeRun::Completed(output))
            }
            ExecutablePlanNode::Parallel {
                node_id,
                branches,
                max_concurrency,
                result_binding,
                ..
            } => {
                // Branches are independent by contract. Futures are polled
                // concurrently in bounded chunks, while `join_all` preserves
                // declaration order for results and evidence projection.
                let mut results = Vec::with_capacity(branches.len());
                let mut branch_states = branches
                    .iter()
                    .map(|_| RuntimeState {
                        bindings: state.bindings.clone(),
                        completed_node_ids: state.completed_node_ids.clone(),
                        completed_node_outputs: state.completed_node_outputs.clone(),
                        status: state.status,
                        suspension: None,
                        resume_approval_available: state.resume_approval_available,
                        resume_target_invocation_key: state.resume_target_invocation_key.clone(),
                    })
                    .collect::<Vec<_>>();
                let max_concurrency = usize::from(*max_concurrency);
                for start in (0..branches.len()).step_by(max_concurrency) {
                    let end = (start + max_concurrency).min(branches.len());
                    let branch_invocations = (start..end)
                        .map(|branch_index| invocation.parallel_branch(node_id, branch_index))
                        .collect::<Vec<_>>();
                    let outcomes = {
                        let states = &mut branch_states[start..end];
                        join_all(
                            states
                                .iter_mut()
                                .zip(branches[start..end].iter())
                                .zip(branch_invocations.iter())
                                .map(|((branch_state, branch), branch_invocation)| {
                                    run_node(
                                        pool,
                                        plan,
                                        branch,
                                        request,
                                        executor,
                                        branch_state,
                                        branch_invocation,
                                        child_depth,
                                    )
                                }),
                        )
                        .await
                    };
                    // `join_all` lets every branch in this bounded batch
                    // finish.  Merge all of their durable frontiers before
                    // surfacing a sibling's failure or suspension: an
                    // explicitly-partial plan must not hide publications
                    // that already settled while another branch failed.
                    let mut first_error = None;
                    let mut first_suspension = None;
                    for (offset, outcome) in outcomes.into_iter().enumerate() {
                        state
                            .merge_completed_from(&branch_states[start + offset])
                            .map_err(NodeError::Contract)?;
                        match outcome {
                            Ok(NodeRun::Completed(value)) => results.push(value),
                            Ok(NodeRun::Suspended(suspension)) => {
                                if first_suspension.is_none() {
                                    first_suspension = Some(suspension);
                                }
                            }
                            Err(error) => {
                                if first_error.is_none() {
                                    first_error = Some(error);
                                }
                            }
                        }
                    }
                    if let Some(error) = first_error {
                        return Err(error);
                    }
                    if let Some(suspension) = first_suspension {
                        return Ok(NodeRun::Suspended(suspension));
                    }
                }
                let output = Value::Array(results);
                if let Some(binding) = result_binding {
                    state.bindings.insert(binding.clone(), output.clone());
                }
                settle_control(
                    pool,
                    plan,
                    request,
                    state,
                    node_id,
                    &invocation_key,
                    output.clone(),
                )
                .await?;
                Ok(NodeRun::Completed(output))
            }
            ExecutablePlanNode::ForEach {
                node_id,
                items,
                binder,
                body,
                max_items,
                max_concurrency,
                result_binding,
                ..
            } => {
                let values = evaluate(items, &state.bindings, request.evaluator_limits)?;
                let values = values.as_array().ok_or_else(|| {
                    NodeError::Contract(
                        "for_each items expression must evaluate to an array".into(),
                    )
                })?;
                let items = values
                    .iter()
                    .take(usize::from(*max_items))
                    .collect::<Vec<_>>();
                let mut results = Vec::with_capacity(items.len());
                for start in (0..items.len()).step_by(usize::from(*max_concurrency)) {
                    let end = (start + usize::from(*max_concurrency)).min(items.len());
                    let mut item_states = (start..end)
                        .map(|index| {
                            let mut item_state = state.clone();
                            item_state
                                .bindings
                                .insert(binder.clone(), items[index].clone());
                            item_state.suspension = None;
                            item_state
                        })
                        .collect::<Vec<_>>();
                    let item_invocations = (start..end)
                        .map(|item_index| invocation.for_each_item(node_id, item_index))
                        .collect::<Vec<_>>();
                    let outcomes = {
                        let states = &mut item_states[..];
                        join_all(
                            states
                                .iter_mut()
                                .zip(items[start..end].iter())
                                .zip(item_invocations.iter())
                                .map(|((item_state, _item), item_invocation)| {
                                    run_node(
                                        pool,
                                        plan,
                                        body,
                                        request,
                                        executor,
                                        item_state,
                                        item_invocation,
                                        child_depth,
                                    )
                                }),
                        )
                        .await
                    };
                    // As with `parallel`, a concurrent item can settle while
                    // an adjacent item fails. Fold every item's checkpointed
                    // frontier before returning so the terminal checkpoint
                    // accurately retains the partial work that occurred.
                    let mut first_error = None;
                    let mut first_suspension = None;
                    for (offset, outcome) in outcomes.into_iter().enumerate() {
                        state
                            .merge_completed_from(&item_states[offset])
                            .map_err(NodeError::Contract)?;
                        match outcome {
                            Ok(NodeRun::Completed(value)) => results.push(value),
                            Ok(NodeRun::Suspended(suspension)) => {
                                if first_suspension.is_none() {
                                    first_suspension = Some(suspension);
                                }
                            }
                            Err(error) => {
                                if first_error.is_none() {
                                    first_error = Some(error);
                                }
                            }
                        }
                    }
                    if let Some(error) = first_error {
                        return Err(error);
                    }
                    if let Some(suspension) = first_suspension {
                        return Ok(NodeRun::Suspended(suspension));
                    }
                }
                let output = Value::Array(results);
                if let Some(binding) = result_binding {
                    state.bindings.insert(binding.clone(), output.clone());
                }
                settle_control(
                    pool,
                    plan,
                    request,
                    state,
                    node_id,
                    &invocation_key,
                    output.clone(),
                )
                .await?;
                Ok(NodeRun::Completed(output))
            }
            ExecutablePlanNode::Suspend {
                node_id,
                approval_key,
                prompt,
                result_binding,
            } => {
                if state.resume_approval_available
                    && state.resume_target_invocation_key.as_deref()
                        == Some(invocation_key.as_str())
                {
                    let approval = request.resume_approval.as_ref().ok_or_else(|| {
                        NodeError::Contract(
                            "resume state advertised an approval without a supplied value".into(),
                        )
                    })?;
                    if approval.approval_key != *approval_key {
                        return Err(NodeError::Contract(
                            "resume approval key does not match the suspend node".into(),
                        ));
                    }
                    // A resumed cursor starts in `suspended` state. Once the
                    // approval is consumed, subsequent per-node checkpoints
                    // must describe an active run rather than a second
                    // suspension with an already-consumed gate.
                    state.status = PlanTerminalStatus::Succeeded;
                    state.suspension = None;
                    state.resume_approval_available = false;
                    state.resume_target_invocation_key = None;
                    if let Some(binding) = result_binding {
                        state
                            .bindings
                            .insert(binding.clone(), approval.value.clone());
                    }
                    settle_control(
                        pool,
                        plan,
                        request,
                        state,
                        node_id,
                        &invocation_key,
                        approval.value.clone(),
                    )
                    .await?;
                    Ok(NodeRun::Completed(approval.value.clone()))
                } else {
                    state.status = PlanTerminalStatus::Suspended;
                    let checkpoint = checkpoint_value(
                        plan,
                        request,
                        state,
                        Some(node_id),
                        Some(&invocation_key),
                        Some(approval_key),
                        Some(prompt),
                        false,
                    )
                    .map_err(NodeError::Contract)?;
                    let suspension = PlanSuspension {
                        node_id: node_id.clone(),
                        invocation_key: invocation_key.clone(),
                        approval_key: approval_key.clone(),
                        prompt: prompt.clone(),
                        checkpoint_digest: checkpoint.checkpoint_digest.clone(),
                    };
                    Ok(NodeRun::Suspended(suspension))
                }
            }
            ExecutablePlanNode::ChildPlan {
                node_id,
                plan_digest,
                inputs,
                result_binding,
            } => {
                let child_inputs = evaluate(inputs, &state.bindings, request.evaluator_limits)?;
                if !child_inputs.is_object() {
                    return Err(NodeError::Contract(
                        "child plan inputs must evaluate to an object".into(),
                    ));
                }
                let child = executor
                    .resolve_child_plan(plan.company_id, plan_digest)
                    .await
                    .map_err(|error| NodeError::Terminal {
                        status: PlanTerminalStatus::Failed,
                        message: error,
                        output: Value::Null,
                    })?;
                validate_resolved_child_plan(
                    plan_digest,
                    plan.company_id,
                    request.task_id,
                    &child,
                    &child_inputs,
                )?;
                let child_request = ExecutablePlanRunRequest {
                    task_id: request.task_id,
                    // A parent retry must address the same child occurrence,
                    // rather than minting a fresh run that can duplicate its
                    // leaves after the child settled but before the parent
                    // checkpoint was committed.
                    run_id: derive_invocation_uuid(request.run_id, &invocation_key),
                    actor: request.actor.clone(),
                    workspace_root: request.workspace_root.clone(),
                    evaluator_limits: request.evaluator_limits,
                    // A child suspension is projected through the parent's
                    // durable gate. On the next parent invocation, the same
                    // approved value is consumed by the child cursor.
                    resume_approval: if state.resume_approval_available
                        && state.resume_target_invocation_key.as_deref()
                            == Some(invocation_key.as_str())
                    {
                        request.resume_approval.clone()
                    } else {
                        None
                    },
                };
                let child_result = run_or_recover_child_plan(
                    pool,
                    &child,
                    &child_request,
                    executor,
                    child_depth + 1,
                )
                .await?;
                let output = child_result.output.clone();
                if child_result.status != PlanTerminalStatus::Suspended
                    && state.resume_target_invocation_key.as_deref()
                        == Some(invocation_key.as_str())
                {
                    // This parent cursor represented the child's gate. The
                    // approval must not leak onward to a later, coincidentally
                    // named suspend node after the child settles.
                    state.resume_approval_available = false;
                    state.resume_target_invocation_key = None;
                }
                match child_result.status {
                    PlanTerminalStatus::Succeeded => {}
                    PlanTerminalStatus::Suspended => {
                        let child_suspension =
                            child_result.suspension.as_ref().ok_or_else(|| {
                                NodeError::Contract(
                                    "suspended child plan result omitted its suspension cursor"
                                        .into(),
                                )
                            })?;
                        return Ok(NodeRun::Suspended(parent_suspension_for_child(
                            plan,
                            request,
                            state,
                            node_id,
                            &invocation_key,
                            child_suspension,
                        )?));
                    }
                    PlanTerminalStatus::Failed | PlanTerminalStatus::ReconciliationRequired => {
                        return Err(NodeError::Terminal {
                            status: child_result.status,
                            message: format!(
                                "child plan {} settled as {:?}",
                                child.plan_digest, child_result.status
                            ),
                            output,
                        });
                    }
                }
                if let Some(binding) = result_binding {
                    state.bindings.insert(binding.clone(), output.clone());
                }
                let receipt_set = child_plan_receipt_set(
                    pool,
                    &child,
                    &child_request,
                    &child_result.completed_node_ids,
                )
                .await?;
                // The result binding exposes the child's declared output,
                // while the evidence artifact retains the child run identity
                // and receipt-set hash for independent reconstruction.
                settle_effect(
                    pool,
                    plan,
                    request,
                    state,
                    node_id,
                    &invocation_key,
                    PlanStepEffectRef::Control,
                    PlanEvidenceArtifactKind::VerificationReport,
                    output.clone(),
                    json!({
                        "childPlanDigest": child.plan_digest.clone(),
                        "childRunId": child_request.run_id,
                        "childReceiptSet": receipt_set,
                        "result": child_result,
                    }),
                    None,
                    None,
                )
                .await?;
                Ok(NodeRun::Completed(output))
            }
        }
    })
}

fn evaluate(
    expression: &hsm_api_contract::PlanExpression,
    bindings: &BTreeMap<String, Value>,
    limits: PlanEvaluationLimits,
) -> Result<Value, NodeError> {
    evaluate_plan_expression(expression, bindings, limits)
        .map_err(|error| NodeError::Contract(error.to_string()))
}

fn validate_resolved_child_plan(
    expected_digest: &str,
    parent_company_id: Uuid,
    parent_task_id: Uuid,
    child: &ExecutablePlanV1,
    evaluated_inputs: &Value,
) -> Result<(), NodeError> {
    if child.plan_digest != expected_digest {
        return Err(NodeError::Contract(
            "child-plan resolver returned a plan with a different digest".into(),
        ));
    }
    child
        .validate()
        .map_err(|error| NodeError::Contract(error.to_string()))?;
    if child.company_id != parent_company_id {
        return Err(NodeError::Contract(
            "child plan must remain in the parent company scope".into(),
        ));
    }
    if child
        .task_id
        .is_some_and(|task_id| task_id != parent_task_id)
    {
        return Err(NodeError::Contract(
            "child plan task scope must match the parent task when present".into(),
        ));
    }
    if child.frozen_inputs != *evaluated_inputs {
        return Err(NodeError::Contract(
            "child-plan inputs must exactly match the resolved sealed child inputs".into(),
        ));
    }
    Ok(())
}

/// A child run is independently durable. If a parent crashed after the child
/// settled but before recording its own control node, use the child terminal
/// checkpoint instead of invoking its effects a second time. A running child
/// is recovered through the same durable start/settlement protocol; an
/// uncertain started effect is escalated rather than replayed.
async fn run_or_recover_child_plan(
    pool: &PgPool,
    child: &ExecutablePlanV1,
    child_request: &ExecutablePlanRunRequest,
    executor: &dyn ExecutablePlanEffectExecutor,
    child_depth: usize,
) -> Result<ExecutablePlanRunResult, NodeError> {
    let checkpoint =
        replay_executable_plan(pool, child, child_request.task_id, child_request.run_id)
            .await
            .map_err(child_runtime_error)?;
    match checkpoint {
        None => {
            let mut initial_child_request = child_request.clone();
            // A parent approval is bound to its own cursor. A child without a
            // persisted suspension must never inherit it as ambient authority.
            initial_child_request.resume_approval = None;
            execute_inner(
                pool,
                child,
                &initial_child_request,
                executor,
                None,
                None,
                child_depth,
            )
            .await
            .map_err(child_runtime_error)
        }
        Some(checkpoint) => match checkpoint.status.as_str() {
            "suspended" | "running" => resume_executable_plan_at_depth(
                pool,
                child,
                child_request.clone(),
                executor,
                child_depth,
            )
            .await
            .map_err(child_runtime_error),
            "succeeded" | "failed" | "reconciliation_required" => {
                child_result_from_terminal_checkpoint(child, child_request, &checkpoint)
            }
            status => Err(NodeError::Contract(format!(
                "child plan checkpoint has an unrecognized status {status:?}"
            ))),
        },
    }
}

/// Build the complete child receipt-set from authoritative task events after
/// its terminal checkpoint has committed.  The parent never accepts a model
/// claim about which child effects happened: every checkpointed occurrence
/// must have exactly one validated evidence row in the set.
async fn child_plan_receipt_set(
    pool: &PgPool,
    child: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    completed_node_ids: &[String],
) -> Result<ChildPlanReceiptSetV1, NodeError> {
    let evidence_rows = execution_log::executable_plan_step_evidence_history(
        pool,
        request.task_id,
        child.company_id,
        request.run_id,
        &child.plan_digest,
        &child.input_digest,
    )
    .await?;
    let expected = completed_node_ids.iter().cloned().collect::<BTreeSet<_>>();
    if expected.len() != completed_node_ids.len() {
        return Err(NodeError::Contract(
            "child plan result has duplicate completed invocation keys".into(),
        ));
    }
    let mut observed = BTreeSet::new();
    let mut entries = Vec::with_capacity(evidence_rows.len());
    for (event, evidence) in evidence_rows {
        if !observed.insert(evidence.invocation_key.clone()) {
            return Err(NodeError::Contract(format!(
                "child plan receipt history has duplicate evidence for invocation {:?}",
                evidence.invocation_key
            )));
        }
        entries.push(ChildPlanReceiptSetEntryV1 {
            evidence_event_id: event.id,
            evidence_event_sequence: u64::try_from(event.seq).map_err(|_| {
                NodeError::Contract("child receipt evidence event sequence must be positive".into())
            })?,
            evidence_id: evidence.evidence_id,
            evidence_digest: evidence.evidence_digest,
            invocation_key: evidence.invocation_key,
            settled_receipt_digest: evidence.settled_receipt_digest,
        });
    }
    if observed != expected {
        return Err(NodeError::Contract(
            "child plan receipt history does not exactly match its checkpointed frontier".into(),
        ));
    }
    ChildPlanReceiptSetV1 {
        schema: CHILD_PLAN_RECEIPT_SET_SCHEMA_V1.into(),
        plan_digest: child.plan_digest.clone(),
        input_digest: child.input_digest.clone(),
        task_id: request.task_id,
        run_id: request.run_id,
        entries,
        receipt_set_digest: String::new(),
    }
    .seal()
    .map_err(NodeError::Contract)
}

fn child_runtime_error(error: PlanRuntimeError) -> NodeError {
    match error {
        PlanRuntimeError::Persistence(error) => NodeError::Persistence(error),
        PlanRuntimeError::Contract(message) => NodeError::Contract(message),
        PlanRuntimeError::Execution(message) => NodeError::Terminal {
            status: PlanTerminalStatus::Failed,
            message,
            output: Value::Null,
        },
    }
}

fn child_result_from_terminal_checkpoint(
    child: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    checkpoint: &ExecutablePlanCheckpointV1,
) -> Result<ExecutablePlanRunResult, NodeError> {
    let status = match checkpoint.status.as_str() {
        "succeeded" => PlanTerminalStatus::Succeeded,
        "failed" => PlanTerminalStatus::Failed,
        "reconciliation_required" => PlanTerminalStatus::ReconciliationRequired,
        _ => {
            return Err(NodeError::Contract(
                "child checkpoint is not terminal and cannot be restored".into(),
            ));
        }
    };
    let bindings = checkpoint
        .bindings
        .as_object()
        .ok_or_else(|| NodeError::Contract("child checkpoint bindings must be an object".into()))?
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    let output = bindings.get("__plan_output").cloned().ok_or_else(|| {
        NodeError::Contract("terminal child checkpoint omitted its plan output".into())
    })?;
    let public_bindings = bindings
        .into_iter()
        .filter(|(key, _)| !key.starts_with("__"))
        .collect();
    Ok(ExecutablePlanRunResult {
        plan_digest: child.plan_digest.clone(),
        input_digest: child.input_digest.clone(),
        task_id: request.task_id,
        run_id: request.run_id,
        status,
        output,
        bindings: public_bindings,
        completed_node_ids: checkpoint.completed_node_ids.clone(),
        suspension: None,
    })
}

fn parent_suspension_for_child(
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &RuntimeState,
    node_id: &str,
    invocation_key: &str,
    child_suspension: &PlanSuspension,
) -> Result<PlanSuspension, NodeError> {
    let mut suspended_state = state.clone();
    suspended_state.status = PlanTerminalStatus::Suspended;
    let checkpoint = checkpoint_value(
        plan,
        request,
        &suspended_state,
        Some(node_id),
        Some(invocation_key),
        Some(&child_suspension.approval_key),
        Some(&child_suspension.prompt),
        false,
    )
    .map_err(NodeError::Contract)?;
    Ok(PlanSuspension {
        node_id: node_id.to_owned(),
        invocation_key: invocation_key.to_owned(),
        approval_key: child_suspension.approval_key.clone(),
        prompt: child_suspension.prompt.clone(),
        checkpoint_digest: checkpoint.checkpoint_digest,
    })
}

/// Restore lexical bindings when a completed node is replayed from a durable
/// checkpoint. A stored output is not enough on its own: later expressions
/// may reference the node's declared result binding.
fn restore_completed_node_bindings(
    node: &ExecutablePlanNode,
    state: &mut RuntimeState,
    output: &Value,
) -> Result<(), NodeError> {
    let result_binding = match node {
        ExecutablePlanNode::Let { binding, .. } => Some(binding),
        ExecutablePlanNode::Call { call, .. } => call.result_binding.as_ref(),
        ExecutablePlanNode::WorkspaceEffect { result_binding, .. }
        | ExecutablePlanNode::Parallel { result_binding, .. }
        | ExecutablePlanNode::ForEach { result_binding, .. }
        | ExecutablePlanNode::Suspend { result_binding, .. }
        | ExecutablePlanNode::ChildPlan { result_binding, .. } => result_binding.as_ref(),
        ExecutablePlanNode::Sequence { .. } => {
            state
                .bindings
                .insert("__plan_output".into(), output.clone());
            None
        }
    };
    if let Some(binding) = result_binding {
        state.bindings.insert(binding.clone(), output.clone());
    }
    Ok(())
}

async fn settle_control(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &mut RuntimeState,
    node_id: &str,
    invocation_key: &str,
    output: Value,
) -> Result<(), NodeError> {
    settle_effect(
        pool,
        plan,
        request,
        state,
        node_id,
        invocation_key,
        PlanStepEffectRef::Control,
        PlanEvidenceArtifactKind::VerificationReport,
        output.clone(),
        output,
        None,
        None,
    )
    .await
}

fn uncertain_started_effect(invocation_key: &str) -> NodeError {
    NodeError::Terminal {
        status: PlanTerminalStatus::ReconciliationRequired,
        message: format!(
            "effect {invocation_key} started without settled evidence; reconciliation required, never replayed"
        ),
        output: Value::Null,
    }
}

/// Claim one materialized effect before invoking its adapter. A committed
/// start is never permission to retry: only an existing exact publisher receipt
/// can reconcile a started WorkspaceEffect whose step checkpoint is missing.
async fn begin_effect(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    invocation_key: &str,
    effect: &Value,
) -> Result<bool, NodeError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 114))")
        .bind(format!(
            "{}:{}:{}:{}:{}",
            plan.company_id, request.task_id, request.run_id, plan.plan_digest, invocation_key
        ))
        .execute(&mut *tx)
        .await?;
    let existing: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type=$3
         AND payload->>'runId'=$4 AND payload->>'planDigest'=$5 AND payload->>'invocationKey'=$6
         ORDER BY seq LIMIT 2",
    )
    .bind(plan.company_id)
    .bind(request.task_id)
    .bind(execution_log::EXECUTABLE_PLAN_EFFECT_STARTED_EVENT)
    .bind(request.run_id.to_string())
    .bind(&plan.plan_digest)
    .bind(invocation_key)
    .fetch_all(&mut *tx)
    .await?;
    let digest = canonical_input_digest(effect);
    if !existing.is_empty() {
        if existing.len() != 1
            || existing[0]["effectDigest"].as_str() != Some(digest.as_str())
            || existing[0]["inputDigest"].as_str() != Some(plan.input_digest.as_str())
        {
            return Err(NodeError::Terminal {
                status: PlanTerminalStatus::ReconciliationRequired,
                message: "effect start evidence does not match the materialized invocation".into(),
                output: Value::Null,
            });
        }
        return Ok(false);
    }
    execution_log::append_tx(
        &mut tx,
        request.task_id,
        plan.company_id,
        execution_log::EXECUTABLE_PLAN_EFFECT_STARTED_EVENT,
        &request.actor,
        json!({
            "kind": "effect", "protocol": 1, "runId": request.run_id,
            "planDigest": plan.plan_digest, "inputDigest": plan.input_digest,
            "invocationKey": invocation_key, "effectDigest": digest,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// One failed attempt that the leaf's retry policy will retry.
struct RetriedAttempt<'a> {
    node_id: &'a str,
    invocation_key: &'a str,
    attempt_key: &'a str,
    attempt: u32,
    max_attempts: u32,
    class: FailureClass,
    backoff_ms: u64,
}

fn step_retry_policy(declared: &ExecutablePlanRetryPolicy) -> RetryPolicy {
    RetryPolicy {
        max_attempts: u32::from(declared.max_attempts),
        initial_backoff_ms: u64::from(declared.initial_backoff_ms),
        max_backoff_ms: u64::from(declared.max_backoff_ms),
        backoff_multiplier: f64::from(declared.backoff_multiplier),
        retryable: declared.retryable.as_ref().map(|classes| {
            classes
                .iter()
                .map(|class| match class {
                    PlanRetryableFailure::Transient => FailureClass::Transient,
                    PlanRetryableFailure::RateLimited => FailureClass::RateLimited,
                    PlanRetryableFailure::Timeout => FailureClass::Timeout,
                })
                .collect()
        }),
    }
}

/// The latest retry this run scheduled for one leaf occurrence: the attempt
/// that failed and when the next attempt may start.
async fn last_scheduled_retry(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    invocation_key: &str,
) -> Result<Option<(u32, DateTime<Utc>)>, NodeError> {
    let payload: Option<Value> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type=$3
         AND payload->>'runId'=$4 AND payload->>'planDigest'=$5 AND payload->>'invocationKey'=$6
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(plan.company_id)
    .bind(request.task_id)
    .bind(EXECUTABLE_PLAN_STEP_RETRY_SCHEDULED_EVENT)
    .bind(request.run_id.to_string())
    .bind(&plan.plan_digest)
    .bind(invocation_key)
    .fetch_optional(pool)
    .await?;
    let Some(payload) = payload else {
        return Ok(None);
    };
    let attempt = payload["attempt"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value >= 1);
    let not_before = payload["notBefore"]
        .as_str()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc));
    match (attempt, not_before) {
        (Some(attempt), Some(not_before)) => Ok(Some((attempt, not_before))),
        _ => Err(NodeError::Contract(format!(
            "retry record for invocation {invocation_key:?} is malformed"
        ))),
    }
}

async fn wait_until(not_before: DateTime<Utc>) {
    let remaining = (not_before - Utc::now()).num_milliseconds();
    if remaining > 0 {
        // `num_milliseconds` truncates; one extra millisecond keeps the next
        // attempt at or after the recorded time.
        tokio::time::sleep(std::time::Duration::from_millis(remaining as u64 + 1)).await;
    }
}

/// Settle a failed attempt that will be retried: its result, its evidence, and
/// the retry record commit together. The retry record is what lets replay
/// treat this failed receipt as superseded rather than as the leaf's outcome,
/// and it is the durable attempt count a resumed run continues from. Returns
/// when the next attempt may start.
#[allow(clippy::too_many_arguments)]
async fn settle_retried_attempt(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    retried: RetriedAttempt<'_>,
    op_id: Uuid,
    artifact_output: Value,
    node_output: Value,
    receipt_digest: String,
) -> Result<DateTime<Utc>, NodeError> {
    let not_before = Utc::now()
        + chrono::Duration::milliseconds(i64::try_from(retried.backoff_ms).unwrap_or(i64::MAX));
    let mut tx = pool.begin().await?;
    let (evidence, _) = append_step_settlement_tx(
        &mut tx,
        plan,
        request,
        retried.node_id,
        retried.attempt_key,
        PlanStepEffectRef::CompanyOp { op_id },
        PlanEvidenceArtifactKind::ToolResult,
        node_output,
        artifact_output,
        Some(receipt_digest),
    )
    .await?;
    execution_log::append_tx(
        &mut tx,
        request.task_id,
        plan.company_id,
        EXECUTABLE_PLAN_STEP_RETRY_SCHEDULED_EVENT,
        &request.actor,
        json!({
            "planDigest": plan.plan_digest,
            "inputDigest": plan.input_digest,
            "runId": request.run_id,
            "nodeId": retried.node_id,
            "invocationKey": retried.invocation_key,
            "attemptInvocationKey": retried.attempt_key,
            "attempt": retried.attempt,
            "maxAttempts": retried.max_attempts,
            "failureClass": retried.class.as_str(),
            "backoffMs": retried.backoff_ms,
            "notBefore": not_before.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "evidenceId": evidence.evidence_id,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(not_before)
}

/// Append one step result and the evidence row that references it.
#[allow(clippy::too_many_arguments)]
async fn append_step_settlement_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    node_id: &str,
    invocation_key: &str,
    effect: PlanStepEffectRef,
    artifact_kind: PlanEvidenceArtifactKind,
    node_output: Value,
    artifact_output: Value,
    settled_receipt_digest: Option<String>,
) -> Result<(PlanStepEvidenceV1, execution_log::ExecutionEventRow), NodeError> {
    let evidence_id = Uuid::new_v4();
    let artifact_value = json!({
        "schema": "hsm.company_os.plan_step_result.v1",
        "planDigest": plan.plan_digest,
        "inputDigest": plan.input_digest,
        "runId": request.run_id,
        "nodeId": node_id,
        "invocationKey": invocation_key,
        "effect": effect.clone(),
        "nodeOutput": node_output,
        "output": artifact_output,
        "evidenceId": evidence_id,
    });
    let artifact_bytes = canonical_json_bytes(&artifact_value);
    let result_row = execution_log::append_tx(
        tx,
        request.task_id,
        plan.company_id,
        EXECUTABLE_PLAN_STEP_RESULT_EVENT,
        &request.actor,
        artifact_value,
    )
    .await?;
    let evidence = PlanStepEvidenceV1 {
        schema: hsm_api_contract::PLAN_STEP_EVIDENCE_SCHEMA_V1.into(),
        evidence_id,
        company_id: plan.company_id,
        task_id: Some(request.task_id),
        run_id: request.run_id,
        plan_digest: plan.plan_digest.clone(),
        input_digest: plan.input_digest.clone(),
        node_id: node_id.to_owned(),
        invocation_key: invocation_key.to_owned(),
        sequence: u64::try_from(result_row.seq)
            .map_err(|_| NodeError::Contract("task event sequence must be positive".into()))?,
        effect,
        artifact: hsm_api_contract::PlanEvidenceArtifactRef {
            kind: artifact_kind,
            artifact_id: format!("task_event:{}", result_row.id),
            content_digest: sha256_bytes(&artifact_bytes),
            media_type: Some("application/json".into()),
        },
        settled_receipt_digest,
        evidence_digest: String::new(),
    }
    .seal()
    .map_err(|error| NodeError::Contract(error.to_string()))?;
    execution_log::append_tx(
        tx,
        request.task_id,
        plan.company_id,
        EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT,
        &request.actor,
        serde_json::to_value(&evidence).map_err(|error| NodeError::Contract(error.to_string()))?,
    )
    .await?;
    Ok((evidence, result_row))
}

#[allow(clippy::too_many_arguments)]
async fn settle_effect(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &mut RuntimeState,
    node_id: &str,
    invocation_key: &str,
    effect: PlanStepEffectRef,
    artifact_kind: PlanEvidenceArtifactKind,
    node_output: Value,
    artifact_output: Value,
    settled_receipt_digest: Option<String>,
    workspace_receipt: Option<&WorkspaceEffectReceipt>,
) -> Result<(), NodeError> {
    // Keep the result and its evidence in one task-event transaction. A
    // result without the evidence row is not a settled step: replay would be
    // unable to prove which artifact the scheduler intended to reference.
    let journal_identity = if workspace_receipt.is_some() {
        workspace_publish_journal_identity(plan, request).map_err(NodeError::Contract)?
    } else {
        None
    };
    let mut tx = pool.begin().await?;
    if let Some(identity) = &journal_identity {
        workspace_publish_journal::lock_workspace_publish_journal_tx(&mut tx, identity)
            .await
            .map_err(NodeError::Contract)?;
    }
    let (evidence, result_row) = append_step_settlement_tx(
        &mut tx,
        plan,
        request,
        node_id,
        invocation_key,
        effect,
        artifact_kind,
        node_output.clone(),
        artifact_output,
        settled_receipt_digest,
    )
    .await?;
    if let (Some(identity), Some(receipt)) = (&journal_identity, workspace_receipt) {
        workspace_publish_journal::append_workspace_effect_settled_tx(
            &mut tx,
            identity,
            request.run_id,
            &request.actor,
            invocation_key,
            receipt,
            evidence.evidence_id,
            result_row.id,
        )
        .await
        .map_err(NodeError::Contract)?;
    }
    // Build the checkpoint from a prospective state and install it only once
    // the result, evidence, and cursor all commit.  A database failure must
    // not leave the in-memory scheduler believing a leaf was durable.
    let mut settled_state = state.clone();
    settled_state
        .record_completed(invocation_key, node_output)
        .map_err(NodeError::Contract)?;
    let checkpoint = checkpoint_value(plan, request, &settled_state, None, None, None, None, false)
        .map_err(NodeError::Contract)?;
    execution_log::append_executable_plan_checkpoint_tx(
        &mut tx,
        plan.company_id,
        &checkpoint,
        &request.actor,
    )
    .await?;
    tx.commit().await?;
    *state = settled_state;
    Ok(())
}

fn checkpoint_value(
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &RuntimeState,
    next_node_id: Option<&str>,
    next_invocation_key: Option<&str>,
    approval_key: Option<&str>,
    suspend_prompt: Option<&str>,
    terminal: bool,
) -> Result<ExecutablePlanCheckpointV1, String> {
    ExecutablePlanCheckpointV1 {
        schema: execution_log::EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1.into(),
        plan_digest: plan.plan_digest.clone(),
        input_digest: plan.input_digest.clone(),
        task_id: request.task_id,
        run_id: request.run_id,
        completed_node_ids: state.completed_node_ids.iter().cloned().collect(),
        completed_node_outputs: state.completed_node_outputs.clone(),
        bindings: state.bindings_value(),
        next_node_id: next_node_id.map(str::to_owned),
        next_invocation_key: next_invocation_key.map(str::to_owned),
        status: match (terminal, state.status) {
            (false, PlanTerminalStatus::Succeeded) => "running",
            (_, PlanTerminalStatus::Succeeded) => "succeeded",
            (_, PlanTerminalStatus::Failed) => "failed",
            (_, PlanTerminalStatus::Suspended) => "suspended",
            (_, PlanTerminalStatus::ReconciliationRequired) => "reconciliation_required",
        }
        .into(),
        approval_key: approval_key.map(str::to_owned),
        suspend_prompt: suspend_prompt.map(str::to_owned),
        checkpoint_digest: String::new(),
    }
    .seal()
}

async fn persist_checkpoint(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &RuntimeState,
    suspension: Option<&PlanSuspension>,
) -> Result<(), PlanRuntimeError> {
    let checkpoint = checkpoint_value(
        plan,
        request,
        state,
        suspension.map(|value| value.node_id.as_str()),
        suspension.map(|value| value.invocation_key.as_str()),
        suspension.map(|value| value.approval_key.as_str()),
        suspension.map(|value| value.prompt.as_str()),
        false,
    )
    .map_err(PlanRuntimeError::Contract)?;
    execution_log::append_executable_plan_checkpoint(
        pool,
        plan.company_id,
        &checkpoint,
        &request.actor,
    )
    .await?;
    Ok(())
}

async fn persist_suspension(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &RuntimeState,
    suspension: &PlanSuspension,
) -> Result<(), PlanRuntimeError> {
    let checkpoint = checkpoint_value(
        plan,
        request,
        state,
        Some(&suspension.node_id),
        Some(&suspension.invocation_key),
        Some(&suspension.approval_key),
        Some(&suspension.prompt),
        false,
    )
    .map_err(PlanRuntimeError::Contract)?;
    let journal_identity =
        workspace_publish_journal_identity(plan, request).map_err(PlanRuntimeError::Contract)?;
    let mut tx = pool.begin().await?;
    if let Some(identity) = &journal_identity {
        workspace_publish_journal::lock_workspace_publish_journal_tx(&mut tx, identity)
            .await
            .map_err(PlanRuntimeError::Contract)?;
    }
    execution_log::append_tx(
        &mut tx,
        request.task_id,
        plan.company_id,
        EXECUTABLE_PLAN_SUSPENDED_EVENT,
        &request.actor,
        json!({
            "planDigest": plan.plan_digest,
            "inputDigest": plan.input_digest,
            "runId": request.run_id,
            "nodeId": suspension.node_id,
            "invocationKey": suspension.invocation_key,
            "approvalKey": suspension.approval_key,
            "prompt": suspension.prompt,
        }),
    )
    .await?;
    if let Some(identity) = &journal_identity {
        workspace_publish_journal::append_workspace_publish_suspension_tx(
            &mut tx,
            identity,
            request.run_id,
            &request.actor,
            &checkpoint.checkpoint_digest,
        )
        .await
        .map_err(PlanRuntimeError::Contract)?;
    }
    execution_log::append_executable_plan_checkpoint_tx(
        &mut tx,
        plan.company_id,
        &checkpoint,
        &request.actor,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn persist_terminal(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    request: &ExecutablePlanRunRequest,
    state: &RuntimeState,
    output: &Value,
) -> Result<(), PlanRuntimeError> {
    let checkpoint = checkpoint_value(
        plan,
        request,
        state,
        state
            .suspension
            .as_ref()
            .map(|value| value.node_id.as_str()),
        state
            .suspension
            .as_ref()
            .map(|value| value.invocation_key.as_str()),
        state
            .suspension
            .as_ref()
            .map(|value| value.approval_key.as_str()),
        state.suspension.as_ref().map(|value| value.prompt.as_str()),
        true,
    )
    .map_err(PlanRuntimeError::Contract)?;
    let journal_identity =
        workspace_publish_journal_identity(plan, request).map_err(PlanRuntimeError::Contract)?;
    let journal_terminal_status = match state.status {
        PlanTerminalStatus::Succeeded => WorkspacePublishJournalTerminalStatus::Succeeded,
        PlanTerminalStatus::Failed => WorkspacePublishJournalTerminalStatus::Failed,
        PlanTerminalStatus::ReconciliationRequired => {
            WorkspacePublishJournalTerminalStatus::ReconciliationRequired
        }
        PlanTerminalStatus::Suspended => {
            return Err(PlanRuntimeError::Contract(
                "a suspended executable plan must persist a suspension, not a terminal journal"
                    .into(),
            ));
        }
    };
    let mut tx = pool.begin().await?;
    if let Some(identity) = &journal_identity {
        workspace_publish_journal::lock_workspace_publish_journal_tx(&mut tx, identity)
            .await
            .map_err(PlanRuntimeError::Contract)?;
    }
    execution_log::append_tx(
        &mut tx,
        request.task_id,
        plan.company_id,
        EXECUTABLE_PLAN_TERMINAL_EVENT,
        &request.actor,
        json!({
            "planDigest": plan.plan_digest,
            "inputDigest": plan.input_digest,
            "runId": request.run_id,
            "status": state.status,
            // The terminal record exposes the chosen publication semantics.
            // Journaled plans additionally append their own receipt-linked
            // reconciliation disposition below; neither path calls a
            // multi-file result globally atomic.
            "workspacePublish": &plan.workspace_publish,
            "workspaceJournalId": journal_identity.as_ref().map(|identity| &identity.journal_id),
            "output": output,
            "completedNodeIds": state.completed_node_ids,
            "bindings": state.bindings_value(),
        }),
    )
    .await?;
    if let Some(identity) = &journal_identity {
        workspace_publish_journal::append_workspace_publish_terminal_tx(
            &mut tx,
            identity,
            request.run_id,
            &request.actor,
            journal_terminal_status,
        )
        .await
        .map_err(PlanRuntimeError::Contract)?;
    }
    execution_log::append_executable_plan_checkpoint_tx(
        &mut tx,
        plan.company_id,
        &checkpoint,
        &request.actor,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

fn sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn validate_runtime_digest(field: &str, value: &str) -> Result<(), String> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(format!("{field} must be a sha256 digest"));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("{field} must be a 64-character sha256 digest"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_api_contract::{EffectClass, ExecutablePlanNode, WorkspacePublishSemantics};

    #[derive(Clone)]
    struct ChildPlanExecutor {
        child: ExecutablePlanV1,
    }

    struct JournalWorkspaceExecutor;

    #[async_trait::async_trait]
    impl ExecutablePlanEffectExecutor for JournalWorkspaceExecutor {
        async fn execute_company_op(
            &self,
            _operation: CompanyOp,
        ) -> Result<CompanyOpReceipt, String> {
            Err("company operations are not used by this test executor".into())
        }

        async fn execute_workspace_effect(
            &self,
            effect: WorkspaceEffect,
        ) -> Result<WorkspaceEffectReceipt, String> {
            let operation = effect.kind();
            let effect_id = effect.effect_id;
            let request_digest = effect.request_digest;
            let authority = effect.authority;
            let declared_write_set = effect.declared_write_set;
            Ok(WorkspaceEffectReceipt {
                schema: super::super::workspace_effect::WORKSPACE_EFFECT_RECEIPT_SCHEMA_V1.into(),
                effect_id,
                request_digest,
                authority,
                operation,
                declared_write_set,
                status: super::super::workspace_effect::WorkspaceEffectStatus::Published,
                pre_digest: None,
                post_digest: Some(format!("sha256:{}", "a".repeat(64))),
                proof: None,
                lease: None,
                leases: Vec::new(),
                created: Some(true),
                output: Some(json!({"published": true})),
                failure: None,
                receipt_persisted: true,
                receipt_digest: format!("sha256:{}", "b".repeat(64)),
                receipt_event_id: Some(Uuid::new_v4()),
            })
        }
    }

    #[async_trait::async_trait]
    impl ExecutablePlanEffectExecutor for ChildPlanExecutor {
        async fn execute_company_op(
            &self,
            _operation: CompanyOp,
        ) -> Result<CompanyOpReceipt, String> {
            Err("company operations are not used by this test executor".into())
        }

        async fn execute_workspace_effect(
            &self,
            _effect: WorkspaceEffect,
        ) -> Result<WorkspaceEffectReceipt, String> {
            Err("workspace effects are not used by this test executor".into())
        }

        async fn resolve_child_plan(
            &self,
            _company_id: Uuid,
            plan_digest: &str,
        ) -> Result<ExecutablePlanV1, String> {
            if plan_digest == self.child.plan_digest {
                Ok(self.child.clone())
            } else {
                Err("unexpected child-plan digest".into())
            }
        }
    }

    async fn seed_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Executable plan task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    #[test]
    fn checkpoint_digest_excludes_only_the_digest_field() {
        let checkpoint = ExecutablePlanCheckpointV1 {
            schema: execution_log::EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1.into(),
            plan_digest: format!("sha256:{}", "a".repeat(64)),
            input_digest: format!("sha256:{}", "b".repeat(64)),
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            completed_node_ids: vec!["b".into(), "a".into()],
            completed_node_outputs: BTreeMap::from([
                ("a".into(), json!({"result": 1})),
                ("b".into(), json!({"result": 2})),
            ]),
            bindings: json!({"inputs": {}}),
            next_node_id: None,
            next_invocation_key: None,
            status: "running".into(),
            approval_key: None,
            suspend_prompt: None,
            checkpoint_digest: String::new(),
        }
        .seal()
        .unwrap();
        checkpoint.validate().unwrap();
        assert_eq!(checkpoint.completed_node_ids, ["a", "b"]);
    }

    #[test]
    fn child_receipt_set_is_canonical_over_task_event_evidence() {
        let digest = |byte: char| format!("sha256:{}", byte.to_string().repeat(64));
        let receipt_set = ChildPlanReceiptSetV1 {
            schema: CHILD_PLAN_RECEIPT_SET_SCHEMA_V1.into(),
            plan_digest: digest('a'),
            input_digest: digest('b'),
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            entries: vec![ChildPlanReceiptSetEntryV1 {
                evidence_event_id: Uuid::new_v4(),
                evidence_event_sequence: 7,
                evidence_id: Uuid::new_v4(),
                evidence_digest: digest('c'),
                invocation_key: "invocation-a".into(),
                settled_receipt_digest: Some(digest('d')),
            }],
            receipt_set_digest: String::new(),
        }
        .seal()
        .expect("receipt set");
        receipt_set.validate().expect("receipt set integrity");
    }

    #[test]
    fn run_request_has_bounded_defaults() {
        let request = ExecutablePlanRunRequest::new(Uuid::new_v4(), Uuid::new_v4(), "worker:test");
        assert_eq!(request.evaluator_limits.max_collection_items, 10);
        let _ = ExecutablePlanNode::Let {
            node_id: "noop".into(),
            binding: "x".into(),
            value: hsm_api_contract::PlanExpression::Literal { value: Value::Null },
        };
        let _ = (
            EffectClass::ReadOnly,
            WorkspacePublishSemantics::ExplicitlyPartial,
        );
    }

    #[test]
    fn fanout_occurrences_get_distinct_stable_effect_identities() {
        let root = InvocationPath::root();
        let first = root.for_each_item("close-stale", 0).key_for("close-issue");
        let second = root.for_each_item("close-stale", 1).key_for("close-issue");
        let base = Uuid::from_u128(42);

        assert_ne!(first, second, "each bounded item is a separate occurrence");
        assert_ne!(
            derive_invocation_uuid(base, &first),
            derive_invocation_uuid(base, &second),
            "each occurrence must cross the effect boundary with its own identity"
        );
        assert_eq!(
            derive_invocation_uuid(base, &first),
            derive_invocation_uuid(base, &first),
            "a resume must materialize the same occurrence identity"
        );
    }

    #[test]
    fn a_completed_leaf_restores_its_declared_binding() {
        let node = ExecutablePlanNode::Let {
            node_id: "load-answer".into(),
            binding: "answer".into(),
            value: hsm_api_contract::PlanExpression::Literal { value: json!(42) },
        };
        let mut state = RuntimeState {
            bindings: BTreeMap::new(),
            completed_node_ids: BTreeSet::new(),
            completed_node_outputs: BTreeMap::new(),
            status: PlanTerminalStatus::Succeeded,
            suspension: None,
            resume_approval_available: false,
            resume_target_invocation_key: None,
        };

        restore_completed_node_bindings(&node, &mut state, &json!(42)).expect("restore");
        assert_eq!(state.bindings.get("answer"), Some(&json!(42)));
    }

    #[test]
    fn child_plan_refuses_inputs_that_do_not_match_its_sealed_envelope() {
        let child = ExecutablePlanV1::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            None,
            json!({"issue": 7}),
            ExecutablePlanNode::Let {
                node_id: "child-output".into(),
                binding: "answer".into(),
                value: hsm_api_contract::PlanExpression::Literal { value: json!(true) },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("sealed child");

        assert!(matches!(
            validate_resolved_child_plan(
                &child.plan_digest,
                child.company_id,
                Uuid::new_v4(),
                &child,
                &json!({"issue": 8}),
            ),
            Err(NodeError::Contract(message)) if message.contains("exactly match")
        ));
    }

    #[test]
    fn child_plan_cannot_cross_the_parent_company_boundary() {
        let child = ExecutablePlanV1::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            None,
            json!({}),
            ExecutablePlanNode::Let {
                node_id: "child-output".into(),
                binding: "answer".into(),
                value: hsm_api_contract::PlanExpression::Literal { value: json!(true) },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("sealed child");

        assert!(matches!(
            validate_resolved_child_plan(
                &child.plan_digest,
                Uuid::new_v4(),
                Uuid::new_v4(),
                &child,
                &json!({}),
            ),
            Err(NodeError::Contract(message)) if message.contains("company scope")
        ));
    }

    #[test]
    fn restored_child_result_exposes_only_the_child_output() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let child = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Let {
                node_id: "child-output".into(),
                binding: "answer".into(),
                value: hsm_api_contract::PlanExpression::Literal { value: json!(true) },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("sealed child");
        let checkpoint = ExecutablePlanCheckpointV1 {
            schema: execution_log::EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1.into(),
            plan_digest: child.plan_digest.clone(),
            input_digest: child.input_digest.clone(),
            task_id,
            run_id,
            completed_node_ids: Vec::new(),
            completed_node_outputs: BTreeMap::new(),
            bindings: json!({"inputs": {}, "answer": true, "__plan_output": true}),
            next_node_id: None,
            next_invocation_key: None,
            status: "succeeded".into(),
            approval_key: None,
            suspend_prompt: None,
            checkpoint_digest: String::new(),
        }
        .seal()
        .expect("terminal checkpoint");
        let request = ExecutablePlanRunRequest::new(task_id, run_id, "worker:test");

        let restored = child_result_from_terminal_checkpoint(&child, &request, &checkpoint)
            .expect("restored child result");
        assert_eq!(restored.status, PlanTerminalStatus::Succeeded);
        assert_eq!(restored.output, json!(true));
        assert_eq!(restored.bindings.get("answer"), Some(&json!(true)));
        assert!(!restored.bindings.contains_key("__plan_output"));
    }

    async fn assert_each_loop_occurrence_requires_approval(pool: PgPool, child_gate: bool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("loop-approval-{}", Uuid::new_v4())).await;
        let gate = ExecutablePlanNode::Suspend {
            node_id: "gate".into(),
            approval_key: "owner".into(),
            prompt: "Approve this item".into(),
            result_binding: None,
        };
        let child = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            gate.clone(),
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("child gate");
        let body = if child_gate {
            ExecutablePlanNode::ChildPlan {
                node_id: "child-gate".into(),
                plan_digest: child.plan_digest.clone(),
                inputs: hsm_api_contract::PlanExpression::Literal { value: json!({}) },
                result_binding: None,
            }
        } else {
            gate
        };
        let gate_node_id = body.node_id().to_owned();
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::ForEach {
                node_id: "items".into(),
                items: hsm_api_contract::PlanExpression::Literal {
                    value: json!([1, 2]),
                },
                binder: "item".into(),
                body: Box::new(body),
                max_items: 2,
                max_concurrency: 2,
                result_binding: None,
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("loop plan");
        let executor = ChildPlanExecutor { child };
        let mut request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        let first = execute_executable_plan(&pool, &plan, &request, &executor)
            .await
            .expect("initial suspension");
        assert_eq!(first.status, PlanTerminalStatus::Suspended);
        let first_key = InvocationPath::root()
            .for_each_item("items", 0)
            .key_for(&gate_node_id);
        let second_key = InvocationPath::root()
            .for_each_item("items", 1)
            .key_for(&gate_node_id);
        assert_eq!(first.suspension.unwrap().invocation_key, first_key);

        request.resume_approval = Some(PlanResumeApproval {
            approval_key: "owner".into(),
            value: json!("first approval"),
        });
        let second = resume_executable_plan(&pool, &plan, request.clone(), &executor)
            .await
            .expect("one approved occurrence");
        assert_eq!(
            second.status,
            PlanTerminalStatus::Suspended,
            "one approval must not release every concurrent occurrence of the same node"
        );
        assert_eq!(second.suspension.unwrap().invocation_key, second_key);
        assert!(second.completed_node_ids.contains(&first_key));
        assert!(!second.completed_node_ids.contains(&second_key));

        request.resume_approval.as_mut().unwrap().value = json!("second approval");
        let done = resume_executable_plan(&pool, &plan, request, &executor)
            .await
            .expect("separately approved second occurrence");
        assert_eq!(done.status, PlanTerminalStatus::Succeeded);
        assert_eq!(done.output, json!(["first approval", "second approval"]));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_loop_gates_consume_separate_occurrence_approvals(pool: PgPool) {
        assert_each_loop_occurrence_requires_approval(pool, false).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_child_gates_receive_only_the_target_occurrence_approval(pool: PgPool) {
        assert_each_loop_occurrence_requires_approval(pool, true).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn legacy_unscoped_suspension_requires_reconciliation_without_checkpoint(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("legacy-suspend-{}", Uuid::new_v4())).await;
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Suspend {
                node_id: "gate".into(),
                approval_key: "owner".into(),
                prompt: "Approve this step".into(),
                result_binding: None,
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("plan");
        let run_id = Uuid::new_v4();
        execution_log::append(
            &pool,
            task_id,
            company_id,
            execution_log::EXECUTABLE_PLAN_EFFECT_STARTED_EVENT,
            "worker:test",
            json!({"kind":"runtime","protocol":1,"planDigest":plan.plan_digest,
                "inputDigest":plan.input_digest,"runId":run_id}),
        )
        .await
        .expect("runtime admission");
        execution_log::append(
            &pool,
            task_id,
            company_id,
            EXECUTABLE_PLAN_SUSPENDED_EVENT,
            "worker:test",
            json!({"nodeId":"gate","approvalKey":"owner","prompt":"Approve this step",
                "checkpointDigest":canonical_input_digest(&json!({}))}),
        )
        .await
        .expect("legacy suspension");
        let error = replay_executable_plan(&pool, &plan, task_id, run_id)
            .await
            .expect_err("an unattributable suspension must not disappear during replay");
        assert!(
            matches!(error, PlanRuntimeError::Contract(message) if message.contains("reconciliation required"))
        );
        assert!(
            replay_executable_plan(&pool, &plan, task_id, Uuid::new_v4())
                .await
                .expect("unadmitted run lookup")
                .is_none(),
            "legacy rows must not claim authority over an unrelated unadmitted run"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn child_suspension_projects_to_the_parent_and_consumes_one_bound_approval(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("child-suspend-{}", Uuid::new_v4())).await;
        let child = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Suspend {
                node_id: "child-gate".into(),
                approval_key: "approve-child".into(),
                prompt: "Approve the child".into(),
                result_binding: Some("approved".into()),
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("child plan");
        let parent = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::ChildPlan {
                node_id: "run-child".into(),
                plan_digest: child.plan_digest.clone(),
                inputs: hsm_api_contract::PlanExpression::Literal { value: json!({}) },
                result_binding: Some("child_output".into()),
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("parent plan");
        let executor = ChildPlanExecutor {
            child: child.clone(),
        };
        let run_id = Uuid::new_v4();
        let request = ExecutablePlanRunRequest::new(task_id, run_id, "worker:test");

        let suspended = execute_executable_plan(&pool, &parent, &request, &executor)
            .await
            .expect("initial parent run");
        assert_eq!(suspended.status, PlanTerminalStatus::Suspended);
        assert_eq!(
            suspended
                .suspension
                .as_ref()
                .map(|suspension| suspension.node_id.as_str()),
            Some("run-child")
        );
        let mut resumed_request = request;
        resumed_request.resume_approval = Some(PlanResumeApproval {
            approval_key: "approve-child".into(),
            value: json!({"approvedBy": "operator:one"}),
        });

        let resumed = resume_executable_plan(&pool, &parent, resumed_request, &executor)
            .await
            .expect("resumed parent run");
        assert_eq!(resumed.status, PlanTerminalStatus::Succeeded);
        assert_eq!(resumed.output, json!({"approvedBy": "operator:one"}));
        assert_eq!(
            resumed.bindings.get("child_output"),
            Some(&json!({"approvedBy": "operator:one"}))
        );
        let child_terminal_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='executable_plan_terminal' AND payload->>'planDigest'=$3",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(&child.plan_digest)
        .fetch_one(&pool)
        .await
        .expect("child terminal count");
        assert_eq!(child_terminal_count, 1);
        let child_receipt_set: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events \
             WHERE company_id=$1 AND task_id=$2 \
               AND event_type='executable_plan_step_result' \
               AND payload->>'planDigest'=$3 AND payload->>'nodeId'='run-child' \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(&parent.plan_digest)
        .fetch_one(&pool)
        .await
        .expect("parent child receipt-set artifact");
        assert_eq!(
            child_receipt_set.0["output"]["childReceiptSet"]["schema"],
            CHILD_PLAN_RECEIPT_SET_SCHEMA_V1
        );
        assert!(
            child_receipt_set.0["output"]["childReceiptSet"]["receiptSetDigest"]
                .as_str()
                .is_some_and(|digest| digest.starts_with("sha256:"))
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn postgres_executor_resolves_a_registered_child_plan(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("registered-child-{}", Uuid::new_v4())).await;
        let child = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Let {
                node_id: "child-output".into(),
                binding: "answer".into(),
                value: hsm_api_contract::PlanExpression::Literal {
                    value: json!({"from": "registry"}),
                },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("child plan");
        super::super::executable_plan_store::register_executable_plan(
            &pool,
            &child,
            "agent:compiler",
        )
        .await
        .expect("register child plan");
        let parent = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::ChildPlan {
                node_id: "run-registered-child".into(),
                plan_digest: child.plan_digest.clone(),
                inputs: hsm_api_contract::PlanExpression::Literal { value: json!({}) },
                result_binding: Some("child_output".into()),
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("parent plan");
        let workspace = tempfile::tempdir().expect("workspace");
        let executor = PostgresWorkspaceEffectExecutor {
            pool: pool.clone(),
            workspace_root: workspace.path().to_owned(),
        };
        let mut request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        request.workspace_root = Some(workspace.path().to_owned());

        let result = execute_executable_plan(&pool, &parent, &request, &executor)
            .await
            .expect("parent execution");
        assert_eq!(result.status, PlanTerminalStatus::Succeeded);
        assert_eq!(result.output, json!({"from": "registry"}));
        assert_eq!(
            result.bindings.get("child_output"),
            Some(&json!({"from": "registry"}))
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_contract_failure_records_a_terminal_partial_frontier(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("runtime-contract-{}", Uuid::new_v4())).await;
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Parallel {
                node_id: "fanout".into(),
                branches: vec![
                    ExecutablePlanNode::Let {
                        node_id: "settled-branch".into(),
                        binding: "settled".into(),
                        value: hsm_api_contract::PlanExpression::Literal {
                            value: json!("published-before-peer-failure"),
                        },
                    },
                    ExecutablePlanNode::Let {
                        node_id: "invalid-branch".into(),
                        binding: "missing".into(),
                        value: hsm_api_contract::PlanExpression::Get {
                            value: Box::new(hsm_api_contract::PlanExpression::Ref {
                                name: "inputs".into(),
                            }),
                            key: "absent".into(),
                        },
                    },
                ],
                max_concurrency: 2,
                result_binding: None,
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("sealed plan");
        let run_id = Uuid::new_v4();
        let request = ExecutablePlanRunRequest::new(task_id, run_id, "worker:test");
        let executor = ChildPlanExecutor {
            child: plan.clone(),
        };

        let error = execute_executable_plan(&pool, &plan, &request, &executor)
            .await
            .expect_err("missing runtime input must fail the plan");
        assert!(matches!(
            error,
            PlanRuntimeError::Contract(message) if message.contains("missing_key")
        ));

        let terminal: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events \
             WHERE company_id=$1 AND task_id=$2 AND event_type='executable_plan_terminal' \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("durable terminal event");
        assert_eq!(terminal.0["status"], "failed");
        assert_eq!(terminal.0["workspacePublish"]["mode"], "explicitly_partial");
        assert!(terminal.0["output"]["error"]
            .as_str()
            .is_some_and(|message| message.contains("missing_key")));
        let settled_key = InvocationPath::root()
            .parallel_branch("fanout", 0)
            .key_for("settled-branch");
        assert!(terminal.0["completedNodeIds"]
            .as_array()
            .is_some_and(|ids| ids
                .iter()
                .any(|id| id.as_str() == Some(settled_key.as_str()))));
        let step_run_id: String = sqlx::query_scalar(
            "SELECT payload->>'runId' FROM task_events \
             WHERE company_id=$1 AND task_id=$2 AND event_type='executable_plan_step_result' \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("step result run identity");
        assert_eq!(step_run_id, run_id.to_string());

        let (_, checkpoint) = execution_log::latest_executable_plan_checkpoint(
            &pool,
            task_id,
            company_id,
            run_id,
            &plan.plan_digest,
        )
        .await
        .expect("terminal checkpoint query")
        .expect("terminal checkpoint");
        assert_eq!(checkpoint.status, "failed");
        assert!(checkpoint.completed_node_ids.contains(&settled_key));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn journaled_workspace_plan_records_partial_publish_for_reconciliation(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("journaled-plan-{}", Uuid::new_v4())).await;
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Sequence {
                node_id: "journaled-sequence".into(),
                steps: vec![
                    ExecutablePlanNode::WorkspaceEffect {
                        node_id: "write-first".into(),
                        effect_id: Uuid::new_v4(),
                        operation: hsm_api_contract::WorkspaceEffectOperation::Write {
                            path: "config/app.toml".into(),
                            content: "enabled = true\n".into(),
                            expected_file_digest: None,
                        },
                        result_binding: None,
                    },
                    ExecutablePlanNode::Let {
                        node_id: "missing-input".into(),
                        binding: "missing".into(),
                        value: hsm_api_contract::PlanExpression::Get {
                            value: Box::new(hsm_api_contract::PlanExpression::Ref {
                                name: "inputs".into(),
                            }),
                            key: "absent".into(),
                        },
                    },
                ],
            },
            WorkspacePublishSemantics::Journaled {
                journal_key: "write-config".into(),
            },
        )
        .expect("journaled plan");
        let workspace = tempfile::tempdir().expect("workspace");
        let run_id = Uuid::new_v4();
        let mut request = ExecutablePlanRunRequest::new(task_id, run_id, "worker:test");
        request.workspace_root = Some(workspace.path().to_owned());

        let error = execute_executable_plan(&pool, &plan, &request, &JournalWorkspaceExecutor)
            .await
            .expect_err("missing input must fail the journaled plan");
        assert!(matches!(
            error,
            PlanRuntimeError::Contract(message) if message.contains("missing_key")
        ));

        let journal_identity = workspace_publish_journal_identity(&plan, &request)
            .expect("journal identity")
            .expect("journaled plan identity");
        let projection =
            workspace_publish_journal::load_workspace_publish_journal(&pool, &journal_identity)
                .await
                .expect("journal projection")
                .expect("journal exists");
        assert_eq!(projection.published_write_count(), 1);
        assert_eq!(
            projection.status,
            super::super::workspace_publish_journal::WorkspacePublishJournalStatus::ReconciliationRequired
        );
        assert!(projection.needs_reconciliation());

        let terminal: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events \
             WHERE company_id=$1 AND task_id=$2 AND event_type='executable_plan_terminal' \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("plan terminal");
        assert_eq!(terminal.0["workspacePublish"]["mode"], "journaled");
        assert_eq!(
            terminal.0["workspacePublish"]["journal_key"],
            "write-config"
        );
        assert_eq!(
            terminal.0["workspaceJournalId"],
            journal_identity.journal_id.as_str()
        );

        let journal_event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM task_events \
             WHERE company_id=$1 AND task_id=$2 AND event_type='executable_plan_workspace_journal'",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("journal events");
        assert_eq!(
            journal_event_count, 3,
            "intent, receipt link, terminal disposition"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn scheduler_recovers_a_published_workspace_receipt_after_task_event_failure(
        pool: PgPool,
    ) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("workspace-recovery-{}", Uuid::new_v4())).await;
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::WorkspaceEffect {
                node_id: "write-once".into(),
                effect_id: Uuid::new_v4(),
                operation: hsm_api_contract::WorkspaceEffectOperation::Write {
                    path: "recovered.txt".into(),
                    content: "published once\n".into(),
                    expected_file_digest: None,
                },
                result_binding: None,
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("sealed workspace plan");
        let workspace = tempfile::tempdir().expect("workspace");
        let run_id = Uuid::new_v4();
        let mut request = ExecutablePlanRunRequest::new(task_id, run_id, "worker:test");
        request.workspace_root = Some(workspace.path().to_owned());
        let executor = PostgresWorkspaceEffectExecutor {
            pool: pool.clone(),
            workspace_root: workspace.path().to_owned(),
        };

        // Simulate a process loss at the exact gap: the workspace publisher
        // has committed its governance receipt, but the scheduler cannot
        // append its result/evidence/checkpoint transaction.
        sqlx::raw_sql(
            r#"CREATE FUNCTION fail_workspace_step_result() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   IF NEW.event_type = 'executable_plan_step_result' THEN
                       RAISE EXCEPTION 'forced workspace step result failure';
                   END IF;
                   RETURN NEW;
               END
               $$;
               CREATE TRIGGER fail_workspace_step_result
                   BEFORE INSERT ON task_events
                   FOR EACH ROW EXECUTE FUNCTION fail_workspace_step_result();"#,
        )
        .execute(&pool)
        .await
        .expect("install failing step-result trigger");

        let first = execute_executable_plan(&pool, &plan, &request, &executor)
            .await
            .expect_err("task-event persistence must interrupt the first run");
        assert!(matches!(first, PlanRuntimeError::Persistence(_)));
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("recovered.txt"))
                .expect("first publication"),
            "published once\n"
        );

        sqlx::raw_sql(
            "DROP TRIGGER fail_workspace_step_result ON task_events; \
             DROP FUNCTION fail_workspace_step_result();",
        )
        .execute(&pool)
        .await
        .expect("remove failing step-result trigger");

        let recovered = resume_executable_plan(
            &pool,
            &plan,
            request.clone(),
            &ChildPlanExecutor {
                child: plan.clone(),
            },
        )
        .await
        .expect("second run must recover the durable workspace receipt");
        assert_eq!(recovered.status, PlanTerminalStatus::Succeeded);
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("recovered.txt"))
                .expect("recovered publication"),
            "published once\n"
        );
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events \
             WHERE company_id=$1 AND subject_type='workspace_effect'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("workspace receipt count");
        assert_eq!(receipt_count, 1, "recovery must not republish the leaf");
        let evidence_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM task_events \
             WHERE company_id=$1 AND task_id=$2 \
               AND event_type='executable_plan_step_evidence' \
               AND payload->>'planDigest'=$3",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(&plan.plan_digest)
        .fetch_one(&pool)
        .await
        .expect("recovered step evidence");
        assert_eq!(evidence_count, 1);
    }

    struct LostEffectOutcome(std::sync::atomic::AtomicUsize);

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn running_plan_restores_settled_steps_after_checkpoint_deletion(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("partial-plan-{}", Uuid::new_v4())).await;
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Sequence {
                node_id: "root".into(),
                steps: vec![
                    ExecutablePlanNode::Let {
                        node_id: "first".into(),
                        binding: "answer".into(),
                        value: hsm_api_contract::PlanExpression::Literal { value: json!(42) },
                    },
                    ExecutablePlanNode::Let {
                        node_id: "second".into(),
                        binding: "restored".into(),
                        value: hsm_api_contract::PlanExpression::Ref {
                            name: "answer".into(),
                        },
                    },
                ],
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();
        let request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        let executor = ChildPlanExecutor {
            child: plan.clone(),
        };
        sqlx::raw_sql("CREATE FUNCTION lose_second_step() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.event_type='executable_plan_step_result' AND NEW.payload->>'nodeId'='second'
            THEN RAISE EXCEPTION 'second step unavailable'; END IF; RETURN NEW; END $$;
            CREATE TRIGGER lose_second_step BEFORE INSERT ON task_events FOR EACH ROW EXECUTE FUNCTION lose_second_step();")
            .execute(&pool).await.unwrap();
        assert!(matches!(
            execute_executable_plan(&pool, &plan, &request, &executor).await,
            Err(PlanRuntimeError::Persistence(_))
        ));
        sqlx::raw_sql(
            "DROP TRIGGER lose_second_step ON task_events; DROP FUNCTION lose_second_step();",
        )
        .execute(&pool)
        .await
        .unwrap();
        // Checkpoints are disposable. Remove only the derived rows in this
        // isolated test database; leave admissions, results, and evidence intact.
        sqlx::raw_sql(
            "ALTER TABLE task_events DISABLE TRIGGER USER;
            DELETE FROM task_events WHERE event_type='executable_plan_checkpoint';
            ALTER TABLE task_events ENABLE TRIGGER USER;",
        )
        .execute(&pool)
        .await
        .unwrap();
        let result = resume_executable_plan(&pool, &plan, request, &executor)
            .await
            .unwrap();
        assert_eq!(result.status, PlanTerminalStatus::Succeeded);
        assert_eq!(result.bindings["restored"], 42);
        let first_results: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1
            AND event_type='executable_plan_step_result' AND payload->>'nodeId'='first'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            first_results, 1,
            "the settled node must be reused, not executed again"
        );
    }

    #[async_trait::async_trait]
    impl ExecutablePlanEffectExecutor for LostEffectOutcome {
        async fn execute_company_op(&self, _: CompanyOp) -> Result<CompanyOpReceipt, String> {
            Err("unused company operation".into())
        }
        async fn execute_workspace_effect(
            &self,
            _: WorkspaceEffect,
        ) -> Result<WorkspaceEffectReceipt, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("effect connection lost without a receipt".into())
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn running_plan_never_replays_a_started_effect_without_a_receipt(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("uncertain-plan-{}", Uuid::new_v4())).await;
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::WorkspaceEffect {
                node_id: "uncertain-write".into(),
                effect_id: Uuid::new_v4(),
                operation: hsm_api_contract::WorkspaceEffectOperation::Write {
                    path: "uncertain.txt".into(),
                    content: "once".into(),
                    expected_file_digest: None,
                },
                result_binding: None,
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let mut request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        request.workspace_root = Some(workspace.path().to_owned());
        let executor = LostEffectOutcome(std::sync::atomic::AtomicUsize::new(0));
        // Lose terminal persistence after effect dispatch: only the running
        // checkpoint and durable start survive the interrupted execution.
        sqlx::raw_sql("CREATE FUNCTION lose_plan_terminal() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.event_type='executable_plan_terminal' THEN RAISE EXCEPTION 'terminal unavailable'; END IF;
            RETURN NEW; END $$; CREATE TRIGGER lose_plan_terminal BEFORE INSERT ON task_events
            FOR EACH ROW EXECUTE FUNCTION lose_plan_terminal();").execute(&pool).await.unwrap();
        assert!(matches!(
            execute_executable_plan(&pool, &plan, &request, &executor).await,
            Err(PlanRuntimeError::Persistence(_))
        ));
        sqlx::raw_sql(
            "DROP TRIGGER lose_plan_terminal ON task_events; DROP FUNCTION lose_plan_terminal();",
        )
        .execute(&pool)
        .await
        .unwrap();
        let recovered = resume_executable_plan(&pool, &plan, request, &executor)
            .await
            .unwrap();
        assert_eq!(recovered.status, PlanTerminalStatus::ReconciliationRequired);
        assert_eq!(
            executor.0.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "uncertain started effects must never reach their adapter twice"
        );
        assert!(recovered.output.to_string().contains("never replayed"));
    }

    /// CompanyOp adapter that settles one scripted outcome per attempt and
    /// records which materialized op it was asked to run, and when.
    struct ScriptedCompanyOps {
        outcomes: std::sync::Mutex<std::collections::VecDeque<Result<CompanyOpStatus, String>>>,
        class: FailureClass,
        calls: std::sync::Mutex<Vec<(Uuid, DateTime<Utc>)>>,
    }

    impl ScriptedCompanyOps {
        fn new(
            class: FailureClass,
            outcomes: impl IntoIterator<Item = Result<CompanyOpStatus, String>>,
        ) -> Self {
            Self {
                outcomes: std::sync::Mutex::new(outcomes.into_iter().collect()),
                class,
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<(Uuid, DateTime<Utc>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl ExecutablePlanEffectExecutor for ScriptedCompanyOps {
        async fn execute_company_op(
            &self,
            operation: CompanyOp,
        ) -> Result<CompanyOpReceipt, String> {
            self.calls
                .lock()
                .unwrap()
                .push((operation.op_id, Utc::now()));
            let status = self
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(CompanyOpStatus::Failed))?;
            let output = json!({"opId": operation.op_id});
            Ok(CompanyOpReceipt {
                schema: hsm_api_contract::COMPANY_OP_RECEIPT_SCHEMA.into(),
                receipt_id: Uuid::new_v4(),
                plan_digest: format!("sha256:{}", "c".repeat(64)),
                op_id: operation.op_id,
                kind: operation.kind,
                status,
                output_digest: canonical_input_digest(&output),
                output,
                authority_grant_digest: None,
                occurred_at: Utc::now(),
            })
        }

        async fn execute_workspace_effect(
            &self,
            _: WorkspaceEffect,
        ) -> Result<WorkspaceEffectReceipt, String> {
            Err("workspace effects are not used by this test executor".into())
        }

        fn classify_company_op_failure(&self, _: &CompanyOpReceipt) -> FailureClass {
            self.class
        }
    }

    fn retrying_call_plan(
        company_id: Uuid,
        task_id: Uuid,
        retry: Option<ExecutablePlanRetryPolicy>,
    ) -> ExecutablePlanV1 {
        ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Call {
                node_id: "send".into(),
                call: hsm_api_contract::ExecutablePlanCall {
                    op_id: Uuid::new_v4(),
                    capability: "github.issue.close".into(),
                    effect: EffectClass::ExternalMutation,
                    arguments: hsm_api_contract::PlanExpression::Object {
                        fields: BTreeMap::new(),
                    },
                    result_binding: Some("sent".into()),
                    retry,
                },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("retrying plan")
    }

    fn retry_policy(
        max_attempts: u8,
        initial_backoff_ms: u32,
        max_backoff_ms: u32,
        backoff_multiplier: u8,
    ) -> Option<ExecutablePlanRetryPolicy> {
        Some(ExecutablePlanRetryPolicy {
            max_attempts,
            initial_backoff_ms,
            max_backoff_ms,
            backoff_multiplier,
            retryable: None,
        })
    }

    async fn retry_records(pool: &PgPool, task_id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1
             AND event_type='executable_plan_step_retry_scheduled' ORDER BY seq",
        )
        .bind(task_id)
        .fetch_all(pool)
        .await
        .expect("retry records")
    }

    // Exhaust the observable traces of a three-attempt call. Only a plain
    // transient failure can extend a trace, and exhaustion is terminal.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn plan_properties_execution_and_replay_agree_after_retries(pool: PgPool) {
        const LIMIT: u8 = 3;
        for failures in 0..LIMIT {
            for (last, expected) in [
                (CompanyOpStatus::Succeeded, PlanTerminalStatus::Succeeded),
                (
                    CompanyOpStatus::VerificationFailed,
                    PlanTerminalStatus::Failed,
                ),
                (
                    CompanyOpStatus::ReconciliationRequired,
                    PlanTerminalStatus::ReconciliationRequired,
                ),
                (CompanyOpStatus::Failed, PlanTerminalStatus::Failed),
            ] {
                if last == CompanyOpStatus::Failed && failures + 1 < LIMIT {
                    continue;
                }
                let case = format!("retry-{failures}-{last:?}").to_lowercase();
                let (company, task) = seed_task(&pool, &case).await;
                let plan = retrying_call_plan(company, task, retry_policy(LIMIT, 1, 1, 1));
                let request = ExecutablePlanRunRequest::new(task, Uuid::new_v4(), "worker:test");
                let mut outcomes = vec![Ok(CompanyOpStatus::Failed); usize::from(failures)];
                outcomes.push(Ok(last));
                let executor = ScriptedCompanyOps::new(FailureClass::Transient, outcomes);
                let live = execute_executable_plan(&pool, &plan, &request, &executor)
                    .await
                    .expect(&case);
                let calls = executor.calls();
                assert_eq!(live.status, expected, "{case}");
                assert_eq!(calls.len(), usize::from(failures) + 1, "{case}");
                assert_eq!(
                    calls
                        .iter()
                        .map(|(id, _)| id)
                        .collect::<BTreeSet<_>>()
                        .len(),
                    calls.len(),
                    "{case}: repeated operation"
                );
                assert_eq!(
                    retry_records(&pool, task).await.len(),
                    usize::from(failures),
                    "{case}"
                );
                let key = InvocationPath::root().key_for("send");
                let output = json!({"opId":calls.last().unwrap().0});
                assert_eq!(live.bindings["sent"], output, "{case}");
                assert_eq!(live.completed_node_ids, [key.clone()], "{case}");
                let replay = replay_executable_plan(&pool, &plan, task, request.run_id)
                    .await
                    .expect(&case)
                    .expect("admitted history");
                assert_eq!(json!(replay.status), json!(expected), "{case}");
                assert_eq!(replay.completed_node_ids, live.completed_node_ids, "{case}");
                assert_eq!(
                    replay.completed_node_outputs,
                    BTreeMap::from([(key, output)]),
                    "{case}"
                );
                assert_eq!(replay.bindings["__plan_output"], live.output, "{case}");
                assert_eq!(replay.bindings["sent"], live.bindings["sent"], "{case}");
                assert!(
                    resume_executable_plan(&pool, &plan, request, &executor)
                        .await
                        .is_err(),
                    "{case}"
                );
                assert_eq!(executor.calls(), calls, "{case}: resumed a terminal effect");
            }
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn declared_retry_reruns_a_failed_call_with_capped_exponential_backoff(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("retry-plan-{}", Uuid::new_v4())).await;
        // 5 ms, then 5*3=15 capped to 12, then 12.
        let plan = retrying_call_plan(company_id, task_id, retry_policy(4, 5, 12, 3));
        let request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        let executor = ScriptedCompanyOps::new(
            FailureClass::Transient,
            [
                Ok(CompanyOpStatus::Failed),
                Ok(CompanyOpStatus::Failed),
                Ok(CompanyOpStatus::Failed),
                Ok(CompanyOpStatus::Succeeded),
            ],
        );

        let result = execute_executable_plan(&pool, &plan, &request, &executor)
            .await
            .expect("retried plan");

        assert_eq!(result.status, PlanTerminalStatus::Succeeded);
        let calls = executor.calls();
        assert_eq!(calls.len(), 4, "one adapter call per declared attempt");
        assert_eq!(
            calls
                .iter()
                .map(|(op, _)| *op)
                .collect::<BTreeSet<_>>()
                .len(),
            4,
            "every attempt is a distinct materialized operation"
        );
        assert_eq!(
            result.bindings["sent"],
            json!({"opId": calls[3].0}),
            "only the successful attempt binds its output"
        );
        let records = retry_records(&pool, task_id).await;
        assert_eq!(
            records
                .iter()
                .map(|record| (record["attempt"].clone(), record["backoffMs"].clone()))
                .collect::<Vec<_>>(),
            vec![
                (json!(1), json!(5)),
                (json!(2), json!(12)),
                (json!(3), json!(12)),
            ],
            "backoff grows exponentially and stops at the declared cap"
        );
        for (record, (_, called_at)) in records.iter().zip(&calls[1..]) {
            let not_before = DateTime::parse_from_rfc3339(record["notBefore"].as_str().unwrap())
                .unwrap()
                .with_timezone(&Utc);
            assert!(
                *called_at >= not_before,
                "an attempt started before its backoff elapsed"
            );
        }
        let replayed = replay_executable_plan(&pool, &plan, task_id, request.run_id)
            .await
            .expect("replay")
            .expect("history");
        assert_eq!(
            replayed.status, "succeeded",
            "the event fold accepts failed attempts that a retry superseded"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn retry_attempts_survive_a_crash_without_reset_or_double_count(pool: PgPool) {
        let (company_id, task_id) =
            seed_task(&pool, &format!("retry-crash-{}", Uuid::new_v4())).await;
        let plan = retrying_call_plan(company_id, task_id, retry_policy(3, 20, 20, 2));
        let request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        let executor = ScriptedCompanyOps::new(FailureClass::Transient, []);
        let second_attempt =
            plan_attempt_invocation_key(&InvocationPath::root().key_for("send"), 2);
        // The process dies after attempt 1 failed and its retry was recorded,
        // before attempt 2 could claim its start.
        sqlx::raw_sql(&format!(
            "CREATE FUNCTION lose_second_attempt() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.event_type='executable_plan_effect_started'
              AND NEW.payload->>'invocationKey'='{second_attempt}'
            THEN RAISE EXCEPTION 'scheduler died'; END IF; RETURN NEW; END $$;
            CREATE TRIGGER lose_second_attempt BEFORE INSERT ON task_events
            FOR EACH ROW EXECUTE FUNCTION lose_second_attempt();"
        ))
        .execute(&pool)
        .await
        .unwrap();
        assert!(matches!(
            execute_executable_plan(&pool, &plan, &request, &executor).await,
            Err(PlanRuntimeError::Persistence(_))
        ));
        assert_eq!(executor.calls().len(), 1);
        sqlx::raw_sql(
            "DROP TRIGGER lose_second_attempt ON task_events; DROP FUNCTION lose_second_attempt();",
        )
        .execute(&pool)
        .await
        .unwrap();

        let resumed = resume_executable_plan(&pool, &plan, request, &executor)
            .await
            .expect("resume");

        assert_eq!(resumed.status, PlanTerminalStatus::Failed);
        assert_eq!(
            executor.calls().len(),
            3,
            "resume continues at attempt 2 and stops at the ceiling of 3"
        );
        assert!(
            resumed
                .output
                .to_string()
                .contains("gave up after attempt 3 of 3"),
            "{}",
            resumed.output
        );
        let records = retry_records(&pool, task_id).await;
        assert_eq!(
            records
                .iter()
                .map(|r| r["attempt"].clone())
                .collect::<Vec<_>>(),
            vec![json!(1), json!(2)]
        );
        let first_not_before =
            DateTime::parse_from_rfc3339(records[0]["notBefore"].as_str().unwrap()).unwrap();
        assert!(
            executor.calls()[1].1 >= first_not_before,
            "the resumed attempt honours the wait its predecessor scheduled"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn retry_never_reruns_an_attempt_whose_effect_may_have_landed(pool: PgPool) {
        for (label, class, outcome, expected) in [
            (
                "adapter error without a receipt",
                FailureClass::Transient,
                Err("connection lost after dispatch".to_string()),
                PlanTerminalStatus::ReconciliationRequired,
            ),
            (
                "verification failure",
                FailureClass::Transient,
                Ok(CompanyOpStatus::VerificationFailed),
                PlanTerminalStatus::Failed,
            ),
            (
                "reconciliation-required receipt",
                FailureClass::Transient,
                Ok(CompanyOpStatus::ReconciliationRequired),
                PlanTerminalStatus::ReconciliationRequired,
            ),
            (
                "unclassified failure",
                FailureClass::Permanent,
                Ok(CompanyOpStatus::Failed),
                PlanTerminalStatus::Failed,
            ),
        ] {
            let (company_id, task_id) =
                seed_task(&pool, &format!("retry-landed-{}", Uuid::new_v4())).await;
            let plan = retrying_call_plan(company_id, task_id, retry_policy(3, 1, 1, 2));
            let request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
            let executor = ScriptedCompanyOps::new(class, [outcome]);
            let result = execute_executable_plan(&pool, &plan, &request, &executor)
                .await
                .expect(label);
            assert_eq!(result.status, expected, "{label}");
            assert_eq!(executor.calls().len(), 1, "{label} must not be retried");
            assert!(retry_records(&pool, task_id).await.is_empty(), "{label}");
        }

        // A retryable failure whose settlement never committed is uncertain:
        // resume must not dispatch that attempt again.
        let (company_id, task_id) =
            seed_task(&pool, &format!("retry-unsettled-{}", Uuid::new_v4())).await;
        let plan = retrying_call_plan(company_id, task_id, retry_policy(3, 1, 1, 2));
        let request = ExecutablePlanRunRequest::new(task_id, Uuid::new_v4(), "worker:test");
        let executor = ScriptedCompanyOps::new(FailureClass::Transient, []);
        let second_attempt =
            plan_attempt_invocation_key(&InvocationPath::root().key_for("send"), 2);
        sqlx::raw_sql(&format!(
            "CREATE FUNCTION lose_second_settlement() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.event_type='executable_plan_step_result'
              AND NEW.payload->>'invocationKey'='{second_attempt}'
            THEN RAISE EXCEPTION 'settlement lost'; END IF; RETURN NEW; END $$;
            CREATE TRIGGER lose_second_settlement BEFORE INSERT ON task_events
            FOR EACH ROW EXECUTE FUNCTION lose_second_settlement();"
        ))
        .execute(&pool)
        .await
        .unwrap();
        assert!(matches!(
            execute_executable_plan(&pool, &plan, &request, &executor).await,
            Err(PlanRuntimeError::Persistence(_))
        ));
        sqlx::raw_sql(
            "DROP TRIGGER lose_second_settlement ON task_events; DROP FUNCTION lose_second_settlement();",
        )
        .execute(&pool)
        .await
        .unwrap();
        let resumed = resume_executable_plan(&pool, &plan, request, &executor)
            .await
            .expect("resume");
        assert_eq!(resumed.status, PlanTerminalStatus::ReconciliationRequired);
        assert_eq!(
            executor.calls().len(),
            2,
            "a dispatched attempt without settled evidence is never dispatched again"
        );
    }

    #[test]
    fn supplied_terminal_checkpoint_is_refused_before_resume() {
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let company_id = Uuid::new_v4();
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            Some(task_id),
            json!({}),
            ExecutablePlanNode::Let {
                node_id: "noop".into(),
                binding: "answer".into(),
                value: hsm_api_contract::PlanExpression::Literal { value: json!(true) },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("plan");
        let checkpoint = ExecutablePlanCheckpointV1 {
            schema: execution_log::EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1.into(),
            plan_digest: plan.plan_digest.clone(),
            input_digest: plan.input_digest.clone(),
            task_id,
            run_id,
            completed_node_ids: Vec::new(),
            completed_node_outputs: BTreeMap::new(),
            bindings: json!({"inputs": {}}),
            next_node_id: None,
            next_invocation_key: None,
            status: "failed".into(),
            approval_key: None,
            suspend_prompt: None,
            checkpoint_digest: String::new(),
        }
        .seal()
        .expect("checkpoint");
        let request = ExecutablePlanRunRequest::new(task_id, run_id, "worker:test");
        assert!(matches!(
            RuntimeState::from_request(&plan, &request, Some(&checkpoint), None),
            Err(PlanRuntimeError::Contract(message))
                if message.contains("must be suspended")
        ));
    }
}
