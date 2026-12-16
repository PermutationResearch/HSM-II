//! Server-authoritative, bounded run-story projection.
//!
//! This module owns no mutation and creates no ledger. It composes existing
//! tenant-scoped evidence in one PostgreSQL statement, so every section is
//! observed under one MVCC snapshot. Canonical run terminality comes only from
//! [`RunStatus::is_finished`](super::run_status::RunStatus::is_finished).

mod effective_run_contract;
#[cfg(test)]
mod quality_tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use hsm_agent_core::{AgentEvent, AgentEventKind};
use hsm_agent_runtime::{fold_projection, runtime_invariants, RunSummaryProjection};

use crate::console::ConsoleState;

use super::{no_db, run_status::RunStatus};
use effective_run_contract::{project_effective_run_contract, EffectiveRunEvidence};

const STORY_SCHEMA: &str = "hsm.company_os.run_story.v1";
const EVENT_LIMIT: i64 = 500;
const FRAME_LIMIT: i64 = 1_000;
const RECEIPT_LIMIT: i64 = 200;
const DECISION_LIMIT: i64 = 100;

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/story",
        get(get_run_story),
    )
}

#[derive(sqlx::FromRow)]
struct StorySnapshotRow {
    run_id: Uuid,
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    external_system: String,
    status: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    summary: Option<String>,
    next_event_seq: i64,
    dispatch_generation: Option<String>,
    turn_plan: SqlxJson<Value>,
    execution_policy: SqlxJson<Value>,
    governed_execution_admission: Option<SqlxJson<Value>>,
    tool_call_total: i64,
    retry_total: i64,
    last_error: Option<SqlxJson<Value>>,
    task: SqlxJson<Value>,
    agent: SqlxJson<Value>,
    definition: Option<SqlxJson<Value>>,
    frames: SqlxJson<Value>,
    frame_total: i64,
    events: SqlxJson<Value>,
    event_total: i64,
    decisions: SqlxJson<Value>,
    decision_total: i64,
    usage: SqlxJson<Value>,
    spend_events: SqlxJson<Value>,
    spend_total: i64,
    snapshots: SqlxJson<Value>,
    snapshot_total: i64,
    rewind_points: SqlxJson<Value>,
    rewind_total: i64,
    forks: SqlxJson<Value>,
    fork_total: i64,
    subagents: SqlxJson<Value>,
    subagent_total: i64,
    artifacts: SqlxJson<Value>,
    artifact_total: i64,
    bead_correlations: SqlxJson<Value>,
    bead_total: i64,
    /// Governed tool effects bound to this run, each with its governance
    /// receipts (review R11).
    effects: SqlxJson<Value>,
    effect_total: i64,
    terminal_run_receipts: SqlxJson<Value>,
    quality_verdict: Option<SqlxJson<Value>>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct EvidenceRef {
    kind: &'static str,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_seq: Option<i64>,
}

impl EvidenceRef {
    fn new(kind: &'static str, id: impl ToString) -> Self {
        Self {
            kind,
            id: id.to_string(),
            event_seq: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct SectionWindow {
    returned: usize,
    /// Backward-compatible page size field. `page_limit` is the explicit
    /// completeness contract consumed by newer clients.
    limit: i64,
    /// Backward-compatible total field. `authoritative_total` is the
    /// PostgreSQL count from the same MVCC snapshot as the bounded page.
    total: i64,
    complete: bool,
    truncated: bool,
    page_limit: i64,
    observed_count: usize,
    authoritative_total: i64,
}

#[derive(Debug, Serialize)]
struct StoryProjection {
    mode: &'static str,
    degraded: bool,
    reasons: Vec<&'static str>,
    result_withheld: bool,
    windows: BTreeMap<&'static str, SectionWindow>,
    /// Explicitly repeats the section windows under a name that makes their
    /// bounded/read-model nature difficult to miss in generic clients.
    completeness: BTreeMap<&'static str, SectionWindow>,
}

#[derive(Debug, Serialize)]
struct StoryConclusion {
    code: &'static str,
    label: String,
    state: &'static str,
    evidence_refs: Vec<EvidenceRef>,
}

#[derive(Debug, Serialize)]
struct StoryClaimCheck {
    code: &'static str,
    statement: &'static str,
    status: &'static str,
    reason_code: &'static str,
    evidence_refs: Vec<EvidenceRef>,
}

#[derive(Debug, Serialize)]
struct StoryBlocker {
    code: &'static str,
    label: String,
    evidence_refs: Vec<EvidenceRef>,
}

#[derive(Debug, Clone, Serialize)]
struct LegalAction {
    id: &'static str,
    label: &'static str,
    method: Option<&'static str>,
    endpoint: Option<String>,
    requires_authorization: bool,
    evidence_refs: Vec<EvidenceRef>,
}

#[derive(Debug, Serialize)]
struct CanonicalRun {
    id: Uuid,
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    external_system: String,
    status: String,
    terminal: bool,
    outcome: &'static str,
    settlement_pending: bool,
    result_withheld: bool,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    summary: Option<String>,
    task: Value,
    agent: Value,
    current_blocker: Option<StoryBlocker>,
    next_action: LegalAction,
    evidence_refs: Vec<EvidenceRef>,
}

#[derive(Debug, Serialize)]
struct TrustAxis {
    state: &'static str,
    label: String,
    reason_codes: Vec<&'static str>,
    evidence_refs: Vec<EvidenceRef>,
}

#[derive(Debug, Serialize)]
struct TrustVerdict {
    schema: &'static str,
    execution_integrity: TrustAxis,
    outcome_quality: TrustAxis,
    recommendation: &'static str,
    quality_evidence: QualityEvidenceBinding,
}

/// Recorded evidence provenance; verification comes from the database snapshot,
/// never from a client clock or a newly invented evaluation timestamp.
#[derive(Debug, Serialize)]
struct QualityEvidenceBinding {
    evaluated_at: Option<String>,
    expires_at: Option<String>,
    eval_run_id: Option<String>,
    scorer_version: Option<String>,
    dataset_content_hash: Option<String>,
    instrument_verified: Option<bool>,
    freshness_verified: Option<bool>,
}

fn quality_evidence_binding(verdict: Option<&Value>) -> QualityEvidenceBinding {
    let payload = verdict.and_then(|value| value.get("payload"));
    let instrument = payload.and_then(|value| value.get("instrument"));
    let text = |value: Option<&Value>, key: &str| {
        value
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    QualityEvidenceBinding {
        evaluated_at: text(payload, "evaluated_at"),
        expires_at: text(payload, "expires_at"),
        eval_run_id: text(instrument, "eval_run_id"),
        scorer_version: text(instrument, "scorer_version"),
        dataset_content_hash: text(instrument, "dataset_content_hash"),
        instrument_verified: verdict
            .and_then(|value| value.get("instrument_verified"))
            .and_then(Value::as_bool),
        freshness_verified: verdict
            .and_then(|value| value.get("freshness_verified"))
            .and_then(Value::as_bool),
    }
}

#[derive(Debug, Serialize)]
struct RunStory {
    schema: &'static str,
    revision: i64,
    scope: Value,
    projection: StoryProjection,
    run: CanonicalRun,
    trust: TrustVerdict,
    definition: Option<Value>,
    node_tree: Vec<Value>,
    frames: Vec<Value>,
    events: Vec<Value>,
    decisions: Vec<Value>,
    effective_run_contract: effective_run_contract::EffectiveRunContract,
    economics: Value,
    receipts: Value,
    conclusions: Vec<StoryConclusion>,
    /// Fixed propositions checked against this snapshot's canonical run and
    /// quality evidence. The free-text summary is deliberately not certified.
    claim_checks: Vec<StoryClaimCheck>,
    legal_actions: Vec<LegalAction>,
    /// Disposable diagnostics folded from the authoritative
    /// `run_execution_events` rows. This never changes run status or
    /// settlement authority and can be rebuilt from the ledger at any time.
    diagnostics: Value,
}

async fn get_run_story(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    let pool = state
        .company_db_read_only
        .as_ref()
        .or(state.company_db.as_ref())
        .ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    let snapshot = load_story_snapshot(&mut tx, company_id, run_id).await?;
    tx.commit().await.map_err(internal)?;
    let story = build_story(company_id, snapshot)?;
    serde_json::to_value(story).map(Json).map_err(internal)
}

async fn load_story_snapshot(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<StorySnapshotRow, ApiError> {
    // One statement is intentional: under PostgreSQL READ COMMITTED, all CTEs
    // and scalar subqueries below still share one MVCC snapshot.
    sqlx::query_as::<_, StorySnapshotRow>(
        r#"
WITH target_run AS (
    SELECT id, company_id, task_id, company_agent_id, external_system, status,
           started_at, finished_at, summary, next_event_seq, meta
      FROM agent_runs
     WHERE company_id=$1 AND id=$2
),
run_effects AS (
    -- The read-only role can read lifecycle events. Select only the newest
    -- snapshot per execution, even when a later event deleted or rebound it.
    SELECT event.execution_id AS id,
           event.snapshot->>'tool_key' AS tool_key,
           event.snapshot->>'status' AS status,
           event.snapshot->'flow' AS flow,
           event.snapshot->>'idempotency_key' AS idempotency_key,
           (event.snapshot->>'created_at')::timestamptz AS created_at,
           (event.snapshot->>'updated_at')::timestamptz AS updated_at
      FROM company_tool_execution_events event
     WHERE event.company_id=$1
       AND event.snapshot #> '{flow,governed_effect}' IS NOT NULL
       AND CASE WHEN event.snapshot #> '{flow,governed_effect,run_binding}' IS NOT NULL
                THEN event.snapshot #>> '{flow,governed_effect,run_id}'
                ELSE event.snapshot #>> '{flow,run_id}' END = $2::text
       AND NOT EXISTS (
           SELECT 1 FROM company_tool_execution_events newer
            WHERE newer.company_id=event.company_id AND newer.execution_id=event.execution_id
              AND newer.aggregate_version>event.aggregate_version
       )
),
worker_usage_turns AS (
    -- Usage receipts are host-only and fenced to the running dispatch. Never
    -- account from the bounded event page or add these to gateway accounting.
    SELECT DISTINCT ON (event.payload->>'dispatch_generation',
                        event.payload->'usage'->>'usage_id')
           event.seq, event.payload->>'dispatch_generation' AS attempt,
           event.payload->>'provider' AS provider,
           event.payload->>'model' AS model,
           (event.payload->'usage'->>'input_tokens')::numeric AS input_tokens,
           (event.payload->'usage'->>'output_tokens')::numeric AS output_tokens,
           (event.payload->'usage'->>'cached_input_tokens')::numeric AS cached_input_tokens,
           (event.payload->'usage'->>'cache_creation_input_tokens')::numeric AS cache_creation_input_tokens,
           (event.payload->'usage'->>'cost_usd')::numeric AS cost_usd
      FROM task_events event JOIN target_run run
        ON event.company_id=run.company_id AND event.task_id=run.task_id
     WHERE event.event_type='coding_worker_usage'
       AND event.payload->>'schema'='hsm.company_os.worker_usage.v1'
       AND event.payload->>'run_id'=run.id::text
     ORDER BY event.payload->>'dispatch_generation',
              event.payload->'usage'->>'usage_id', event.seq
),
worker_usage_attempt_costs AS (
    -- CLI cost is cumulative within one attempt, unlike per-turn tokens.
    -- An unknown latest cost cannot be replaced with an earlier subtotal.
    SELECT DISTINCT ON (attempt) attempt, cost_usd
      FROM worker_usage_turns ORDER BY attempt,seq DESC
),
frame_page AS (
    SELECT jsonb_build_object(
               'id', frame.id,
               'node_id', frame.node_id,
               'node_kind', frame.node_kind,
               'node_order', frame.node_order,
               'attempt', frame.attempt,
               'parent_frame_id', frame.parent_frame_id,
               'iteration_index', frame.iteration_index,
               'composition_child_index', frame.composition_child_index,
               'isolation_key', frame.isolation_key,
               'status', frame.status,
               'start_event_seq', frame.start_event_seq,
               'end_event_seq', frame.end_event_seq,
               'input_digest', frame.input_digest,
               'output_digest', CASE WHEN run.status='settlement_pending' THEN NULL ELSE frame.output_digest END,
               'output_refs', CASE WHEN run.status='settlement_pending' THEN '[]'::jsonb ELSE frame.output_refs END,
               'node_task_id', frame.node_task_id,
               'node_run_id', frame.node_run_id,
               'wait_condition_id', frame.wait_condition_id,
               'approval_request_id', frame.approval_request_id,
               'producer_actor', frame.producer_actor,
               'reviewer_actor', frame.reviewer_actor,
               'executor_evidence', CASE WHEN run.status='settlement_pending'
                   THEN jsonb_build_object('redacted',true,'result_withheld_until_settlement',true)
                   ELSE frame.executor_evidence END,
               'created_at', frame.created_at,
               'started_at', frame.started_at,
               'finished_at', frame.finished_at,
               'checkpoint', CASE WHEN checkpoint.id IS NULL THEN NULL ELSE jsonb_build_object(
                   'id',checkpoint.id,
                   'rewind_point_id',checkpoint.rewind_point_id,
                   'snapshot_artifact_id',checkpoint.snapshot_artifact_id,
                   'definition_hash',checkpoint.definition_hash,
                   'input_digest',checkpoint.input_digest,
                   'output_digest',CASE WHEN run.status='settlement_pending'
                       THEN NULL ELSE checkpoint.output_digest END,
                   'created_by',checkpoint.created_by,
                   'created_at',checkpoint.created_at,
                   'rewind_status',frame_rewind.status,
                   'rewind_content_digest',frame_rewind.content_digest,
                   'rewind_workspace_generation',frame_rewind.workspace_generation,
                   'snapshot_hash',frame_snapshot.hash) END,
               'approval', CASE WHEN approval.id IS NULL THEN NULL ELSE jsonb_build_object(
                   'id',approval.id,'status',approval.status,'risk_domain',approval.risk_domain,
                   'risk_level',approval.risk_level,'action_type',approval.action_type,
                   'policy_reason',approval.policy_reason,'requested_by',approval.requested_by,
                   'decided_by',approval.decided_by,'decided_at',approval.decided_at,
                   'expires_at',approval.expires_at,'created_at',approval.created_at,
                   'decision_envelope',approval.request_payload->'decision_envelope',
                   'decision_receipt',approval.request_payload->'decision_receipt') END,
               'wait', CASE WHEN wait.id IS NULL THEN NULL ELSE jsonb_build_object(
                   'id',wait.id,'predicate',wait.predicate,'args',wait.args,'schedule',wait.schedule,
                   'next_evaluation_at',wait.next_evaluation_at,'deadline_at',wait.deadline_at,
                   'evaluation_count',wait.evaluation_count,'created_at',wait.created_at) END
           ) AS value
      FROM company_workflow_frames frame
      JOIN target_run run ON run.company_id=frame.company_id AND run.id=frame.workflow_run_id
      LEFT JOIN company_approval_requests approval
        ON approval.company_id=frame.company_id AND approval.id=frame.approval_request_id
      LEFT JOIN run_wait_conditions wait
        ON wait.company_id=frame.company_id AND wait.id=frame.wait_condition_id
      LEFT JOIN company_workflow_frame_checkpoints checkpoint
        ON checkpoint.company_id=frame.company_id AND checkpoint.frame_id=frame.id
      LEFT JOIN company_vcs_rewind_points frame_rewind
        ON frame_rewind.company_id=frame.company_id
       AND frame_rewind.snapshot_id=checkpoint.rewind_point_id
      LEFT JOIN company_snapshots frame_snapshot
        ON frame_snapshot.company_id=frame.company_id
       AND frame_snapshot.id=checkpoint.snapshot_artifact_id
     ORDER BY frame.node_order, frame.iteration_index NULLS FIRST,
              frame.composition_child_index NULLS FIRST, frame.attempt
     LIMIT $3
),
event_page AS (
    SELECT jsonb_build_object(
               'id',event.id,'run_id',event.run_id,'event_seq',event.event_seq,
               'event_type',CASE WHEN run.status='settlement_pending' AND event.event_type IN
                    ('external_adapter_runner_completed','execution_complete','assistant_message')
                    THEN 'execution_settlement_pending' ELSE event.event_type END,
               'phase',CASE WHEN run.status='settlement_pending' AND event.event_type IN
                    ('external_adapter_runner_completed','execution_complete','assistant_message')
                    THEN 'settlement_pending' ELSE event.phase END,
               'ts',event.ts,'lane',event.lane,'backend',event.backend,'model',event.model,
               'tool_name',CASE WHEN run.status='settlement_pending' THEN NULL ELSE event.tool_name END,
               'duration_ms',event.duration_ms,'error_code',event.error_code,
               'fallback_reason',event.fallback_reason,
               'payload',CASE WHEN run.status='settlement_pending'
                    THEN jsonb_build_object('external_close_required',true,'result_withheld_until_settlement',true)
                    ELSE event.payload END,
               'workflow_frame_id',event.workflow_frame_id,
               'workflow_definition_version_id',event.workflow_definition_version_id,
               'workflow_node_id',event.workflow_node_id,'workflow_attempt',event.workflow_attempt
           ) AS value
      FROM run_execution_events event
      JOIN target_run run ON run.company_id=event.company_id AND run.id=event.run_id
     ORDER BY event.event_seq
     LIMIT $4
),
decision_page AS (
    SELECT decision.id, decision.created_at,
           jsonb_build_object(
               'schema','hsm.company_os.run_story.decision_card.v1',
               'id',decision.id,
               'family',COALESCE(
                   decision.features->'decision_evidence'->>'decision_family',
                   'trace_router.' || decision.head
               ),
               'decided_at',decision.created_at,
               'status',CASE
                   WHEN decision.features->>'schema'='hsm.company_os.trace_router_decision_projection.v1'
                   THEN COALESCE(
                       decision.features->'decision_evidence_status',
                       jsonb_build_object('state','invalid','reason_code','projection_status_missing')
                   )
                   ELSE jsonb_build_object(
                       'state','legacy_unavailable',
                       'reason_code','legacy_decision_evidence_missing'
                   )
               END,
               'chosen_action',COALESCE(
                   decision.features->'decision_evidence'->>'chosen_action',
                   decision.decision
               ),
               'effective_action',COALESCE(
                   decision.features->'decision_evidence'->>'effective_action',
                   CASE WHEN decision.escalate THEN 'frontier' ELSE decision.decision END
               ),
               'confidence',CASE
                   WHEN decision.features->>'schema'='hsm.company_os.trace_router_decision_projection.v1'
                    AND jsonb_typeof(decision.features->'confidence')='number'
                   THEN (decision.features->>'confidence')::double precision
                   ELSE decision.confidence::double precision
               END,
               'evidence',CASE
                   WHEN decision.features->>'schema'='hsm.company_os.trace_router_decision_projection.v1'
                   THEN decision.features->'decision_evidence'
                   ELSE NULL
               END,
               'evidence_refs',COALESCE(
                   decision.features->'decision_evidence'->'evidence_refs',
                   jsonb_build_array(jsonb_build_object(
                       'kind','trace_router_decision','id',decision.id
                   ))
               ),
               'source',jsonb_build_object(
                   'kind','trace_router_decision',
                   'id',decision.id,
                   'projection','authoritative_row'
               )
           ) AS value
      FROM trace_router_decisions decision
      JOIN target_run run
        ON run.company_id=decision.company_id AND run.id=decision.run_id
     ORDER BY decision.created_at DESC, decision.id DESC
     LIMIT $6
)
SELECT run.id AS run_id, run.task_id, run.company_agent_id, run.external_system,
       run.status, run.started_at, run.finished_at, run.summary, run.next_event_seq,
       NULLIF(btrim(run.meta->>'dispatch_generation'),'') AS dispatch_generation,
       COALESCE(run.meta->'turn_plan','{}'::jsonb) AS turn_plan,
       jsonb_strip_nulls(jsonb_build_object(
           'worker_lane',run.meta->'execution_envelope'->'worker_lane',
           'ralph_iterations',run.meta->'execution_envelope'->'ralph_iterations',
           'budget_monthly_cents',run.meta->'execution_envelope'->'budget_monthly_cents',
           'context_accounting',run.meta->'execution_envelope'->'context_accounting',
           'execution_envelope_digest',run.meta->'execution_envelope_digest'
       )) AS execution_policy,
       (SELECT jsonb_build_object(
                   'admission_id',admission.admission_id,
                   'admitted_at',admission.admitted_at,
                   'task_event_version',admission.task_event_version,
                   'execution_envelope_digest',admission.execution_envelope_digest,
                   'evidence',admission.evidence)
          FROM company_governed_execution_admissions admission
         WHERE admission.company_id=run.company_id
           AND admission.run_id=run.id) AS governed_execution_admission,
       (SELECT count(*) FROM run_execution_events event
         WHERE event.company_id=$1 AND event.run_id=$2
           AND event.event_type IN ('tool_start','tool_call')) AS tool_call_total,
       (SELECT count(*) FROM run_execution_events event
         WHERE event.company_id=$1 AND event.run_id=$2
           AND event.event_type='model_attempt_retrying') AS retry_total,
       (SELECT jsonb_build_object(
                   'id',event.id,'event_seq',event.event_seq,'error_code',event.error_code
               ) FROM run_execution_events event
         WHERE event.company_id=$1 AND event.run_id=$2 AND event.error_code IS NOT NULL
         ORDER BY event.event_seq DESC LIMIT 1) AS last_error,
       jsonb_build_object(
           'id',task.id,'title',task.title,'state',task.state,
           'owner_persona',task.owner_persona,'assignee_agent_id',task.assignee_agent_id,
           'requires_human',task.requires_human,'blocked_by_task_id',task.blocked_by_task_id,
           'terminal_run_id',task.terminal_run_id,'terminal_generation',task.terminal_generation
       ) AS task,
       CASE WHEN agent.id IS NULL THEN '{}'::jsonb ELSE jsonb_build_object(
           'id',agent.id,'name',agent.name,'role',agent.role,'status',agent.status
       ) END AS agent,
       (SELECT jsonb_build_object(
           'id',version.definition_id,'version_id',version.id,'version',version.version,
           'definition_hash',version.definition_hash,'compiled_ir',version.compiled_ir
        ) FROM company_workflow_frames first_frame
          JOIN company_workflow_definition_versions version
            ON version.company_id=first_frame.company_id
           AND version.id=first_frame.workflow_definition_version_id
        WHERE first_frame.company_id=$1 AND first_frame.workflow_run_id=$2
        ORDER BY first_frame.node_order,first_frame.attempt LIMIT 1) AS definition,
       COALESCE((SELECT jsonb_agg(value) FROM frame_page),'[]'::jsonb) AS frames,
       (SELECT count(*) FROM company_workflow_frames f
         WHERE f.company_id=$1 AND f.workflow_run_id=$2) AS frame_total,
       COALESCE((SELECT jsonb_agg(value) FROM event_page),'[]'::jsonb) AS events,
       (SELECT count(*) FROM run_execution_events e
         WHERE e.company_id=$1 AND e.run_id=$2) AS event_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at,id) FROM decision_page),'[]'::jsonb) AS decisions,
       (SELECT count(*) FROM trace_router_decisions decision
         WHERE decision.company_id=$1 AND decision.run_id=$2) AS decision_total,
       CASE WHEN EXISTS (SELECT 1 FROM llm_gateway_events gateway
                          WHERE gateway.company_id=$1 AND gateway.run_id=$2)
       THEN (SELECT jsonb_build_object(
           'known',true,'source','llm_gateway_events','completion_count',count(*),
           'prompt_tokens',sum(prompt_tokens),'completion_tokens',sum(completion_tokens),
           'total_tokens',sum(total_tokens),
           'cached_input_tokens',CASE WHEN count(cached_input_tokens)=count(*) THEN sum(cached_input_tokens) ELSE NULL END,
           'cache_creation_input_tokens',CASE WHEN count(cache_creation_input_tokens)=count(*) THEN sum(cache_creation_input_tokens) ELSE NULL END,
           'cache_usage_known_completions',count(cached_input_tokens),
           'cache_creation_usage_known_completions',count(cache_creation_input_tokens),
           'cost_usd',
               CASE WHEN count(cost_usd)=count(*) THEN sum(cost_usd) ELSE NULL END,
           'providers',COALESCE(jsonb_agg(DISTINCT provider),'[]'::jsonb),
           'models',COALESCE(jsonb_agg(DISTINCT model),'[]'::jsonb)
        ) FROM llm_gateway_events gateway WHERE gateway.company_id=$1 AND gateway.run_id=$2)
       ELSE (SELECT jsonb_build_object(
           'known',count(*)>0,'source','provider_reported_worker_receipts',
           'completion_count',count(*),'prompt_tokens',sum(input_tokens),
           'completion_tokens',sum(output_tokens),'total_tokens',sum(input_tokens+output_tokens),
           'cached_input_tokens',CASE WHEN count(cached_input_tokens)=count(*) THEN sum(cached_input_tokens) ELSE NULL END,
           'cache_creation_input_tokens',CASE WHEN count(cache_creation_input_tokens)=count(*) THEN sum(cache_creation_input_tokens) ELSE NULL END,
           'cache_usage_known_completions',count(cached_input_tokens),
           'cache_creation_usage_known_completions',count(cache_creation_input_tokens),
           'cost_usd',(SELECT CASE WHEN count(cost_usd)=count(*) THEN sum(cost_usd) ELSE NULL END
                         FROM worker_usage_attempt_costs),
           'providers',COALESCE(jsonb_agg(DISTINCT provider),'[]'::jsonb),
           'models',COALESCE(jsonb_agg(DISTINCT model),'[]'::jsonb)
        ) FROM worker_usage_turns) END AS usage,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('id',spend.id,'kind',spend.kind,'amount',spend.amount,
                    'unit',spend.unit,'budget_id',spend.budget_id,'created_at',spend.created_at) AS value,
                  spend.created_at
             FROM spend_events spend WHERE spend.company_id=$1 AND spend.run_id=$2
             ORDER BY spend.created_at LIMIT $5
       ) bounded_spend),'[]'::jsonb) AS spend_events,
       (SELECT count(*) FROM spend_events spend WHERE spend.company_id=$1 AND spend.run_id=$2) AS spend_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('id',snapshot.id,'version',snapshot.version,'hash',snapshot.hash,
                    'workflow',snapshot.workflow,'source_system',snapshot.source_system,
                    'screenshot_ref',CASE WHEN run.status='settlement_pending' THEN NULL ELSE snapshot.screenshot_ref END,
                    'created_at',snapshot.created_at) AS value,snapshot.created_at
             FROM company_snapshots snapshot
             WHERE snapshot.company_id=$1 AND snapshot.run_id=$2
             ORDER BY snapshot.created_at LIMIT $5
       ) bounded_snapshots),'[]'::jsonb) AS snapshots,
       (SELECT count(*) FROM company_snapshots snapshot WHERE snapshot.company_id=$1 AND snapshot.run_id=$2) AS snapshot_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('snapshot_id',point.snapshot_id,'workspace_slug',point.workspace_slug,
                    'phase_boundary',point.phase_boundary,'repository_generation',point.repository_generation,
                    'workspace_generation',point.workspace_generation,'content_digest',point.content_digest,
                    'backend',point.backend,'vcs_commit_id',point.vcs_commit_id,
                    'vcs_change_id',point.vcs_change_id,'status',point.status,'created_at',point.created_at,
                    'restored_at',point.restored_at,'restored_by',point.restored_by) AS value,point.created_at
             FROM company_vcs_rewind_points point
             WHERE point.company_id=$1 AND point.run_id=$2
             ORDER BY point.created_at LIMIT $5
       ) bounded_rewinds),'[]'::jsonb) AS rewind_points,
       (SELECT count(*) FROM company_vcs_rewind_points point WHERE point.company_id=$1 AND point.run_id=$2) AS rewind_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('id',fork.id,'parent_run_id',fork.parent_run_id,
                    'fork_point_sequence',fork.fork_point_sequence,'created_by',fork.created_by,
                    'winner_branch_id',fork.winner_branch_id,'selection_rationale',fork.selection_rationale,
                    'selected_at',fork.selected_at,'created_at',fork.created_at,
                    'branches',COALESCE((SELECT jsonb_agg(jsonb_build_object(
                        'id',branch.id,'label',branch.label,'workspace_slug',branch.workspace_slug,
                        'budget_scope',branch.budget_scope,'branch_run_id',branch.branch_run_id,
                        'state',branch.state,'created_at',branch.created_at,'settled_at',branch.settled_at,
                        'execution_intent',(SELECT jsonb_build_object(
                            'id',intent.id,
                            'branch_task_id',intent.branch_task_id,
                            'state',intent.state,
                            'dispatch_generation',intent.dispatch_generation,
                            'failure_code',intent.failure_code,
                            'fork_point_sequence',intent.fork_point_sequence,
                            'parent_event_count',intent.parent_event_count,
                            'parent_history_digest',intent.parent_history_digest,
                            'dispatch_started_at',intent.dispatch_started_at,
                            'bound_at',intent.bound_at,
                            'failed_at',intent.failed_at)
                          FROM company_os_run_fork_branch_execution_intents intent
                         WHERE intent.company_id=branch.company_id
                           AND intent.branch_id=branch.id),
                        'source_frame_id',(SELECT source_frame.id
                            FROM company_workflow_frames source_frame
                           WHERE source_frame.company_id=fork.company_id
                             AND source_frame.workflow_run_id=fork.parent_run_id
                             AND source_frame.end_event_seq <= fork.fork_point_sequence
                           ORDER BY source_frame.end_event_seq DESC,source_frame.node_order DESC
                           LIMIT 1),
                        'branch_frames',COALESCE((SELECT jsonb_agg(jsonb_build_object(
                            'id',branch_frame.id,'node_id',branch_frame.node_id,
                            'node_kind',branch_frame.node_kind,'attempt',branch_frame.attempt,
                            'status',branch_frame.status,'parent_frame_id',branch_frame.parent_frame_id,
                            'iteration_index',branch_frame.iteration_index,
                            'composition_child_index',branch_frame.composition_child_index,
                            'output_digest',CASE WHEN EXISTS(
                                SELECT 1 FROM agent_runs branch_frame_run
                                 WHERE branch_frame_run.company_id=branch.company_id
                                   AND branch_frame_run.id=branch.branch_run_id
                                   AND branch_frame_run.status='settlement_pending')
                                THEN NULL ELSE branch_frame.output_digest END)
                            ORDER BY branch_frame.node_order,branch_frame.attempt)
                          FROM company_workflow_frames branch_frame
                         WHERE branch_frame.company_id=branch.company_id
                           AND branch_frame.workflow_run_id=branch.branch_run_id),'[]'::jsonb),
                        'spend_events',COALESCE((SELECT jsonb_agg(jsonb_build_object(
                            'id',branch_spend.id,'kind',branch_spend.kind,
                            'amount',branch_spend.amount,'unit',branch_spend.unit,
                            'budget_id',branch_spend.budget_id,'created_at',branch_spend.created_at)
                            ORDER BY branch_spend.created_at)
                          FROM spend_events branch_spend
                         WHERE branch_spend.company_id=branch.company_id
                           AND branch_spend.run_id=branch.branch_run_id),'[]'::jsonb),
                        'spend_evidence',jsonb_build_object(
                            'known',EXISTS(
                                SELECT 1 FROM agent_runs branch_spend_run
                                 WHERE branch_spend_run.company_id=branch.company_id
                                   AND branch_spend_run.id=branch.branch_run_id
                                   AND branch_spend_run.status<>'settlement_pending'),
                            'result_withheld',EXISTS(
                                SELECT 1 FROM agent_runs branch_spend_run
                                 WHERE branch_spend_run.company_id=branch.company_id
                                   AND branch_spend_run.id=branch.branch_run_id
                                   AND branch_spend_run.status='settlement_pending'),
                            'event_count',CASE WHEN EXISTS(
                                SELECT 1 FROM agent_runs branch_spend_run
                                 WHERE branch_spend_run.company_id=branch.company_id
                                   AND branch_spend_run.id=branch.branch_run_id
                                   AND branch_spend_run.status<>'settlement_pending')
                              THEN COALESCE((SELECT count(*) FROM spend_events branch_spend
                                             WHERE branch_spend.company_id=branch.company_id
                                               AND branch_spend.run_id=branch.branch_run_id),0)
                              ELSE 0 END,
                            'total_amount',CASE WHEN EXISTS(
                                SELECT 1 FROM agent_runs branch_spend_run
                                 WHERE branch_spend_run.company_id=branch.company_id
                                   AND branch_spend_run.id=branch.branch_run_id
                                   AND branch_spend_run.status<>'settlement_pending')
                              THEN (SELECT COALESCE(sum(branch_spend.amount),0)
                                      FROM spend_events branch_spend
                                     WHERE branch_spend.company_id=branch.company_id
                                       AND branch_spend.run_id=branch.branch_run_id)
                              ELSE NULL END,
                            'by_unit',CASE WHEN EXISTS(
                                SELECT 1 FROM agent_runs branch_spend_run
                                 WHERE branch_spend_run.company_id=branch.company_id
                                   AND branch_spend_run.id=branch.branch_run_id
                                   AND branch_spend_run.status<>'settlement_pending')
                              THEN COALESCE((SELECT jsonb_agg(jsonb_build_object(
                                      'unit',branch_spend_unit.unit,
                                      'event_count',branch_spend_unit.event_count,
                                      'amount',branch_spend_unit.amount)
                                      ORDER BY branch_spend_unit.unit)
                                      FROM (
                                        SELECT spend.unit,count(*) AS event_count,
                                               sum(spend.amount) AS amount
                                          FROM spend_events spend
                                         WHERE spend.company_id=branch.company_id
                                           AND spend.run_id=branch.branch_run_id
                                         GROUP BY spend.unit
                                      ) branch_spend_unit),'[]'::jsonb)
                              ELSE '[]'::jsonb END),
                        'workspace_evidence',(SELECT jsonb_build_object(
                            'workspace_slug',clone.clone_workspace_slug,
                            'parent_workspace_slug',clone.parent_workspace_slug,
                            'backend',clone.backend,
                            'clone_backend',clone.clone_backend,
                            'content_digest',clone.content_digest,
                            'state',clone.state,
                            'repository_id',clone.repository_id,
                            'repository_generation',clone.repository_generation)
                          FROM company_vcs_broker_workspace_clones clone
                         WHERE clone.company_id=branch.company_id
                           AND clone.clone_workspace_slug=branch.workspace_slug
                           AND clone.run_id=branch.branch_run_id
                         ORDER BY clone.created_at DESC LIMIT 1),
                        'terminal_evidence',(SELECT jsonb_build_object(
                            'id',terminal.id,'sequence',terminal.sequence,
                            'terminal_state',terminal.terminal_state,
                            'receipt_kind',terminal.receipt_kind,
                            'receipt_hash',terminal.receipt_hash,
                            'terminal_generation',terminal.terminal_generation,
                            'created_at',terminal.created_at)
                          FROM company_terminal_receipts terminal
                         WHERE terminal.company_id=branch.company_id
                           AND terminal.run_id=branch.branch_run_id
                           AND terminal.receipt_kind='terminal_settled'
                         ORDER BY terminal.sequence DESC LIMIT 1),
                        'evidence_pack',jsonb_build_object(
                            'run_status',(SELECT branch_run.status FROM agent_runs branch_run
                                WHERE branch_run.company_id=branch.company_id
                                  AND branch_run.id=branch.branch_run_id),
                            'spend_evidence',jsonb_build_object(
                                'known',EXISTS(
                                    SELECT 1 FROM agent_runs branch_evidence_run
                                     WHERE branch_evidence_run.company_id=branch.company_id
                                       AND branch_evidence_run.id=branch.branch_run_id
                                       AND branch_evidence_run.status<>'settlement_pending'),
                                'event_count',CASE WHEN EXISTS(
                                    SELECT 1 FROM agent_runs branch_evidence_run
                                     WHERE branch_evidence_run.company_id=branch.company_id
                                       AND branch_evidence_run.id=branch.branch_run_id
                                       AND branch_evidence_run.status<>'settlement_pending')
                                  THEN COALESCE((SELECT count(*) FROM spend_events branch_evidence_spend
                                                 WHERE branch_evidence_spend.company_id=branch.company_id
                                                   AND branch_evidence_spend.run_id=branch.branch_run_id),0)
                                  ELSE 0 END),
                            'workspace_evidence',(SELECT jsonb_build_object(
                                'workspace_slug',clone.clone_workspace_slug,
                                'content_digest',clone.content_digest,
                                'state',clone.state)
                              FROM company_vcs_broker_workspace_clones clone
                             WHERE clone.company_id=branch.company_id
                               AND clone.clone_workspace_slug=branch.workspace_slug
                               AND clone.run_id=branch.branch_run_id
                             ORDER BY clone.created_at DESC LIMIT 1),
                            'terminal_evidence',(SELECT jsonb_build_object(
                                'id',terminal.id,'sequence',terminal.sequence,
                                'terminal_state',terminal.terminal_state,
                                'receipt_hash',terminal.receipt_hash)
                              FROM company_terminal_receipts terminal
                             WHERE terminal.company_id=branch.company_id
                               AND terminal.run_id=branch.branch_run_id
                               AND terminal.receipt_kind='terminal_settled'
                             ORDER BY terminal.sequence DESC LIMIT 1),
                            'complete',EXISTS(
                                SELECT 1
                                  FROM agent_runs branch_complete_run
                                  JOIN tasks branch_complete_task
                                    ON branch_complete_task.company_id=branch_complete_run.company_id
                                   AND branch_complete_task.id=branch_complete_run.task_id
                                 WHERE branch_complete_run.company_id=branch.company_id
                                   AND branch_complete_run.id=branch.branch_run_id
                                   AND branch_complete_run.status='success'
                                   AND branch_complete_run.finished_at IS NOT NULL
                                   AND branch_complete_task.state IN ('done','closed')
                                   AND branch_complete_task.terminal_run_id=branch_complete_run.id
                                   AND EXISTS(
                                       SELECT 1 FROM company_terminal_receipts terminal
                                        WHERE terminal.company_id=branch_complete_run.company_id
                                          AND terminal.run_id=branch_complete_run.id
                                          AND terminal.task_id=branch_complete_task.id
                                          AND terminal.receipt_kind='terminal_settled')),
                            'artifacts',CASE WHEN EXISTS(
                                SELECT 1 FROM agent_runs branch_artifact_run
                                 WHERE branch_artifact_run.company_id=branch.company_id
                                   AND branch_artifact_run.id=branch.branch_run_id
                                   AND branch_artifact_run.status='settlement_pending')
                              THEN '[]'::jsonb
                              ELSE COALESCE((SELECT jsonb_agg(jsonb_build_object(
                                'id',branch_artifact.id,'artifact_type',branch_artifact.artifact_type,
                                'content_type',branch_artifact.content_type,
                                'byte_size',branch_artifact.byte_size)
                                ORDER BY branch_artifact.created_at)
                              FROM company_blob_artifacts branch_artifact
                             WHERE branch_artifact.company_id=branch.company_id
                               AND branch_artifact.run_id=branch.branch_run_id),'[]'::jsonb) END)
                    ) ORDER BY branch.created_at) FROM company_os_run_fork_branches branch
                      WHERE branch.company_id=$1 AND branch.fork_id=fork.id),'[]'::jsonb)) AS value,
                  fork.created_at
             FROM company_os_run_forks fork
             WHERE fork.company_id=$1 AND (fork.parent_run_id=$2 OR EXISTS (
                 SELECT 1 FROM company_os_run_fork_branches branch
                  WHERE branch.company_id=$1 AND branch.fork_id=fork.id AND branch.branch_run_id=$2))
             ORDER BY fork.created_at LIMIT 100
       ) bounded_forks),'[]'::jsonb) AS forks,
       (SELECT count(*) FROM company_os_run_forks fork
         WHERE fork.company_id=$1 AND (fork.parent_run_id=$2 OR EXISTS (
             SELECT 1 FROM company_os_run_fork_branches branch
              WHERE branch.company_id=$1 AND branch.fork_id=fork.id AND branch.branch_run_id=$2))) AS fork_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('id',spawn.id,'role',spawn.role,'state',spawn.state,
                    'relation',CASE WHEN spawn.parent_run_id=$2 THEN 'child' ELSE 'self' END,
                    'spawn_depth',spawn.spawn_depth,'parent_run_id',spawn.parent_run_id,
                    'root_run_id',spawn.root_run_id,'child_task_id',spawn.child_task_id,
                    'child_run_id',spawn.child_run_id,
                    'child_status',(SELECT child.status FROM agent_runs_stored child
                                     WHERE child.id=spawn.child_run_id),
                    'directive',left(spawn.directive,300),
                    'failure_code',spawn.failure_code,
                    'created_at',spawn.created_at,'settled_at',spawn.settled_at) AS value,
                  spawn.created_at
             FROM company_os_subagent_spawns spawn
             WHERE spawn.company_id=$1 AND (spawn.parent_run_id=$2 OR spawn.child_run_id=$2)
             ORDER BY spawn.created_at LIMIT 100
       ) bounded_subagents),'[]'::jsonb) AS subagents,
       (SELECT count(*) FROM company_os_subagent_spawns spawn
         WHERE spawn.company_id=$1 AND (spawn.parent_run_id=$2 OR spawn.child_run_id=$2)) AS subagent_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('id',artifact.id,'artifact_type',artifact.artifact_type,
                    'byte_size',artifact.byte_size,'content_type',artifact.content_type,
                    'available',run.status<>'settlement_pending','created_at',artifact.created_at) AS value,
                  artifact.created_at
             FROM company_blob_artifacts artifact
             WHERE artifact.company_id=$1 AND artifact.run_id=$2
             ORDER BY artifact.created_at LIMIT $5
       ) bounded_artifacts),'[]'::jsonb) AS artifacts,
       (SELECT count(*) FROM company_blob_artifacts artifact WHERE artifact.company_id=$1 AND artifact.run_id=$2) AS artifact_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at) FROM (
           SELECT jsonb_build_object('id',correlation.id,'bead_id',correlation.bead_id,
                    'task_id',correlation.task_id,'run_id',correlation.run_id,
                    'receipt_id',correlation.receipt_id,'phase',correlation.phase,
                    'outcome',correlation.outcome,'provenance',correlation.provenance,
                    'created_at',correlation.created_at) AS value,correlation.created_at
             FROM bead_task_correlations correlation
             WHERE correlation.company_id=$1 AND (correlation.run_id=$2 OR correlation.task_id=run.task_id)
             ORDER BY correlation.created_at LIMIT $5
       ) bounded_beads),'[]'::jsonb) AS bead_correlations,
       (SELECT count(*) FROM bead_task_correlations correlation
         WHERE correlation.company_id=$1 AND (correlation.run_id=$2 OR correlation.task_id=run.task_id)) AS bead_total,
       -- Governed effects bound to this run (review R11). Since R10 the run is
       -- the server-derived governed_effect.run_id, labelled by run_binding;
       -- only rows prepared before that derivation fall back to the caller's
       -- flow.run_id, and they are labelled caller_claimed_legacy.
       COALESCE((SELECT jsonb_agg(value ORDER BY created_at, id) FROM (
           SELECT jsonb_build_object(
                    'execution_id',execution.id,
                    'tool_key',execution.tool_key,
                    'status',execution.status,
                    'effect_class',execution.flow->'governed_effect'->>'effect_class',
                    'input_digest',execution.flow->'governed_effect'->>'input_digest',
                    'descriptor_digest',execution.flow->'governed_effect'->>'descriptor_digest',
                    'settlement',execution.flow->'governed_effect'->>'state',
                    'approval_request_id',execution.flow->'governed_effect'->'human_approval'->>'approval_request_id',
                    'approved_by',execution.flow->'governed_effect'->'human_approval'->>'decided_by',
                    'run_binding',COALESCE(execution.flow->'governed_effect'->>'run_binding','caller_claimed_legacy'),
                    'idempotency_key',execution.idempotency_key,
                    'created_at',execution.created_at,
                    'updated_at',execution.updated_at,
                    'receipts',COALESCE((SELECT jsonb_agg(jsonb_build_object(
                                   'id',receipt.id,'action',receipt.action,
                                   'actor',receipt.actor,'created_at',receipt.created_at)
                                   ORDER BY receipt.created_at,receipt.id)
                              FROM governance_events receipt
                             WHERE receipt.company_id=$1
                               AND receipt.subject_type='tool_execution'
                               AND receipt.subject_id=execution.id::text),'[]'::jsonb)
                  ) AS value,
                  execution.created_at,
                  execution.id
             FROM run_effects execution
            ORDER BY execution.created_at, execution.id LIMIT $5
       ) bounded_effects),'[]'::jsonb) AS effects,
       (SELECT count(*) FROM run_effects) AS effect_total,
       COALESCE((SELECT jsonb_agg(value ORDER BY seq) FROM (
           SELECT jsonb_build_object(
                    'id',event.id,
                    'seq',event.seq,
                    'event_type',event.event_type,
                    'status',event.payload->>'status',
                    'terminal_fingerprint',event.payload->>'terminal_fingerprint',
                    'dispatch_generation',event.payload->>'dispatch_generation',
                    'created_at',event.created_at
                  ) AS value,
                  event.seq
             FROM task_events event
             WHERE event.company_id=$1
               AND event.task_id=run.task_id
               AND event.event_type IN ('execution_complete','execution_dead_letter')
               AND event.payload->>'run_id'=run.id::text
               AND event.payload->>'dispatch_generation'=NULLIF(btrim(run.meta->>'dispatch_generation'),'')
             ORDER BY event.seq DESC LIMIT 10
       ) bounded_terminal_receipts),'[]'::jsonb) AS terminal_run_receipts,
       (SELECT jsonb_build_object(
                   'event_id',quality.id,
                   'feedback_kind',(
                       SELECT f.kind FROM run_feedback_events f
                        WHERE f.company_id=quality.company_id AND f.run_id=quality.run_id
                          AND f.kind IN ('blocker','correction')
                        ORDER BY (f.kind='blocker') DESC LIMIT 1
                   ),
                   'payload',jsonb_build_object(
                       'schema','hsm.company_os.outcome_quality_verdict.v1',
                       'run_id',quality.run_id,
                       'state',quality.verdict_state,
                       'evaluator',quality.evaluator,
                       'evaluated_at',quality.evaluated_at,
                       'expires_at',quality.expires_at,
                       'instrument',jsonb_build_object(
                           'eval_run_id',quality.eval_run_id,
                           'scorer_version',quality.scorer_version,
                           'dataset_content_hash',quality.dataset_content_hash
                       ),
                       'evidence_refs',quality.evidence_refs
                   ),
                   'evaluation_kind',CASE
                       -- A second recorder cannot make a live assessment independent.
                       WHEN quality.evaluator='live_scoring' OR eval.candidate='live-signals'
                         OR eval.scorer_version LIKE 'live-signals%'
                         OR EXISTS (
                             SELECT 1 FROM company_run_quality_verdicts origin
                              WHERE origin.company_id=quality.company_id AND origin.run_id=quality.run_id
                                AND origin.eval_run_id=eval.id AND origin.evaluator='live_scoring'
                         ) THEN 'receipt_conformance'
                       WHEN eval.summary->>'evaluation_kind' IN ('receipt_conformance','human_review')
                         THEN eval.summary->>'evaluation_kind'
                       WHEN run.external_system='zeron-desktop' AND run.meta->>'provider'='omp'
                         AND (eval.summary->>'evaluation_kind' IS DISTINCT FROM 'business_quality'
                              OR NOT EXISTS (
                                  SELECT 1 FROM company_eval_packs p
                                   WHERE p.company_id=eval.company_id AND p.enabled
                                     AND p.label=eval.summary->>'task_label' AND p.scorer=eval.summary->>'scorer'
                                     AND eval.n_tasks>0
                                     AND (NOT eval.passed OR (eval.mean_score>=p.threshold AND eval.mean_score>=eval.pass_threshold))
                              )) THEN 'unverified'
                       ELSE eval.summary->>'evaluation_kind'
                   END,
                   'instrument_verified',COALESCE(
                       eval.scorer_version=quality.scorer_version
                       AND eval.dataset_content_hash=quality.dataset_content_hash
                       AND eval.dataset_content_hash=company_eval_dataset_content_hash(quality.company_id)
                       AND eval.summary #>> '{subject,kind}'='agent_run'
                       AND eval.summary #>> '{subject,run_id}'=quality.run_id::text
                       AND CASE quality.verdict_state
                           WHEN 'pass' THEN eval.passed
                           WHEN 'fail' THEN NOT eval.passed
                           WHEN 'needs_review' THEN true
                           ELSE false
                       END, false
                   ),
                   'freshness_verified',quality.expires_at > clock_timestamp()
               )
          FROM company_run_quality_verdicts quality
          LEFT JOIN company_eval_runs eval
            ON eval.company_id=quality.company_id AND eval.id=quality.eval_run_id
         WHERE quality.company_id=$1
           AND quality.run_id=$2
         ORDER BY quality.recorded_at DESC,quality.id DESC LIMIT 1) AS quality_verdict
  FROM target_run run
  LEFT JOIN tasks task ON task.company_id=run.company_id AND task.id=run.task_id
  LEFT JOIN company_agents agent ON agent.company_id=run.company_id AND agent.id=run.company_agent_id
"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(FRAME_LIMIT)
    .bind(EVENT_LIMIT)
    .bind(RECEIPT_LIMIT)
    .bind(DECISION_LIMIT)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"run not found"})),
        )
    })
}

fn projected_event_ref(
    kind: &'static str,
    value: &Value,
    id_key: &str,
    seq_key: &str,
) -> Option<EvidenceRef> {
    let id = value.get(id_key)?.as_str()?;
    let mut evidence = EvidenceRef::new(kind, id);
    evidence.event_seq = value.get(seq_key).and_then(Value::as_i64);
    Some(evidence)
}

fn execution_integrity_axis(
    status: RunStatus,
    dispatch_generation: Option<&str>,
    receipts: &Value,
) -> TrustAxis {
    if !status.is_finished() {
        return TrustAxis {
            state: "unknown",
            label: if status == RunStatus::SettlementPending {
                "Execution finished, but canonical settlement is still pending".into()
            } else {
                "Execution integrity will be decided after terminal settlement".into()
            },
            reason_codes: vec![if status == RunStatus::SettlementPending {
                "settlement_pending"
            } else {
                "run_not_terminal"
            }],
            evidence_refs: Vec::new(),
        };
    }

    if dispatch_generation.is_none() {
        return TrustAxis {
            state: "unknown",
            label: "Terminal run predates or bypasses generation-bound settlement evidence".into(),
            reason_codes: vec!["dispatch_generation_missing"],
            evidence_refs: Vec::new(),
        };
    }

    let rows = receipts.as_array().map(Vec::as_slice).unwrap_or_default();
    let evidence_refs = rows
        .iter()
        .filter_map(|receipt| projected_event_ref("task_terminal_event", receipt, "id", "seq"))
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return TrustAxis {
            state: "fail",
            label: "Terminal run has no matching generation-bound settlement receipt".into(),
            reason_codes: vec!["terminal_receipt_missing"],
            evidence_refs,
        };
    }

    let status_values = rows
        .iter()
        .filter_map(|receipt| receipt.get("status").and_then(Value::as_str))
        .collect::<Vec<_>>();
    let fingerprint_values = rows
        .iter()
        .filter_map(|receipt| {
            receipt
                .get("terminal_fingerprint")
                .and_then(Value::as_str)
                .filter(|fingerprint| !fingerprint.trim().is_empty())
        })
        .collect::<Vec<_>>();
    let mut statuses = status_values.clone();
    statuses.sort_unstable();
    statuses.dedup();
    let mut fingerprints = fingerprint_values.clone();
    fingerprints.sort_unstable();
    fingerprints.dedup();

    let missing_fields =
        status_values.len() != rows.len() || fingerprint_values.len() != rows.len();
    let status_mismatch = statuses
        .iter()
        .any(|receipt_status| *receipt_status != status.as_str());
    let duplicate_receipts = rows.len() > 1;
    if missing_fields
        || status_mismatch
        || duplicate_receipts
        || statuses.len() != 1
        || fingerprints.len() != 1
    {
        let mut reasons = Vec::new();
        if missing_fields {
            reasons.push("terminal_receipt_fields_missing");
        }
        if status_mismatch {
            reasons.push("terminal_receipt_status_mismatch");
        }
        if statuses.len() > 1 || fingerprints.len() > 1 {
            reasons.push("terminal_receipt_conflict");
        }
        if duplicate_receipts && statuses.len() == 1 && fingerprints.len() == 1 {
            reasons.push("terminal_receipt_duplicate");
        }
        if reasons.is_empty() {
            reasons.push("terminal_receipt_invalid");
        }
        return TrustAxis {
            state: "fail",
            label: "Terminal settlement evidence conflicts with the canonical run".into(),
            reason_codes: reasons,
            evidence_refs,
        };
    }

    TrustAxis {
        state: "pass",
        label: "Execution has a matching generation-bound terminal settlement receipt".into(),
        reason_codes: vec!["terminal_receipt_matches"],
        evidence_refs,
    }
}

fn outcome_quality_axis(run_id: Uuid, verdict: Option<&Value>) -> TrustAxis {
    let Some(envelope) = verdict else {
        return TrustAxis {
            state: "not_evaluated",
            label: "Result quality has not been independently evaluated".into(),
            reason_codes: vec!["quality_evidence_missing"],
            evidence_refs: Vec::new(),
        };
    };
    let evidence_refs =
        projected_event_ref("outcome_quality_verdict", envelope, "event_id", "event_seq")
            .into_iter()
            .collect::<Vec<_>>();
    let payload = envelope.get("payload").and_then(Value::as_object);
    let instrument = payload
        .and_then(|value| value.get("instrument"))
        .and_then(Value::as_object);
    let instrument_is_verified =
        envelope.get("instrument_verified").and_then(Value::as_bool) == Some(true);
    let required_text = |object: Option<&serde_json::Map<String, Value>>, key: &str| {
        object
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    };
    let run_id_text = run_id.to_string();
    let evaluated_at_is_valid = payload
        .and_then(|value| value.get("evaluated_at"))
        .and_then(Value::as_str)
        .is_some_and(|value| DateTime::parse_from_rfc3339(value).is_ok());
    let expires_at_is_valid = payload
        .and_then(|value| value.get("expires_at"))
        .and_then(Value::as_str)
        .is_some_and(|value| DateTime::parse_from_rfc3339(value).is_ok());
    let eval_run_id_is_valid = instrument
        .and_then(|value| value.get("eval_run_id"))
        .and_then(Value::as_str)
        .is_some_and(|value| Uuid::parse_str(value).is_ok());
    let underlying_evidence_is_valid = payload
        .and_then(|value| value.get("evidence_refs"))
        .and_then(Value::as_array)
        .is_some_and(|refs| {
            !refs.is_empty()
                && refs.iter().all(|reference| {
                    required_text(reference.as_object(), "kind")
                        && required_text(reference.as_object(), "id")
                })
        });
    let shape_is_valid = payload.is_some_and(|value| {
        value.get("schema").and_then(Value::as_str)
            == Some("hsm.company_os.outcome_quality_verdict.v1")
            && value.get("run_id").and_then(Value::as_str) == Some(run_id_text.as_str())
            && required_text(payload, "evaluator")
            && evaluated_at_is_valid
            && expires_at_is_valid
            && eval_run_id_is_valid
            && required_text(instrument, "scorer_version")
            && required_text(instrument, "dataset_content_hash")
            && underlying_evidence_is_valid
    });
    let state = payload
        .and_then(|value| value.get("state"))
        .and_then(Value::as_str);
    if !shape_is_valid || !matches!(state, Some("pass" | "fail" | "needs_review")) {
        return TrustAxis {
            state: "needs_review",
            label: "Quality evidence is present but malformed".into(),
            reason_codes: vec!["quality_verdict_invalid"],
            evidence_refs,
        };
    }
    // Keep the signed verdict payload intact, even when later feedback
    // changes the effective quality shown to an operator.
    match envelope.get("feedback_kind").and_then(Value::as_str) {
        Some("blocker") => {
            return TrustAxis {
                state: "fail",
                label: "A human reported a blocker on this run".into(),
                reason_codes: vec!["human_blocker"],
                evidence_refs,
            }
        }
        Some("correction") if state == Some("pass") => {
            return TrustAxis {
                state: "needs_review",
                label: "A human correction requires review".into(),
                reason_codes: vec!["human_correction"],
                evidence_refs,
            }
        }
        _ => {}
    }
    if !instrument_is_verified {
        return TrustAxis {
            state: "not_evaluated",
            label: "Quality evidence does not match the current evaluation instrument".into(),
            reason_codes: vec!["quality_instrument_revision_mismatch"],
            evidence_refs,
        };
    }
    let freshness_is_verified =
        envelope.get("freshness_verified").and_then(Value::as_bool) == Some(true);
    if !freshness_is_verified {
        return TrustAxis {
            state: "not_evaluated",
            label: "Quality evidence has expired and must be re-evaluated".into(),
            reason_codes: vec!["quality_evidence_stale"],
            evidence_refs,
        };
    }

    let review = match envelope.get("evaluation_kind").and_then(Value::as_str) {
        Some("receipt_conformance") => Some((
            "quality_receipt_conformance",
            "Execution receipts alone cannot establish business quality",
        )),
        Some("human_review") => Some((
            "quality_human_review",
            "A human review was recorded without an independent business evaluation",
        )),
        Some("unverified") => Some((
            "quality_business_evidence_missing",
            "The result lacks a qualifying company evaluation",
        )),
        _ => None,
    };
    if let Some((reason, label)) = review {
        return TrustAxis {
            state: if state == Some("fail") {
                "fail"
            } else {
                "needs_review"
            },
            label: label.into(),
            reason_codes: vec![reason],
            evidence_refs,
        };
    }

    match state.expect("validated quality state") {
        "pass" => TrustAxis {
            state: "pass",
            label: "Result passed an independently versioned quality evaluation".into(),
            reason_codes: vec!["quality_evaluation_passed"],
            evidence_refs,
        },
        "fail" => TrustAxis {
            state: "fail",
            label: "Result failed an independently versioned quality evaluation".into(),
            reason_codes: vec!["quality_evaluation_failed"],
            evidence_refs,
        },
        _ => TrustAxis {
            state: "needs_review",
            label: "Independent quality evaluation requires human review".into(),
            reason_codes: vec!["quality_evaluation_needs_review"],
            evidence_refs,
        },
    }
}

fn build_trust_verdict(
    run_id: Uuid,
    status: RunStatus,
    dispatch_generation: Option<&str>,
    receipts: &Value,
    quality_verdict: Option<&Value>,
) -> TrustVerdict {
    let execution_integrity = execution_integrity_axis(status, dispatch_generation, receipts);
    let outcome_quality = outcome_quality_axis(run_id, quality_verdict);
    let recommendation = match (execution_integrity.state, outcome_quality.state) {
        ("fail", _) => "Do not trust the result until execution-settlement evidence is repaired.",
        ("unknown", _) => "Wait for or inspect canonical settlement before relying on the result.",
        ("pass", "pass") => "Execution and outcome quality are both verified for this run.",
        ("pass", "fail") => "Execution is verified, but the result failed quality evaluation.",
        ("pass", "needs_review") => {
            "Execution is verified; review the quality evidence before accepting the result."
        }
        _ => "Execution is verified; result quality has not been evaluated.",
    };
    TrustVerdict {
        schema: "hsm.company_os.trust_verdict.v1",
        execution_integrity,
        outcome_quality,
        recommendation,
        quality_evidence: quality_evidence_binding(quality_verdict),
    }
}

fn checked_proposition(
    code: &'static str,
    statement: &'static str,
    axis: &TrustAxis,
) -> StoryClaimCheck {
    let (status, reason_code) = match axis.state {
        "pass" if !axis.evidence_refs.is_empty() => ("supported", "canonical_evidence_passed"),
        "pass" => ("unverified", "passing_axis_has_no_evidence_ref"),
        "fail" => ("contradicted", "canonical_evidence_failed"),
        _ => ("unverified", "canonical_evidence_incomplete"),
    };
    StoryClaimCheck {
        code,
        statement,
        status,
        reason_code,
        evidence_refs: axis.evidence_refs.clone(),
    }
}

fn claim_checks(trust: &TrustVerdict, has_summary: bool) -> Vec<StoryClaimCheck> {
    let mut checks = vec![
        checked_proposition(
            "execution_integrity",
            "This run has verified execution integrity.",
            &trust.execution_integrity,
        ),
        checked_proposition(
            "outcome_quality",
            "This run passed its outcome quality evaluation.",
            &trust.outcome_quality,
        ),
    ];
    if has_summary {
        checks.push(StoryClaimCheck {
            code: "summary_accuracy",
            statement: "The free-text run summary accurately describes the evidence.",
            status: "unverified",
            reason_code: "summary_semantics_not_checked",
            evidence_refs: Vec::new(),
        });
    }
    checks
}

fn build_story(company_id: Uuid, row: StorySnapshotRow) -> Result<RunStory, ApiError> {
    let status = RunStatus::parse_agent_run(&row.status).map_err(|message| {
        internal_message(format!(
            "stored run status is outside the canonical vocabulary: {message}"
        ))
    })?;
    let terminal = status.is_finished();
    let settlement_pending = status == RunStatus::SettlementPending;
    let trust = build_trust_verdict(
        row.run_id,
        status,
        row.dispatch_generation.as_deref(),
        &row.terminal_run_receipts.0,
        row.quality_verdict.as_ref().map(|value| &value.0),
    );
    let claim_checks = claim_checks(&trust, row.summary.is_some() && !settlement_pending);
    let mut frames = json_array(row.frames.0);
    let mut events = json_array(row.events.0);
    let decisions = json_array(row.decisions.0);
    let snapshots = json_array(row.snapshots.0);
    let rewind_points = json_array(row.rewind_points.0);
    let forks = json_array(row.forks.0);
    let subagents = json_array(row.subagents.0);
    let artifacts = json_array(row.artifacts.0);
    let spend_events = json_array(row.spend_events.0);
    let bead_correlations = json_array(row.bead_correlations.0);
    let effects = json_array(row.effects.0);
    if settlement_pending {
        mask_pending_results(&mut frames, &mut events);
    }
    decorate_frame_evidence(&mut frames);

    let mode = if frames.is_empty() {
        "legacy"
    } else {
        "workflow"
    };
    let mut reasons = Vec::new();
    if frames.is_empty() {
        reasons.push("legacy_no_workflow_frames");
    }
    if !frames.is_empty() && row.definition.is_none() {
        reasons.push("workflow_definition_unavailable");
    }

    let run_ref = EvidenceRef::new("agent_run", row.run_id);
    let task_refs = row
        .task_id
        .map(|id| vec![EvidenceRef::new("task", id)])
        .unwrap_or_default();
    let blocker = current_blocker(status, &row.task.0, &frames, &run_ref);
    let legal_actions = legal_actions(
        company_id,
        row.run_id,
        status,
        &frames,
        &rewind_points,
        &run_ref,
    );
    let next_action = choose_next_action(status, blocker.as_ref(), &legal_actions, &run_ref);
    let effective_run_contract = project_effective_run_contract(EffectiveRunEvidence {
        status,
        turn_plan: &row.turn_plan.0,
        execution_policy: &row.execution_policy.0,
        usage: &row.usage.0,
        tool_call_total: row.tool_call_total,
        retry_total: row.retry_total,
        subagent_total: row.subagent_total,
        blocker: blocker.as_ref(),
        last_error: row.last_error.as_ref().map(|error| &error.0),
        run_ref: &run_ref,
    });
    let outcome = match status {
        RunStatus::Success => "succeeded",
        RunStatus::Error => "failed",
        RunStatus::Cancelled => "cancelled",
        RunStatus::Waiting => "operator_handoff",
        _ => "active",
    };
    let mut conclusions = vec![StoryConclusion {
        code: "canonical_run_status",
        label: format!("Canonical run status is {}", status.as_str()),
        state: if terminal { "terminal" } else { "active" },
        evidence_refs: vec![run_ref.clone()],
    }];
    let diagnostics = runtime_event_diagnostics(row.run_id, &events, row.event_total, EVENT_LIMIT);
    if !bead_correlations.is_empty() {
        conclusions.push(StoryConclusion {
            code: "bead_correlation_evidence",
            label: "Bead correlation evidence is recorded".into(),
            state: "recorded",
            evidence_refs: bead_correlations
                .iter()
                .filter_map(|value| value.get("id").and_then(Value::as_str))
                .map(|id| EvidenceRef::new("bead_correlation", id))
                .collect(),
        });
    }

    let windows = BTreeMap::from([
        ("events", window(events.len(), EVENT_LIMIT, row.event_total)),
        ("frames", window(frames.len(), FRAME_LIMIT, row.frame_total)),
        (
            "spend_events",
            window(spend_events.len(), RECEIPT_LIMIT, row.spend_total),
        ),
        (
            "decisions",
            window(decisions.len(), DECISION_LIMIT, row.decision_total),
        ),
        (
            "snapshots",
            window(snapshots.len(), RECEIPT_LIMIT, row.snapshot_total),
        ),
        (
            "rewind_points",
            window(rewind_points.len(), RECEIPT_LIMIT, row.rewind_total),
        ),
        ("forks", window(forks.len(), 100, row.fork_total)),
        (
            "subagents",
            window(subagents.len(), 100, row.subagent_total),
        ),
        (
            "artifacts",
            window(artifacts.len(), RECEIPT_LIMIT, row.artifact_total),
        ),
        (
            "bead_correlations",
            window(bead_correlations.len(), RECEIPT_LIMIT, row.bead_total),
        ),
        (
            "effects",
            window(effects.len(), RECEIPT_LIMIT, row.effect_total),
        ),
    ]);

    let completeness = windows.clone();
    Ok(RunStory {
        schema: STORY_SCHEMA,
        revision: row.next_event_seq,
        scope: json!({"company_id":company_id,"run_id":row.run_id,"snapshot":"single_statement","revision":row.next_event_seq}),
        projection: StoryProjection {
            mode,
            degraded: !reasons.is_empty(),
            reasons,
            result_withheld: settlement_pending,
            completeness,
            windows,
        },
        run: CanonicalRun {
            id: row.run_id,
            task_id: row.task_id,
            company_agent_id: row.company_agent_id,
            external_system: row.external_system,
            status: status.as_str().into(),
            terminal,
            outcome,
            settlement_pending,
            result_withheld: settlement_pending,
            started_at: row.started_at,
            finished_at: if settlement_pending {
                None
            } else {
                row.finished_at
            },
            summary: if settlement_pending {
                None
            } else {
                row.summary
            },
            task: row.task.0,
            agent: row.agent.0,
            current_blocker: blocker,
            next_action,
            evidence_refs: std::iter::once(run_ref).chain(task_refs).collect(),
        },
        trust,
        definition: row.definition.map(|value| value.0),
        node_tree: build_node_tree(&frames),
        frames,
        events,
        decisions,
        effective_run_contract,
        economics: json!({"usage":row.usage.0,"spend_events":spend_events}),
        receipts: json!({
            "governed_execution_admission":row.governed_execution_admission.map(|value| value.0),
            "terminal_run_receipts":row.terminal_run_receipts.0,
            "quality_verdict":row.quality_verdict.map(|value| value.0),
            "snapshots":snapshots,
            "rewind_points":rewind_points,
            "forks":forks,
            "subagents":subagents,
            "artifacts":artifacts,
            "bead_correlations":bead_correlations,
            "effects":effects,
        }),
        conclusions,
        claim_checks,
        legal_actions,
        diagnostics,
    })
}

/// Adapt the SQL run-story event projection into the runtime crate's pure,
/// versioned diagnostic reducer. Unknown Company OS event types are retained
/// in the authoritative `events` response but excluded from this disposable
/// kernel projection; the skipped count is explicit so the diagnostic cannot
/// be mistaken for a complete replay of the ledger.
fn runtime_event_diagnostics(
    run_id: Uuid,
    events: &[Value],
    authoritative_total: i64,
    page_limit: i64,
) -> Value {
    let mut observed = Vec::new();
    let mut skipped = 0_u64;
    for event in events {
        let seq = event.get("event_seq").and_then(Value::as_i64).unwrap_or(0);
        let Ok(seq) = u64::try_from(seq) else {
            skipped = skipped.saturating_add(1);
            continue;
        };
        let Some(kind) = runtime_event_kind(event.get("event_type").and_then(Value::as_str)) else {
            skipped = skipped.saturating_add(1);
            continue;
        };
        let payload = event.get("payload").cloned().unwrap_or_else(|| json!({}));
        let Ok(raw) = serde_json::value::RawValue::from_string(
            serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()),
        ) else {
            skipped = skipped.saturating_add(1);
            continue;
        };
        observed.push(AgentEvent {
            protocol_version: 1,
            session_id: Arc::<str>::from(format!("company-run:{run_id}")),
            seq,
            kind,
            payload: raw,
        });
    }
    let projection = fold_projection(&RunSummaryProjection, &observed);
    let invariant_reports = runtime_invariants().evaluate(&observed);
    json!({
        "schema": "hsm.company_os.run_story.runtime_diagnostics.v1",
        "authority": "run_execution_events",
        "advisory": true,
        "run_id": run_id,
        "event_count": events.len(),
        "complete": authoritative_total <= i64::try_from(events.len()).unwrap_or(i64::MAX),
        "truncated": authoritative_total > i64::try_from(events.len()).unwrap_or(i64::MAX),
        "page_limit": page_limit,
        "observed_count": events.len(),
        "authoritative_total": authoritative_total,
        "adapted_event_count": observed.len(),
        "skipped_event_count": skipped,
        "watermark": observed.last().map(|event| event.seq).unwrap_or(0),
        "projection": projection.ok().map(|snapshot| json!({
            "projection_id": snapshot.projection_id,
            "state_version": snapshot.state_version,
            "watermark": snapshot.watermark,
            "view": snapshot.view,
        })),
        "invariants": invariant_reports,
    })
}

fn runtime_event_kind(event_type: Option<&str>) -> Option<AgentEventKind> {
    match event_type.unwrap_or_default() {
        "execution_start" | "run_started" => Some(AgentEventKind::RunStarted),
        "execution_complete" | "run_completed" => Some(AgentEventKind::RunCompleted),
        "execution_error" | "run_failed" | "run_error" => Some(AgentEventKind::RunFailed),
        "tool_start" | "tool_call" => Some(AgentEventKind::ToolCall),
        "tool_complete" | "tool_error" | "tool_result" => Some(AgentEventKind::ToolResult),
        "assistant_message" => Some(AgentEventKind::AssistantMessage),
        "model_call_started" | "model_request" => Some(AgentEventKind::ModelCallStarted),
        "model_call_completed" => Some(AgentEventKind::ModelCallCompleted),
        "model_call_failed" => Some(AgentEventKind::ModelCallFailed),
        "model_attempt_retrying" => Some(AgentEventKind::ModelAttemptRetrying),
        _ => None,
    }
}

fn json_array(value: Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn window(returned: usize, limit: i64, total: i64) -> SectionWindow {
    let truncated = total > i64::try_from(returned).unwrap_or(i64::MAX);
    SectionWindow {
        returned,
        limit,
        total,
        complete: !truncated,
        truncated,
        page_limit: limit,
        observed_count: returned,
        authoritative_total: total,
    }
}

fn decorate_frame_evidence(frames: &mut [Value]) {
    for frame in frames {
        let Some(object) = frame.as_object_mut() else {
            continue;
        };
        let mut refs = Vec::new();
        if let Some(id) = object.get("id").and_then(Value::as_str) {
            refs.push(json!({"kind":"workflow_frame","id":id}));
        }
        if let Some(approval) = object.get("approval").and_then(Value::as_object) {
            if let Some(id) = approval.get("id").and_then(Value::as_str) {
                refs.push(json!({"kind":"approval_request","id":id}));
            }
        }
        if let Some(wait) = object.get("wait").and_then(Value::as_object) {
            if let Some(id) = wait.get("id").and_then(Value::as_str) {
                refs.push(json!({"kind":"wait_condition","id":id}));
            }
        }
        if let Some(checkpoint) = object.get("checkpoint").and_then(Value::as_object) {
            if let Some(id) = checkpoint.get("id").and_then(Value::as_str) {
                refs.push(json!({"kind":"workflow_frame_checkpoint","id":id}));
            }
            if let Some(id) = checkpoint.get("rewind_point_id").and_then(Value::as_str) {
                refs.push(json!({"kind":"rewind_point","id":id}));
            }
            if let Some(id) = checkpoint
                .get("snapshot_artifact_id")
                .and_then(Value::as_str)
            {
                refs.push(json!({"kind":"snapshot","id":id}));
            }
        }
        object.insert("evidence_refs".into(), Value::Array(refs));
    }
}

fn mask_pending_results(frames: &mut [Value], events: &mut [Value]) {
    for frame in frames {
        let Some(object) = frame.as_object_mut() else {
            continue;
        };
        object.insert("output_digest".into(), Value::Null);
        object.insert("output_refs".into(), json!([]));
        object.insert(
            "executor_evidence".into(),
            json!({"redacted":true,"result_withheld_until_settlement":true}),
        );
    }
    for event in events {
        let Some(object) = event.as_object_mut() else {
            continue;
        };
        object.insert("tool_name".into(), Value::Null);
        object.insert(
            "payload".into(),
            json!({"external_close_required":true,"result_withheld_until_settlement":true}),
        );
    }
}

fn build_node_tree(frames: &[Value]) -> Vec<Value> {
    let mut nodes: BTreeMap<(i64, String, i64, i64, String), Vec<&Value>> = BTreeMap::new();
    for frame in frames {
        let node_id = frame
            .get("node_id")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let order = frame
            .get("node_order")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        let parent_frame_id = frame
            .get("parent_frame_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let iteration_index = frame
            .get("iteration_index")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let child_index = frame
            .get("composition_child_index")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        nodes
            .entry((
                order,
                parent_frame_id,
                iteration_index,
                child_index,
                node_id,
            ))
            .or_default()
            .push(frame);
    }
    nodes
        .into_iter()
        .map(
            |((node_order, parent_frame_id, iteration_index, child_index, node_id), attempts)| {
            let latest = attempts.last().copied().unwrap_or(&Value::Null);
            let node_key = format!(
                "{}:{}:{}:{}",
                if parent_frame_id.is_empty() { "root" } else { &parent_frame_id },
                iteration_index,
                child_index,
                node_id
            );
            json!({
                "node_key":node_key,
                "node_id":node_id,
                "node_kind":latest.get("node_kind"),
                "node_order":node_order,
                "parent_frame_id":latest.get("parent_frame_id"),
                "iteration_index":latest.get("iteration_index"),
                "composition_child_index":latest.get("composition_child_index"),
                "isolation_key":latest.get("isolation_key"),
                "status":latest.get("status"),
                "latest_frame_id":latest.get("id"),
                "frame_ids":attempts.iter().filter_map(|frame| frame.get("id")).collect::<Vec<_>>(),
                "evidence_refs":latest.get("evidence_refs").cloned().unwrap_or_else(|| json!([])),
            })
        },
        )
        .collect()
}

fn current_blocker(
    status: RunStatus,
    task: &Value,
    frames: &[Value],
    run_ref: &EvidenceRef,
) -> Option<StoryBlocker> {
    if status == RunStatus::SettlementPending {
        return Some(StoryBlocker {
            code: "settlement_pending",
            label: "Canonical task settlement is still required".into(),
            evidence_refs: vec![run_ref.clone()],
        });
    }
    for frame in frames {
        let Some(approval) = frame.get("approval") else {
            continue;
        };
        if approval.get("status").and_then(Value::as_str) == Some("pending") {
            if let Some(id) = approval.get("id").and_then(Value::as_str) {
                return Some(StoryBlocker {
                    code: "approval_pending",
                    label: "A workflow approval decision is required".into(),
                    evidence_refs: vec![EvidenceRef::new("approval_request", id)],
                });
            }
        }
    }
    for frame in frames {
        if let Some(id) = frame
            .get("wait")
            .and_then(|wait| wait.get("id"))
            .and_then(Value::as_str)
        {
            return Some(StoryBlocker {
                code: "wait_condition",
                label: "A durable wait condition has not resolved".into(),
                evidence_refs: vec![EvidenceRef::new("wait_condition", id)],
            });
        }
    }
    if task.get("requires_human").and_then(Value::as_bool) == Some(true) {
        if let Some(id) = task.get("id").and_then(Value::as_str) {
            return Some(StoryBlocker {
                code: "human_required",
                label: "The task requires human attention".into(),
                evidence_refs: vec![EvidenceRef::new("task", id)],
            });
        }
    }
    if let Some(id) = task.get("blocked_by_task_id").and_then(Value::as_str) {
        return Some(StoryBlocker {
            code: "task_dependency",
            label: "The task is blocked by another task".into(),
            evidence_refs: vec![EvidenceRef::new("task", id)],
        });
    }
    None
}

fn legal_actions(
    company_id: Uuid,
    run_id: Uuid,
    status: RunStatus,
    frames: &[Value],
    rewind_points: &[Value],
    run_ref: &EvidenceRef,
) -> Vec<LegalAction> {
    let mut actions = vec![LegalAction {
        id: "inspect",
        label: "Inspect evidence",
        method: None,
        endpoint: None,
        requires_authorization: false,
        evidence_refs: vec![run_ref.clone()],
    }];
    for frame in frames {
        let Some(approval) = frame.get("approval") else {
            continue;
        };
        if approval.get("status").and_then(Value::as_str) == Some("pending") {
            if let Some(id) = approval.get("id").and_then(Value::as_str) {
                actions.push(LegalAction {
                    id: "decide_approval",
                    label: "Decide approval",
                    method: Some("POST"),
                    endpoint: Some(format!(
                        "/api/company/companies/{company_id}/workflow-approvals/{id}/decision"
                    )),
                    requires_authorization: true,
                    evidence_refs: vec![EvidenceRef::new("approval_request", id)],
                });
            }
        }
    }
    if status == RunStatus::Running {
        actions.push(LegalAction {
            id: "cancel",
            label: "Cancel run",
            method: Some("PATCH"),
            endpoint: Some(format!(
                "/api/company/companies/{company_id}/agent-runs/{run_id}"
            )),
            requires_authorization: true,
            evidence_refs: vec![run_ref.clone()],
        });
    }
    for point in rewind_points {
        if point.get("status").and_then(Value::as_str) != Some("active") {
            continue;
        }
        if let Some(snapshot_id) = point.get("snapshot_id").and_then(Value::as_str) {
            actions.push(LegalAction {
                id: "rewind",
                label: "Restore rewind point",
                method: Some("POST"),
                endpoint: Some(format!(
                    "/api/company/companies/{company_id}/agent-runs/{run_id}/rewind-points/{snapshot_id}/restore"
                )),
                requires_authorization: true,
                evidence_refs: vec![EvidenceRef::new("rewind_point", snapshot_id)],
            });
        }
    }
    actions
}

fn choose_next_action(
    status: RunStatus,
    blocker: Option<&StoryBlocker>,
    actions: &[LegalAction],
    run_ref: &EvidenceRef,
) -> LegalAction {
    if blocker.map(|blocker| blocker.code) == Some("approval_pending") {
        if let Some(action) = actions.iter().find(|action| action.id == "decide_approval") {
            return action.clone();
        }
    }
    let (id, label) = match status {
        RunStatus::SettlementPending => ("await_settlement", "Await canonical settlement"),
        RunStatus::Deferred => ("await_condition", "Await durable condition"),
        RunStatus::Success | RunStatus::Error | RunStatus::Cancelled | RunStatus::Waiting => {
            ("inspect", "Inspect evidence")
        }
        _ => ("monitor", "Monitor run"),
    };
    LegalAction {
        id,
        label,
        method: None,
        endpoint: None,
        requires_authorization: false,
        evidence_refs: vec![run_ref.clone()],
    }
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    internal_message(error.to_string())
}

fn internal_message(message: String) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":message})),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[test]
    fn claim_checks_do_not_certify_an_unchecked_summary() {
        let row = snapshot("success", json!([]), json!([]));
        let story = build_story(Uuid::new_v4(), row).expect("story");
        let summary = story
            .claim_checks
            .iter()
            .find(|claim| claim.code == "summary_accuracy")
            .expect("summary check");
        assert_eq!(summary.status, "unverified");
        assert_eq!(summary.reason_code, "summary_semantics_not_checked");
    }

    #[test]
    fn claim_checks_follow_canonical_axes_and_expose_their_source_envelopes() {
        let story = build_story(Uuid::new_v4(), settled_snapshot("pass")).expect("story");
        assert!(story
            .claim_checks
            .iter()
            .filter(|claim| claim.code != "summary_accuracy")
            .all(|claim| claim.status == "supported" && !claim.evidence_refs.is_empty()));
        assert_eq!(
            story.receipts["terminal_run_receipts"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            story.receipts["quality_verdict"]["payload"]["state"],
            "pass"
        );

        let mut failed = settled_snapshot("fail");
        failed.terminal_run_receipts.0[0]["status"] = json!("error");
        let story = build_story(Uuid::new_v4(), failed).expect("story");
        assert!(story
            .claim_checks
            .iter()
            .filter(|claim| claim.code != "summary_accuracy")
            .all(|claim| claim.status == "contradicted"));

        let story =
            build_story(Uuid::new_v4(), snapshot("running", json!([]), json!([]))).expect("story");
        assert!(story
            .claim_checks
            .iter()
            .all(|claim| claim.status == "unverified"));
    }

    fn snapshot(status: &str, frames: Value, events: Value) -> StorySnapshotRow {
        StorySnapshotRow {
            run_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            company_agent_id: None,
            external_system: "hsm".into(),
            status: status.into(),
            started_at: Utc::now(),
            finished_at: Some(Utc::now()),
            summary: Some("untrusted terminal-looking summary".into()),
            next_event_seq: 7,
            dispatch_generation: None,
            turn_plan: SqlxJson(json!({})),
            execution_policy: SqlxJson(json!({})),
            governed_execution_admission: None,
            tool_call_total: 0,
            retry_total: 0,
            last_error: None,
            task: SqlxJson(
                json!({"id":Uuid::new_v4(),"title":"Task","state":"in_progress","requires_human":false,"blocked_by_task_id":null}),
            ),
            agent: SqlxJson(json!({})),
            definition: if frames.as_array().is_some_and(|frames| !frames.is_empty()) {
                Some(SqlxJson(json!({"id":Uuid::new_v4(),"version":1})))
            } else {
                None
            },
            frames: SqlxJson(frames),
            frame_total: 0,
            events: SqlxJson(events),
            event_total: 0,
            decisions: SqlxJson(json!([])),
            decision_total: 0,
            usage: SqlxJson(json!({"known":false})),
            spend_events: SqlxJson(json!([])),
            spend_total: 0,
            snapshots: SqlxJson(json!([])),
            snapshot_total: 0,
            rewind_points: SqlxJson(json!([])),
            rewind_total: 0,
            forks: SqlxJson(json!([])),
            fork_total: 0,
            subagents: SqlxJson(json!([])),
            subagent_total: 0,
            artifacts: SqlxJson(json!([])),
            artifact_total: 0,
            bead_correlations: SqlxJson(json!([])),
            bead_total: 0,
            effects: SqlxJson(json!([])),
            effect_total: 0,
            terminal_run_receipts: SqlxJson(json!([])),
            quality_verdict: None,
        }
    }

    fn quality_verdict(run_id: Uuid, state: &str) -> SqlxJson<Value> {
        SqlxJson(json!({
            "event_id": Uuid::new_v4(),
            "instrument_verified": true,
            "freshness_verified": true,
            "payload": {
                "schema": "hsm.company_os.outcome_quality_verdict.v1",
                "run_id": run_id,
                "state": state,
                "evaluator": "quality-pack-verifier",
                "evaluated_at": "2026-09-06T12:00:00Z",
                "expires_at": "2099-09-13T12:00:00Z",
                "instrument": {
                    "eval_run_id": Uuid::new_v4(),
                    "scorer_version": "scorer-v1",
                    "dataset_content_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "evidence_refs": [{
                    "kind": "company_eval_run",
                    "id": Uuid::new_v4()
                }]
            }
        }))
    }

    fn settled_snapshot(quality_state: &str) -> StorySnapshotRow {
        let mut row = snapshot("success", json!([]), json!([]));
        row.dispatch_generation = Some(Uuid::new_v4().to_string());
        row.terminal_run_receipts = SqlxJson(json!([{
            "id": Uuid::new_v4(),
            "seq": 9,
            "event_type": "execution_complete",
            "status": "success",
            "terminal_fingerprint": "sha256:terminal-result"
        }]));
        row.quality_verdict = Some(quality_verdict(row.run_id, quality_state));
        row
    }

    #[test]
    fn trust_verdict_keeps_execution_and_quality_as_independent_axes() {
        let both_pass = build_story(Uuid::new_v4(), settled_snapshot("pass")).unwrap();
        assert_eq!(both_pass.trust.execution_integrity.state, "pass");
        assert_eq!(both_pass.trust.outcome_quality.state, "pass");

        let quality_fail = build_story(Uuid::new_v4(), settled_snapshot("fail")).unwrap();
        assert_eq!(quality_fail.trust.execution_integrity.state, "pass");
        assert_eq!(quality_fail.trust.outcome_quality.state, "fail");
        assert!(quality_fail.trust.recommendation.contains("failed quality"));

        let mut integrity_fail = settled_snapshot("pass");
        integrity_fail.terminal_run_receipts.0[0]["status"] = json!("error");
        let integrity_fail = build_story(Uuid::new_v4(), integrity_fail).unwrap();
        assert_eq!(integrity_fail.trust.execution_integrity.state, "fail");
        assert_eq!(integrity_fail.trust.outcome_quality.state, "pass");
        assert!(integrity_fail.trust.recommendation.contains("Do not trust"));

        let mut both_fail = settled_snapshot("fail");
        both_fail.terminal_run_receipts = SqlxJson(json!([]));
        let both_fail = build_story(Uuid::new_v4(), both_fail).unwrap();
        assert_eq!(both_fail.trust.execution_integrity.state, "fail");
        assert_eq!(both_fail.trust.outcome_quality.state, "fail");
    }

    #[test]
    fn trust_verdict_covers_all_twelve_axis_combinations_without_aggregate_green() {
        let positive = "Execution and outcome quality are both verified for this run.";
        for execution_state in ["pass", "fail", "unknown"] {
            for quality_state in ["pass", "fail", "needs_review", "not_evaluated"] {
                let mut row = settled_snapshot(if quality_state == "not_evaluated" {
                    "pass"
                } else {
                    quality_state
                });
                if quality_state == "not_evaluated" {
                    row.quality_verdict = None;
                }
                match execution_state {
                    "pass" => {}
                    "fail" => row.terminal_run_receipts.0[0]["status"] = json!("error"),
                    "unknown" => {
                        row.dispatch_generation = None;
                        row.terminal_run_receipts = SqlxJson(json!([]));
                    }
                    _ => unreachable!(),
                }

                let story = build_story(Uuid::new_v4(), row).unwrap();
                assert_eq!(story.trust.execution_integrity.state, execution_state);
                assert_eq!(story.trust.outcome_quality.state, quality_state);
                assert_eq!(
                    story.trust.recommendation == positive,
                    execution_state == "pass" && quality_state == "pass",
                    "only pass/pass may carry the positive recommendation; got {execution_state}/{quality_state}",
                );
            }
        }
    }

    #[test]
    fn trust_verdict_never_turns_missing_or_invalid_quality_evidence_green() {
        let mut missing = settled_snapshot("pass");
        missing.quality_verdict = None;
        let missing = build_story(Uuid::new_v4(), missing).unwrap();
        assert_eq!(missing.trust.execution_integrity.state, "pass");
        assert_eq!(missing.trust.outcome_quality.state, "not_evaluated");
        assert!(missing.trust.recommendation.contains("not been evaluated"));

        let mut invalid = settled_snapshot("pass");
        invalid.quality_verdict = Some(SqlxJson(json!({
            "event_id": Uuid::new_v4(),
            "payload": {
                "schema": "hsm.company_os.outcome_quality_verdict.v1",
                "run_id": invalid.run_id,
                "state": "pass"
            }
        })));
        let invalid = build_story(Uuid::new_v4(), invalid).unwrap();
        assert_eq!(invalid.trust.outcome_quality.state, "needs_review");
        assert_eq!(
            invalid.trust.outcome_quality.reason_codes,
            vec!["quality_verdict_invalid"]
        );

        let mut stale = settled_snapshot("pass");
        stale.quality_verdict.as_mut().unwrap().0["freshness_verified"] = json!(false);
        let stale = build_story(Uuid::new_v4(), stale).unwrap();
        assert_eq!(stale.trust.outcome_quality.state, "not_evaluated");
        assert_eq!(
            stale.trust.outcome_quality.reason_codes,
            vec!["quality_evidence_stale"]
        );

        let mut mismatched = settled_snapshot("pass");
        mismatched.quality_verdict.as_mut().unwrap().0["instrument_verified"] = json!(false);
        let mismatched = build_story(Uuid::new_v4(), mismatched).unwrap();
        assert_eq!(mismatched.trust.outcome_quality.state, "not_evaluated");
        assert_eq!(
            mismatched.trust.outcome_quality.reason_codes,
            vec!["quality_instrument_revision_mismatch"]
        );
    }

    #[test]
    fn public_trust_binding_preserves_recorded_provenance_and_unknown_missing_evidence() {
        let row = settled_snapshot("pass");
        let recorded = row.quality_verdict.as_ref().unwrap().0["payload"].clone();
        let story = serde_json::to_value(build_story(Uuid::new_v4(), row).unwrap()).unwrap();
        let binding = &story["trust"]["quality_evidence"];
        assert_eq!(binding["evaluated_at"], recorded["evaluated_at"]);
        assert_eq!(binding["expires_at"], recorded["expires_at"]);
        assert_eq!(
            binding["eval_run_id"],
            recorded["instrument"]["eval_run_id"]
        );
        assert_eq!(
            binding["scorer_version"],
            recorded["instrument"]["scorer_version"]
        );
        assert_eq!(
            binding["dataset_content_hash"],
            recorded["instrument"]["dataset_content_hash"]
        );
        assert_eq!(binding["instrument_verified"], json!(true));
        assert_eq!(binding["freshness_verified"], json!(true));

        let mut missing = settled_snapshot("pass");
        missing.quality_verdict = None;
        let missing = serde_json::to_value(build_story(Uuid::new_v4(), missing).unwrap()).unwrap();
        assert!(missing["trust"]["quality_evidence"]["evaluated_at"].is_null());
        assert!(missing["trust"]["quality_evidence"]["instrument_verified"].is_null());
        assert!(missing["trust"]["quality_evidence"]["freshness_verified"].is_null());
        assert_eq!(
            missing["trust"]["outcome_quality"]["state"],
            "not_evaluated"
        );
    }

    #[test]
    fn trust_verdict_keeps_active_and_legacy_terminal_runs_unproven() {
        let active =
            build_story(Uuid::new_v4(), snapshot("running", json!([]), json!([]))).unwrap();
        assert_eq!(active.trust.execution_integrity.state, "unknown");
        assert_eq!(active.trust.outcome_quality.state, "not_evaluated");

        let legacy =
            build_story(Uuid::new_v4(), snapshot("success", json!([]), json!([]))).unwrap();
        assert_eq!(legacy.trust.execution_integrity.state, "unknown");
        assert_eq!(
            legacy.trust.execution_integrity.reason_codes,
            vec!["dispatch_generation_missing"]
        );
    }

    #[test]
    fn canonical_status_overrules_terminal_looking_claims() {
        let company_id = Uuid::new_v4();
        let story = build_story(
            company_id,
            snapshot(
                "running",
                json!([]),
                json!([{"event_type":"execution_complete"}]),
            ),
        )
        .unwrap();
        assert!(!story.run.terminal);
        assert_eq!(story.run.outcome, "active");
        assert_eq!(story.run.status, "running");
        assert_eq!(story.diagnostics["advisory"], true);
        let contract = serde_json::to_value(&story.effective_run_contract).unwrap();
        assert_eq!(
            contract["schema"],
            "hsm.company_os.effective_run_contract.v1"
        );
        assert_eq!(contract["terminal"]["code"], "in_progress");
    }

    #[test]
    fn settlement_pending_withholds_result_and_never_projects_success() {
        let company_id = Uuid::new_v4();
        let story = build_story(
            company_id,
            snapshot(
                "settlement_pending",
                json!([{"id":Uuid::new_v4(),"node_id":"implement","node_order":0,"status":"settlement_pending","output_digest":"sha256:secret","output_refs":["secret"]}]),
                json!([{"event_type":"execution_settlement_pending","payload":{"result_withheld_until_settlement":true}}]),
            ),
        )
        .unwrap();
        assert!(!story.run.terminal);
        assert_eq!(story.run.outcome, "active");
        assert!(story.run.summary.is_none());
        assert!(story.run.finished_at.is_none());
        assert!(story.projection.result_withheld);
        assert!(story.frames[0]["output_digest"].is_null());
        assert_eq!(story.frames[0]["output_refs"], json!([]));
        assert_eq!(
            story.run.current_blocker.unwrap().code,
            "settlement_pending"
        );
    }

    #[test]
    fn decision_cards_remain_visible_during_settlement_without_unmasking_results() {
        let decision_id = Uuid::new_v4();
        let mut row = snapshot(
            "settlement_pending",
            json!([{"id":Uuid::new_v4(),"node_id":"implement","node_order":0,"status":"settlement_pending","output_digest":"sha256:secret","output_refs":["secret"]}]),
            json!([{"event_type":"execution_settlement_pending","payload":{"result_withheld_until_settlement":true}}]),
        );
        row.decisions = SqlxJson(json!([{
            "schema":"hsm.company_os.run_story.decision_card.v1",
            "id":decision_id,
            "status":{"state":"available","reason_code":"validated_decision_evidence"},
            "chosen_action":"thin_local",
            "effective_action":"frontier",
            "evidence":{"candidates":[{"action":"thin_local","probability":0.75}]},
            "evidence_refs":[{"kind":"trace_router_decision","id":decision_id}],
            "source":{"kind":"trace_router_decision","id":decision_id,"projection":"authoritative_row"}
        }]));
        row.decision_total = 1;

        let story = build_story(Uuid::new_v4(), row).unwrap();
        assert_eq!(story.decisions.len(), 1);
        assert_eq!(story.decisions[0]["status"]["state"], "available");
        assert_eq!(
            story.decisions[0]["evidence"]["candidates"][0]["probability"],
            0.75
        );
        assert!(story.frames[0]["output_digest"].is_null());
        assert_eq!(story.frames[0]["output_refs"], json!([]));
        assert_eq!(story.projection.windows["decisions"].authoritative_total, 1);
    }

    #[test]
    fn decision_window_keeps_invalid_and_legacy_rows_visible() {
        let mut row = snapshot("running", json!([]), json!([]));
        row.decisions = SqlxJson(json!([
            {"id":Uuid::new_v4(),"status":{"state":"invalid","reason_code":"probability_sum_mismatch"}},
            {"id":Uuid::new_v4(),"status":{"state":"legacy_unavailable","reason_code":"legacy_decision_evidence_missing"}}
        ]));
        row.decision_total = 3;

        let story = build_story(Uuid::new_v4(), row).unwrap();
        assert_eq!(story.decisions.len(), 2);
        assert_eq!(story.decisions[0]["status"]["state"], "invalid");
        assert_eq!(story.decisions[1]["status"]["state"], "legacy_unavailable");
        let window = &story.projection.windows["decisions"];
        assert_eq!(window.observed_count, 2);
        assert_eq!(window.authoritative_total, 3);
        assert!(window.truncated);
        assert!(!window.complete);
    }

    #[test]
    fn legacy_runs_degrade_explicitly_without_synthesizing_nodes() {
        let story = build_story(Uuid::new_v4(), snapshot("success", json!([]), json!([]))).unwrap();
        assert_eq!(story.projection.mode, "legacy");
        assert!(story.projection.degraded);
        assert_eq!(story.projection.reasons, vec!["legacy_no_workflow_frames"]);
        assert!(story.node_tree.is_empty());
        assert!(story.run.terminal);
    }

    #[test]
    fn node_tree_uses_latest_attempt_and_preserves_evidence_identity() {
        let node_id = "implement";
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let story = build_story(
            Uuid::new_v4(),
            snapshot(
                "running",
                json!([
                    {"id":first,"node_id":node_id,"node_kind":"task","node_order":0,"attempt":1,"status":"interrupted"},
                    {"id":second,"node_id":node_id,"node_kind":"task","node_order":0,"attempt":2,"status":"running"}
                ]),
                json!([]),
            ),
        )
        .unwrap();
        assert_eq!(story.node_tree.len(), 1);
        assert_eq!(story.node_tree[0]["latest_frame_id"], json!(second));
        assert_eq!(story.node_tree[0]["status"], "running");
        assert_eq!(
            story.frames[1]["evidence_refs"][0]["kind"],
            "workflow_frame"
        );
    }

    #[test]
    fn node_tree_preserves_parallel_parent_and_loop_iteration_identity() {
        let parent = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let story = build_story(
            Uuid::new_v4(),
            snapshot(
                "running",
                json!([
                    {"id":parent,"node_id":"repair-loop","node_kind":"loop","node_order":0,"attempt":1,"status":"running","parent_frame_id":null,"iteration_index":null,"composition_child_index":null},
                    {"id":first,"node_id":"validate","node_kind":"task","node_order":1,"attempt":1,"status":"failed","parent_frame_id":parent,"iteration_index":1,"composition_child_index":0,"isolation_key":"iteration-1"},
                    {"id":second,"node_id":"validate","node_kind":"task","node_order":1,"attempt":1,"status":"running","parent_frame_id":parent,"iteration_index":2,"composition_child_index":0,"isolation_key":"iteration-2"}
                ]),
                json!([{
                    "id":Uuid::new_v4(),
                    "event_type":"workflow_loop_iteration_child_admitted",
                    "workflow_frame_id":parent,
                    "workflow_node_id":"repair-loop",
                    "workflow_attempt":1,
                    "payload":{"iteration":2}
                }]),
            ),
        )
        .unwrap();
        assert_eq!(story.node_tree.len(), 3);
        assert_eq!(story.node_tree[1]["iteration_index"], 1);
        assert_eq!(story.node_tree[2]["iteration_index"], 2);
        assert_ne!(
            story.node_tree[1]["node_key"],
            story.node_tree[2]["node_key"]
        );
        assert_eq!(story.node_tree[2]["parent_frame_id"], json!(parent));
        assert_eq!(
            story.events[0]["event_type"],
            "workflow_loop_iteration_child_admitted"
        );
        assert_eq!(story.events[0]["payload"]["iteration"], 2);
    }

    #[test]
    fn event_window_reports_truncation_without_hiding_total() {
        let mut row = snapshot("running", json!([]), Value::Array(vec![json!({}); 500]));
        row.event_total = 501;
        let story = build_story(Uuid::new_v4(), row).unwrap();
        let window = story.projection.windows.get("events").unwrap();
        assert_eq!(window.returned, 500);
        assert_eq!(window.total, 501);
        assert!(window.truncated);
        assert!(!window.complete);
        assert_eq!(window.page_limit, EVENT_LIMIT);
        assert_eq!(window.observed_count, 500);
        assert_eq!(window.authoritative_total, 501);
        assert_eq!(
            story.projection.completeness["events"].authoritative_total,
            501
        );
        assert_eq!(story.diagnostics["authoritative_total"], 501);
        assert_eq!(story.diagnostics["truncated"], true);
    }

    async fn seed_company_task_run(pool: &PgPool, slug: &str, status: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(format!("{slug} company"))
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Run story task','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,summary,meta)
               VALUES($1,$2,$3,'terminal-looking summary',
                      '{"verified_run_status":"succeeded"}'::jsonb) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(status)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id, run_id)
    }

    /// Review R11: the run story did not join the governed effects a run
    /// caused, so an operator could not follow a run to its external effects
    /// and their approval/settlement receipts. The join uses the server-derived
    /// run (R10), so a caller-chosen `flow.run_id` cannot attach an effect to
    /// another run's story.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn run_story_joins_the_runs_governed_effects_and_their_receipts(pool: PgPool) {
        let (company_id, _task_id, run_id) =
            seed_company_task_run(&pool, "run-story-effects", "running").await;
        let other_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status) VALUES($1,'running') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let effect = |flow: Value, key: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    r#"INSERT INTO company_tool_executions(company_id,tool_key,status,args,flow,idempotency_key)
                       VALUES($1,'gmail.send','success','{}'::jsonb,$2,$3) RETURNING id"#,
                )
                .bind(company_id)
                .bind(SqlxJson(flow))
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let governed = |stored_run: Uuid, bound_run: Uuid| {
            json!({
                "run_id": stored_run,
                "governed_effect": {
                    "state": "committed",
                    "effect_class": "external_mutation",
                    "input_digest": "sha256:input",
                    "descriptor_digest": "sha256:descriptor",
                    "human_approval": {"approval_request_id": Uuid::new_v4(), "decided_by": "operator:alice"},
                    "run_id": bound_run,
                    "run_binding": "agent_live_run"
                }
            })
        };
        let execution_id = effect(governed(run_id, run_id), "story-effect-1").await;
        effect(governed(other_run, other_run), "story-effect-other").await;
        // A bound effect whose top-level flow.run_id names this run is still
        // joined by its server-derived run, which is another one.
        effect(governed(run_id, other_run), "story-effect-forged").await;
        // A pre-R10 row has only the caller's flow.run_id.
        let legacy_id = effect(
            json!({
                "run_id": run_id,
                "governed_effect": {"state": "committed", "effect_class": "external_mutation"}
            }),
            "story-effect-legacy",
        )
        .await;
        sqlx::query(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity) VALUES($1,'mail-agent','authored_tool_effect_prepared','tool_execution',$2,'{}'::jsonb,'info')",
        )
        .bind(company_id)
        .bind(execution_id.to_string())
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company_id, snapshot).unwrap();
        let effects = story.receipts["effects"]
            .as_array()
            .expect("effects section");
        assert_eq!(effects.len(), 2, "only this run's effects: {effects:?}");
        let bound = effects
            .iter()
            .find(|effect| effect["execution_id"] == json!(execution_id))
            .expect("the bound effect is joined");
        assert_eq!(bound["effect_class"], "external_mutation");
        assert_eq!(bound["settlement"], "committed");
        assert_eq!(bound["approved_by"], "operator:alice");
        assert_eq!(bound["run_binding"], "agent_live_run");
        assert_eq!(
            bound["receipts"][0]["action"], "authored_tool_effect_prepared",
            "{effects:?}"
        );
        let legacy = effects
            .iter()
            .find(|effect| effect["execution_id"] == json!(legacy_id))
            .expect("the legacy effect is joined");
        assert_eq!(legacy["run_binding"], "caller_claimed_legacy");
        assert_eq!(story.projection.windows["effects"].authoritative_total, 2);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn readonly_story_reports_only_current_governed_effects(pool: PgPool) {
        let (company, _, run) = seed_company_task_run(&pool, "story-ledger", "running").await;
        let (other, _, other_run) = seed_company_task_run(&pool, "story-foreign", "running").await;
        let flow = |bound| {
            json!({
                "run_id":run,
                "governed_effect":{"run_id":bound,"run_binding":"agent_live_run","state":"committed"}
            })
        };
        for (tenant, key) in [
            (company, "kept"),
            (company, "deleted"),
            (company, "moved"),
            (other, "foreign"),
        ] {
            sqlx::query(
                "INSERT INTO company_tool_executions(company_id,tool_key,status,args,flow,idempotency_key)
                 VALUES($1,'gmail.send','success','{\"opaque\":\"private-operand\"}',$2,$3)",
            ).bind(tenant).bind(SqlxJson(flow(run))).bind(key).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "UPDATE company_tool_executions SET flow=$2 WHERE company_id=$1 AND idempotency_key='moved'",
        ).bind(company).bind(SqlxJson(flow(other_run))).execute(&pool).await.unwrap();
        sqlx::query(
            "UPDATE company_tool_executions SET flow=jsonb_set(flow,'{governed_effect,state}','\"corrected\"')
             WHERE company_id=$1 AND idempotency_key='kept'",
        ).bind(company).execute(&pool).await.unwrap();
        sqlx::query(
            "DELETE FROM company_tool_executions WHERE company_id=$1 AND idempotency_key='deleted'",
        )
        .bind(company)
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company)
            .await
            .unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_readonly")
            .execute(&mut *tx)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company, run).await.unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company, snapshot).unwrap();
        let effects = story.receipts["effects"].as_array().unwrap();
        assert_eq!(story.projection.windows["effects"].authoritative_total, 1);
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0]["idempotency_key"], "kept");
        assert_eq!(effects[0]["settlement"], "corrected");
        assert!(!story.receipts.to_string().contains("private-operand"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn worker_usage_is_deduplicated_and_gateway_accounting_takes_precedence(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "run-story-vendor-usage", "running").await;
        let attempt = Uuid::new_v4();
        for (seq, usage_id, cost) in [
            (1, "a", Some(0.2)),
            (2, "b", Some(0.4)),
            (3, "b", Some(0.4)),
        ] {
            sqlx::query("INSERT INTO task_events(company_id,task_id,seq,event_type,actor,payload) VALUES($1,$2,$3,'coding_worker_usage','test',$4)")
                .bind(company_id).bind(task_id).bind(seq as i64)
                .bind(SqlxJson(json!({
                    "schema":"hsm.company_os.worker_usage.v1", "run_id":run_id,
                    "dispatch_generation":attempt, "provider":"claude", "model":"fixture",
                    "usage":{"usage_id":usage_id,"input_tokens":20,"output_tokens":3,"cost_usd":cost}
                }))).execute(&pool).await.unwrap();
        }
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company_id, snapshot).unwrap();
        assert_eq!(
            story.economics["usage"]["total_tokens"], 46,
            "one repeated result must not double count tokens"
        );
        assert_eq!(
            story.economics["usage"]["cost_usd"], 0.4,
            "CLI cumulative cost must not be summed per turn"
        );

        sqlx::query("INSERT INTO llm_gateway_events(company_id,task_id,run_id,provider,model,prompt_tokens,cached_input_tokens,cache_creation_input_tokens,completion_tokens,total_tokens,cost_usd,latency_ms) VALUES($1,$2,$3,'gateway','fixture',10,3,2,5,15,0.25,100)")
            .bind(company_id).bind(task_id).bind(run_id).execute(&pool).await.unwrap();
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company_id, snapshot).unwrap();
        assert_eq!(
            story.economics["usage"]["total_tokens"], 15,
            "gateway and provider receipts must not be added together"
        );
        assert_eq!(story.economics["usage"]["source"], "llm_gateway_events");
        assert_eq!(story.economics["usage"]["cached_input_tokens"], 3);
        assert_eq!(story.economics["usage"]["cache_creation_input_tokens"], 2);
        assert_eq!(story.economics["usage"]["cache_usage_known_completions"], 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshot_query_joins_workflow_economics_and_exact_approval(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "run-story-workflow", "running").await;
        let definition_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,'reviewed','test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_definition_versions(
                   company_id,definition_id,version,source_text,source_hash,
                   definition_hash,compiled_ir,created_by
               ) VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(SqlxJson(json!({
            "schema":"hsm.company_os.workflow_definition.v2",
            "name":"Reviewed",
            "version":1,
            "root":{"kind":"sequence","id":"root","children":[]}
        })))
        .fetch_one(&pool)
        .await
        .unwrap();
        let approval_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_approval_requests(
                   company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
                   status,requested_by
               ) VALUES($1,'workflow','high','release','workflow_frame','pending','pending','producer')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let frame_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_frames(
                   company_id,workflow_run_id,workflow_task_id,workflow_definition_id,
                   workflow_definition_version_id,definition_version,definition_hash,
                   node_id,node_kind,node_order,attempt,status,approval_request_id,
                   output_refs,executor_evidence
               ) VALUES($1,$2,$3,$4,$5,1,$6,'ship','approval',0,1,'waiting',$7,
                        '[{"artifact":"release-proof"}]'::jsonb,
                        '{"backend":"native"}'::jsonb) RETURNING id"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .bind(definition_id)
        .bind(version_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(approval_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload,
                   workflow_frame_id,workflow_definition_version_id,workflow_node_id,workflow_attempt
               ) VALUES($1,$2,$3,1,'workflow_frame_waiting','{}',$4,$5,'ship',1)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(frame_id)
        .bind(version_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO llm_gateway_events(
                   company_id,task_id,run_id,provider,model,prompt_tokens,
                   completion_tokens,total_tokens,cost_usd,latency_ms
               ) VALUES($1,$2,$3,'openrouter','model-a',10,5,15,0.25,100)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,run_id,kind,amount,unit) VALUES($1,$2,$3,'llm',0.25,'usd')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_readonly")
            .execute(&mut *tx)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company_id, snapshot).unwrap();

        assert_eq!(story.projection.mode, "workflow");
        assert_eq!(story.frames[0]["approval"]["id"], json!(approval_id));
        assert_eq!(story.frames[0]["evidence_refs"][0]["id"], json!(frame_id));
        assert_eq!(story.economics["usage"]["total_tokens"], 15);
        assert_eq!(story.economics["usage"]["cost_usd"], 0.25);
        assert_eq!(story.run.current_blocker.unwrap().code, "approval_pending");
        assert!(story
            .legal_actions
            .iter()
            .any(|action| action.id == "decide_approval"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshot_query_projects_the_exact_git_commit_bound_to_the_run(pool: PgPool) {
        use crate::company_os::vcs_workspace_ledger::{
            begin_vcs_workspace_intent, complete_vcs_workspace_intent, record_vcs_rewind_point,
            record_vcs_workspace_registry, BrokerProducedRewindSnapshot, JjWorkspaceRegistryRecord,
            VcsRewindPhaseBoundary, VcsWorkspaceIntentRequest, VcsWorkspaceMutationCapability,
        };

        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "run-story-git-commit", "success").await;
        let repository_id = Uuid::new_v4();
        let workspace_slug = "workspace-0123456789abcdef0123456789abcdef".to_string();
        let source_root = "/owned/git-source".to_string();
        let target_root = format!("/owned/workspaces/{workspace_slug}");
        let capability = VcsWorkspaceMutationCapability::from_bearer_hash(&"a".repeat(64)).unwrap();
        let request = VcsWorkspaceIntentRequest {
            mutation_capability: capability,
            company_id,
            repository_id,
            repository_generation: 1,
            repository_root_device: 42,
            repository_root_inode: 98,
            backend: "git".into(),
            task_id,
            run_id,
            agent_id: "run-story-test-agent".into(),
            generation: 1,
            workspace_slug: workspace_slug.clone(),
            source_root: source_root.clone(),
            target_root: target_root.clone(),
            repo_store: format!("{source_root}/.git"),
            repo_store_device: 42,
            repo_store_inode: 99,
            git_target: Some(format!("{source_root}/.git")),
            git_target_device: Some(42),
            git_target_inode: Some(99),
        };

        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,1)")
            .bind(company_id)
            .bind(repository_id)
            .bind(&source_root)
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,1,$4,$5,$6,1,'git',$7,now() + interval '1 hour')"#,
        )
        .bind(request.mutation_capability.as_str())
        .bind(company_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&request.agent_id)
        .bind(&workspace_slug)
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();

        let mut workspace = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        record_vcs_workspace_registry(
            &mut workspace,
            &request,
            &JjWorkspaceRegistryRecord {
                name: workspace_slug,
                root: target_root,
                working_copy_commit_id: "b".repeat(40),
            },
        )
        .await
        .unwrap();
        complete_vcs_workspace_intent(&mut workspace, &request)
            .await
            .unwrap();
        workspace.commit().await.unwrap();

        let snapshot_id = Uuid::new_v4();
        let commit = "c".repeat(40);
        record_vcs_rewind_point(
            &pool,
            &request,
            &BrokerProducedRewindSnapshot {
                snapshot_id,
                phase_boundary: VcsRewindPhaseBoundary::Execute,
                content_digest: "d".repeat(64),
                artifact_key: format!("rewind-{}", snapshot_id.simple()),
                vcs_commit_id: commit.clone(),
                vcs_change_id: None,
            },
        )
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company_id, snapshot).unwrap();

        assert_eq!(
            story.receipts["rewind_points"][0]["vcs_commit_id"],
            json!(commit),
            "the trace debugger needs the immutable commit already bound to this run"
        );
        assert_eq!(story.receipts["rewind_points"][0]["backend"], "git");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshot_query_refuses_cross_company_and_masks_bounded_pending_events(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "run-story-pending", "settlement_pending").await;
        let (other_company_id, _, other_run_id) =
            seed_company_task_run(&pool, "run-story-other", "running").await;
        sqlx::query(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,tool_name,payload
               ) SELECT $1,$2,$3,seq,'execution_complete','secret-tool',
                        jsonb_build_object('raw_output','secret-' || seq::text)
                   FROM generate_series(1,501) seq"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, run_id)
            .await
            .unwrap();
        let cross_company = load_story_snapshot(&mut tx, company_id, other_run_id).await;
        tx.commit().await.unwrap();
        assert!(matches!(cross_company, Err((StatusCode::NOT_FOUND, _))));
        let story = build_story(company_id, snapshot).unwrap();

        assert_eq!(story.events.len(), 500);
        assert_eq!(
            story.events[0]["event_type"],
            "execution_settlement_pending"
        );
        assert!(story.events[0]["tool_name"].is_null());
        assert_eq!(
            story.events[0]["payload"]["result_withheld_until_settlement"],
            true
        );
        assert!(story.projection.windows["events"].truncated);
        assert_eq!(story.projection.windows["events"].total, 501);
        assert!(!story.run.terminal);
        assert!(story.run.summary.is_none());
        assert_ne!(company_id, other_company_id);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn fork_branch_masking_follows_the_branchs_own_run_status_not_the_parents(pool: PgPool) {
        // Parent run is already settled; its own branch is still
        // settlement_pending. Masking must key off the branch's run, so the
        // branch's own pre-settlement output_digest and artifacts stay
        // withheld even though the parent run is not pending.
        let (company_id, _parent_task_id, parent_run_id) =
            seed_company_task_run(&pool, "run-story-fork-mask", "success").await;
        let branch_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Branch task','in_progress',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let branch_run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,summary,meta)
               VALUES($1,$2,'settlement_pending','branch summary',
                      '{"verified_run_status":"succeeded"}'::jsonb) RETURNING id"#,
        )
        .bind(company_id)
        .bind(branch_task_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let definition_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,'fork-branch','test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_definition_versions(
                   company_id,definition_id,version,source_text,source_hash,
                   definition_hash,compiled_ir,created_by
               ) VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(SqlxJson(json!({
            "schema":"hsm.company_os.workflow_definition.v2",
            "name":"Fork branch",
            "version":1,
            "root":{"kind":"sequence","id":"root","children":[]}
        })))
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_workflow_frames(
                   company_id,workflow_run_id,workflow_task_id,workflow_definition_id,
                   workflow_definition_version_id,definition_version,definition_hash,
                   node_id,node_kind,node_order,attempt,status,output_digest
               ) VALUES($1,$2,$3,$4,$5,1,$6,'implement','task',0,1,'succeeded',$7)"#,
        )
        .bind(company_id)
        .bind(branch_run_id)
        .bind(branch_task_id)
        .bind(definition_id)
        .bind(version_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(format!("sha256:{}", "c".repeat(64)))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_blob_artifacts(
                   company_id,artifact_type,fil_one_bucket,fil_one_key,byte_size,content_type,run_id
               ) VALUES($1,'result','bucket','branch-artifact-key',12,'text/plain',$2)"#,
        )
        .bind(company_id)
        .bind(branch_run_id)
        .execute(&pool)
        .await
        .unwrap();

        let fork_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_os_run_forks(company_id,parent_run_id,fork_point_sequence,created_by) VALUES($1,$2,0,'test') RETURNING id",
        )
        .bind(company_id)
        .bind(parent_run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let branch_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_os_run_fork_branches(
                   company_id,fork_id,label,workspace_slug,budget_scope,state
               ) VALUES($1,$2,'branch-a','workspace-fork-branch-a','budget-fork-branch-a','executing') RETURNING id"#,
        )
        .bind(company_id)
        .bind(fork_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        crate::company_os::run_fork::bind_branch_run(
            &pool,
            company_id,
            branch_id,
            branch_run_id,
            "test",
        )
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let snapshot = load_story_snapshot(&mut tx, company_id, parent_run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let story = build_story(company_id, snapshot).unwrap();

        let branch = &story.receipts["forks"][0]["branches"][0];
        assert!(
            branch["branch_frames"][0]["output_digest"].is_null(),
            "branch is settlement_pending, so its own output_digest must stay withheld \
             even though the parent run ({parent_run_id}) already settled: {branch:?}"
        );
        assert_eq!(
            branch["evidence_pack"]["artifacts"],
            json!([]),
            "branch is settlement_pending, so its own artifacts must stay withheld \
             even though the parent run already settled: {branch:?}"
        );
    }
}
