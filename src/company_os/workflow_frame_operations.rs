//! Read-first, fail-closed operations over durable workflow frames.
//!
//! This service makes timeline, structured diff, snapshot binding, and replay
//! planning share one frame identity. It does not restore a workspace or spawn
//! a successor run: mutation confirmation stays unavailable until the existing
//! VCS broker and run-fork paths can commit the full lineage atomically enough
//! to recover every crash boundary.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{
    no_db,
    tool_cycle_resume::{
        plan_resume, CallDecision, CheckpointRecord, CycleKey, ProviderResumeDecision,
    },
    verify_company,
};

const TIMELINE_SCHEMA: &str = "hsm.company_os.workflow_frame_timeline.v1";
const DIFF_SCHEMA: &str = "hsm.company_os.workflow_frame_diff.v1";
const PREVIEW_SCHEMA: &str = "hsm.company_os.workflow_frame_operation_preview.v1";
const MUTATION_SCOPE: &str = super::work_package_governance::SCOPE_TASKS;

type ApiError = (StatusCode, Json<Value>);

/// Persist the authenticated handoff before successor preparation crosses its
/// existing fork/task/intent transaction boundaries. The request key makes a
/// response-loss retry idempotent; the preparation helper appends its own
/// completion receipts when all durable work commits.
async fn record_successor_preparation_request_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    run_id: Uuid,
    frame_id: Uuid,
    checkpoint_id: Uuid,
    preparation_key: &str,
) -> Result<Uuid, ApiError> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id
             FROM governance_events
            WHERE company_id=$1
              AND action='workflow_frame_successor_preparation_requested'
              AND subject_type='workflow_frame'
              AND subject_id=$2
              AND payload->>'preparation_key'=$3
            ORDER BY created_at DESC, id DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(frame_id.to_string())
    .bind(preparation_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    if let Some(existing) = existing {
        return Ok(existing);
    }
    let receipt_id = Uuid::new_v4();
    let payload = super::work_package_governance::with_governance(
        json!({
            "schema": "hsm.company_os.workflow_frame_successor_preparation_requested.v1",
            "workflow_run_id": run_id,
            "source_frame_id": frame_id,
            "source_checkpoint_id": checkpoint_id,
            "preparation_key": preparation_key,
        }),
        governance,
    );
    sqlx::query(
        r#"INSERT INTO governance_events
               (id, company_id, actor, action, subject_type, subject_id,
                payload, severity, origin)
           VALUES ($1, $2, $3, 'workflow_frame_successor_preparation_requested',
                   'workflow_frame', $4, $5, 'info', 'system')"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(actor)
    .bind(frame_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(receipt_id)
}

#[derive(Debug, sqlx::FromRow)]
struct SuccessorBranchPreparation {
    fork_id: Uuid,
    parent_run_id: Uuid,
    fork_point_sequence: i64,
    branch_state: String,
    branch_run_id: Option<Uuid>,
    source_prepared: bool,
}

/// Prove that a branch-aware bind is part of the exact frame-targeted
/// successor preparation that created the branch.  The preparation receipt is
/// already an append-only governance record; this check only joins it to the
/// immutable fork/branch projection before the canonical database lineage
/// function is called.  It does not create a second lineage authority.
async fn verify_successor_branch_preparation_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    frame_id: Uuid,
    checkpoint_id: Uuid,
    source_end_event_seq: i64,
    branch_id: Uuid,
) -> Result<SuccessorBranchPreparation, ApiError> {
    let prepared = sqlx::query_as::<_, SuccessorBranchPreparation>(
        r#"SELECT branch.fork_id,
                  fork.parent_run_id,
                  fork.fork_point_sequence,
                  branch.state AS branch_state,
                  branch.branch_run_id,
                  EXISTS (
                      SELECT 1
                        FROM governance_events event
                       WHERE event.company_id = branch.company_id
                         AND event.action = 'workflow_frame_successor_fork_prepared'
                         AND event.subject_type = 'workflow_frame'
                         AND event.subject_id = $3::text
                         AND event.payload->>'source_frame_id' = $3::text
                         AND event.payload->>'source_workflow_run_id' = $2::text
                         AND event.payload->>'source_checkpoint_id' = $4::text
                         AND event.payload->>'source_end_event_seq' = $5::text
                         AND event.payload->>'fork_id' = fork.id::text
                         AND event.payload->>'preparation_key' = fork.successor_preparation_key
                         AND event.payload->'branch_ids' @> jsonb_build_array(branch.id::text)
                  ) AS source_prepared
             FROM company_os_run_fork_branches branch
             JOIN company_os_run_forks fork
               ON fork.company_id = branch.company_id
              AND fork.id = branch.fork_id
            WHERE branch.company_id = $1
              AND branch.id = $6"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(frame_id)
    .bind(checkpoint_id)
    .bind(source_end_event_seq)
    .bind(branch_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    let Some(prepared) = prepared else {
        return Err(not_found("successor branch was not found for this company"));
    };
    if prepared.parent_run_id != run_id
        || prepared.fork_point_sequence != source_end_event_seq
        || !prepared.source_prepared
    {
        return Err(conflict(json!({
            "error": "successor_branch_source_mismatch",
            "code": "successor_branch_source_mismatch",
            "message": "successor branch was not prepared from this exact source frame/checkpoint",
            "branch_id": branch_id,
            "fork_id": prepared.fork_id,
            "source_frame_id": frame_id,
            "source_checkpoint_id": checkpoint_id,
            "source_end_event_seq": source_end_event_seq,
        })));
    }
    Ok(prepared)
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/timeline",
            get(get_timeline),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/diff",
            get(get_diff),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/checkpoint",
            post(bind_checkpoint),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/successor",
            post(bind_successor),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/successor/prepare",
            post(prepare_successor),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/operations/preview",
            get(preview_operation),
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiffQuery {
    from_frame_id: Uuid,
    to_frame_id: Uuid,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum FrameOperationKind {
    Rewind,
    Fork,
    Replay,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewQuery {
    operation: FrameOperationKind,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BindCheckpointBody {
    #[serde(default)]
    rewind_point_id: Option<Uuid>,
    #[serde(default)]
    snapshot_artifact_id: Option<Uuid>,
    expected_definition_hash: String,
    #[serde(default)]
    expected_input_digest: Option<String>,
    #[serde(default)]
    expected_output_digest: Option<String>,
}

/// Exact source-checkpoint to successor-frame identity.  The successor run
/// and frame are admitted by the canonical runtime first; this endpoint only
/// records the append-only lineage edge after the database rechecks every
/// tenant, node, attempt, checkpoint, and replay-head invariant.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BindSuccessorBody {
    successor_frame_id: Uuid,
    source_checkpoint_id: Uuid,
    source_end_event_seq: i64,
    successor_start_event_seq: i64,
    /// Optional branch identity makes the admitted successor run explicit at
    /// the HTTP seam. When supplied, the handler also proves that the branch
    /// came from this frame's immutable successor-preparation receipt before
    /// invoking the authoritative database lineage function.
    #[serde(default)]
    branch_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrepareSuccessorBody {
    source_checkpoint_id: Uuid,
    branches: Vec<PrepareSuccessorBranch>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrepareSuccessorBranch {
    label: String,
    workspace_slug: String,
    budget_scope: String,
}

#[derive(Debug, sqlx::FromRow)]
struct PreviewRow {
    id: Uuid,
    workflow_run_id: Uuid,
    node_id: String,
    node_kind: String,
    node_order: i32,
    status: String,
    definition_hash: String,
    catalog_definition_hash: String,
    input_digest: Option<String>,
    output_digest: Option<String>,
    end_event_seq: Option<i64>,
    run_status: String,
    checkpoint_id: Option<Uuid>,
    checkpoint_definition_hash: Option<String>,
    checkpoint_input_digest: Option<String>,
    checkpoint_output_digest: Option<String>,
    rewind_point_id: Option<Uuid>,
    rewind_status: Option<String>,
    rewind_content_digest: Option<String>,
    rewind_workspace_generation: Option<i64>,
    current_workspace_generation: Option<i64>,
    snapshot_artifact_id: Option<Uuid>,
    snapshot_hash: Option<String>,
    active_lease_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct ReplayFrameSource {
    id: Uuid,
    node_id: String,
    node_kind: String,
    status: String,
    node_run_id: Option<Uuid>,
    workflow_run_id: Uuid,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ReplayClassification {
    Reusable,
    ReExecutable,
    ReconciliationRequired,
    HumanGated,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct ReplayAction {
    source_frame_id: Uuid,
    node_id: String,
    action_kind: &'static str,
    label: String,
    classification: ReplayClassification,
    effect: &'static str,
    reason: &'static str,
}

async fn get_timeline(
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
    let run_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2)")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !run_exists {
        return Err(not_found("run not found"));
    }
    let timeline: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_agg(jsonb_build_object(
               'frame_id',frame.id,'node_id',frame.node_id,'node_kind',frame.node_kind,
               'node_order',frame.node_order,'attempt',frame.attempt,
               'parent_frame_id',frame.parent_frame_id,
               'iteration_index',frame.iteration_index,
               'composition_child_index',frame.composition_child_index,
               'status',frame.status,'start_event_seq',frame.start_event_seq,
               'end_event_seq',frame.end_event_seq,'input_digest',frame.input_digest,
               'output_digest',frame.output_digest,'output_refs',frame.output_refs,
               'created_at',frame.created_at,'started_at',frame.started_at,
               'finished_at',frame.finished_at,
               'checkpoint',CASE WHEN binding.id IS NULL THEN NULL ELSE jsonb_build_object(
                   'id',binding.id,'rewind_point_id',binding.rewind_point_id,
                   'snapshot_artifact_id',binding.snapshot_artifact_id,
                   'definition_hash',binding.definition_hash,
                   'input_digest',binding.input_digest,'output_digest',binding.output_digest,
                   'created_by',binding.created_by,'created_at',binding.created_at,
                   'rewind_status',rewind.status,'rewind_content_digest',rewind.content_digest,
                   'rewind_workspace_generation',rewind.workspace_generation,
                   'snapshot_hash',snapshot.hash) END,
               'fork_lineage',COALESCE((SELECT jsonb_agg(jsonb_build_object(
                   'fork_id',fork.id,'fork_point_sequence',fork.fork_point_sequence,
                   'winner_branch_id',fork.winner_branch_id,
                   'selection_rationale',fork.selection_rationale,
                   'selected_at',fork.selected_at) ORDER BY fork.created_at)
                 FROM company_os_run_forks fork
                WHERE fork.company_id=frame.company_id
                  AND fork.parent_run_id=frame.workflow_run_id
                  AND fork.fork_point_sequence BETWEEN COALESCE(frame.start_event_seq,0)
                                                   AND COALESCE(frame.end_event_seq,frame.start_event_seq,0)),
                   '[]'::jsonb)
           ) ORDER BY frame.node_order,frame.iteration_index NULLS FIRST,
                      frame.composition_child_index NULLS FIRST,frame.attempt),'[]'::jsonb)
           FROM company_workflow_frames frame
           LEFT JOIN company_workflow_frame_checkpoints binding
             ON binding.company_id=frame.company_id AND binding.frame_id=frame.id
           LEFT JOIN company_vcs_rewind_points rewind
             ON rewind.snapshot_id=binding.rewind_point_id AND rewind.company_id=frame.company_id
           LEFT JOIN company_snapshots snapshot
             ON snapshot.id=binding.snapshot_artifact_id AND snapshot.company_id=frame.company_id
          WHERE frame.company_id=$1 AND frame.workflow_run_id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": TIMELINE_SCHEMA,
        "company_id": company_id,
        "run_id": run_id,
        "history_mutated": false,
        "frames": timeline.0,
    })))
}

async fn get_diff(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Query(query): Query<DiffQuery>,
) -> Result<Json<Value>, ApiError> {
    let pool = state
        .company_db_read_only
        .as_ref()
        .or(state.company_db.as_ref())
        .ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    let frames: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
               'id',frame.id,'node_id',frame.node_id,'node_kind',frame.node_kind,
               'node_order',frame.node_order,'attempt',frame.attempt,'status',frame.status,
               'input_digest',frame.input_digest,'output_digest',frame.output_digest,
               'output_refs',frame.output_refs,'start_event_seq',frame.start_event_seq,
               'end_event_seq',frame.end_event_seq,
               'definition_hash',frame.definition_hash,
               'checkpoint_id',binding.id,'rewind_point_id',binding.rewind_point_id,
               'rewind_content_digest',rewind.content_digest,
               'snapshot_artifact_id',binding.snapshot_artifact_id,
               'snapshot_hash',snapshot.hash)
          FROM company_workflow_frames frame
          LEFT JOIN company_workflow_frame_checkpoints binding
            ON binding.company_id=frame.company_id AND binding.frame_id=frame.id
          LEFT JOIN company_vcs_rewind_points rewind
            ON rewind.company_id=frame.company_id AND rewind.snapshot_id=binding.rewind_point_id
          LEFT JOIN company_snapshots snapshot
            ON snapshot.company_id=frame.company_id AND snapshot.id=binding.snapshot_artifact_id
         WHERE frame.company_id=$1 AND frame.workflow_run_id=$2
           AND frame.id = ANY($3::uuid[])
         ORDER BY array_position($3::uuid[],frame.id)"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(vec![query.from_frame_id, query.to_frame_id])
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if frames.len() != 2 || frames[0].0["id"] == frames[1].0["id"] {
        return Err(not_found("both distinct frames must belong to this run"));
    }
    Ok(Json(build_frame_diff(&frames[0].0, &frames[1].0)))
}

fn build_frame_diff(from: &Value, to: &Value) -> Value {
    const FIELDS: &[&str] = &[
        "node_id",
        "node_kind",
        "attempt",
        "status",
        "input_digest",
        "output_digest",
        "output_refs",
        "definition_hash",
    ];
    let changes = FIELDS
        .iter()
        .filter_map(|field| {
            let before = from.get(*field).cloned().unwrap_or(Value::Null);
            let after = to.get(*field).cloned().unwrap_or(Value::Null);
            (before != after).then(|| json!({"field":field,"before":before,"after":after}))
        })
        .collect::<Vec<_>>();
    let from_workspace = from.get("rewind_content_digest").and_then(Value::as_str);
    let to_workspace = to.get("rewind_content_digest").and_then(Value::as_str);
    // Only a resolved (both-sides-available) workspace comparison can assert a
    // known change; when one or both sides lack a digest the comparison is
    // unavailable, not "changed", matching the "available":false / "changed":
    // null the workspace sub-object reports for that same case below.
    let workspace_known_changed = matches!((from_workspace, to_workspace), (Some(left), Some(right)) if left != right);
    let workspace = match (from_workspace, to_workspace) {
        (Some(left), Some(right)) => json!({
            "available":true,
            "changed":left != right,
            "from_digest":left,
            "to_digest":right,
            "comparison":"broker_content_digest",
        }),
        _ => json!({
            "available":false,
            "changed":Value::Null,
            "reason":"both frames require exact governed rewind-point bindings",
        }),
    };
    json!({
        "schema": DIFF_SCHEMA,
        "from_frame_id": from["id"],
        "to_frame_id": to["id"],
        "changed": !changes.is_empty() || workspace_known_changed,
        "changes": changes,
        "workspace": workspace,
        "history_mutated": false,
    })
}

async fn bind_checkpoint(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, frame_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindCheckpointBody>,
) -> Result<Json<Value>, ApiError> {
    if body.rewind_point_id.is_none() && body.snapshot_artifact_id.is_none() {
        return Err(bad_request(
            "at least one governed checkpoint identity is required",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, MUTATION_SCOPE).await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        MUTATION_SCOPE,
    )
    .await?;
    let bound: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT company_workflow_frame_checkpoint_bind($1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(body.rewind_point_id)
    .bind(body.snapshot_artifact_id)
    .bind(&body.expected_definition_hash)
    .bind(body.expected_input_digest.as_deref())
    .bind(body.expected_output_digest.as_deref())
    .bind(actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(database_error)?;
    if bound.0["checkpoint"]["workflow_run_id"] != json!(run_id) {
        return Err(not_found("frame does not belong to this run"));
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema":"hsm.company_os.workflow_frame_checkpoint.v1",
        "binding":bound.0,
    })))
}

async fn bind_successor(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, frame_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindSuccessorBody>,
) -> Result<Json<Value>, ApiError> {
    if body.source_end_event_seq <= 0 || body.successor_start_event_seq <= 0 {
        return Err(bad_request(
            "successor lineage event sequences must be positive",
        ));
    }
    if body.successor_frame_id == frame_id {
        return Err(bad_request(
            "successor lineage requires a distinct successor frame",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, MUTATION_SCOPE).await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        MUTATION_SCOPE,
    )
    .await?;
    let branch_execution = if let Some(branch_id) = body.branch_id {
        let prepared = verify_successor_branch_preparation_tx(
            &mut tx,
            company_id,
            run_id,
            frame_id,
            body.source_checkpoint_id,
            body.source_end_event_seq,
            branch_id,
        )
        .await?;
        if !matches!(prepared.branch_state.as_str(), "executing" | "won")
            || prepared.branch_run_id.is_none()
        {
            return Err(conflict(json!({
                "error": "successor branch must be executing with an admitted run",
                "code": "successor_branch_not_bound",
            })));
        }
        let branch_run_id = prepared.branch_run_id.expect("checked above");
        let successor_run_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT workflow_run_id FROM company_workflow_frames WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(body.successor_frame_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if successor_run_id != Some(branch_run_id) {
            return Err(conflict(json!({
                "error": "successor frame is not bound to the requested branch run",
                "code": "successor_branch_run_mismatch",
            })));
        }
        Some(json!({
            "branch_id": branch_id,
            "fork_id": prepared.fork_id,
            "branch_run_id": branch_run_id,
            "state": prepared.branch_state,
            "source_frame_id": frame_id,
            "source_checkpoint_id": body.source_checkpoint_id,
            "source_preparation_verified": true,
        }))
    } else {
        None
    };
    let bound: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_workflow_frame_bind_successor($1,$2,$3,$4,$5,$6,$7)")
            .bind(company_id)
            .bind(frame_id)
            .bind(body.successor_frame_id)
            .bind(body.source_checkpoint_id)
            .bind(body.source_end_event_seq)
            .bind(body.successor_start_event_seq)
            .bind(actor)
            .fetch_one(&mut *tx)
            .await
            .map_err(database_error)?;
    let source_run = bound.0["lineage"]["source_workflow_run_id"].clone();
    if source_run != json!(run_id) {
        return Err(not_found("source frame does not belong to this run"));
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": "hsm.company_os.workflow_frame_successor_lineage.v1",
        "binding": bound.0,
        "branch_execution": branch_execution,
    })))
}

async fn prepare_successor(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, frame_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PrepareSuccessorBody>,
) -> Result<Json<Value>, ApiError> {
    if body.source_checkpoint_id.is_nil() {
        return Err(bad_request(
            "successor preparation requires a non-nil source checkpoint",
        ));
    }
    if body.branches.len() < 2 {
        return Err(bad_request(
            "successor preparation requires at least two branches",
        ));
    }
    let branches = body
        .branches
        .iter()
        .map(|branch| super::run_fork::ForkBranchSpec {
            label: branch.label.clone(),
            workspace_slug: branch.workspace_slug.clone(),
            budget_scope: branch.budget_scope.clone(),
        })
        .collect::<Vec<_>>();
    let preparation_key = super::run_fork_execution::successor_preparation_key(
        company_id,
        run_id,
        frame_id,
        body.source_checkpoint_id,
        &branches,
    );
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, MUTATION_SCOPE).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        MUTATION_SCOPE,
    )
    .await?;
    let preview_row = load_preview_row(&mut tx, company_id, run_id, frame_id).await?;
    validate_successor_preview(&preview_row, body.source_checkpoint_id)?;
    let request_receipt_id = record_successor_preparation_request_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
        run_id,
        frame_id,
        body.source_checkpoint_id,
        &preparation_key,
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let prepared = super::run_fork_execution::prepare_successor_fork(
        pool,
        company_id,
        run_id,
        frame_id,
        body.source_checkpoint_id,
        &actor,
        &branches,
    )
    .await
    .map_err(|error| {
        conflict(json!({
            "error": "successor_fork_preparation_refused",
            "message": error,
        }))
    })?;
    Ok(Json(json!({
        "schema": "hsm.company_os.workflow_frame_successor_preparation.v1",
        "source": {
            "frame_id": prepared.source_frame_id,
            "workflow_run_id": prepared.source_workflow_run_id,
            "checkpoint_id": prepared.source_checkpoint_id,
            "end_event_seq": prepared.source_end_event_seq,
            "preparation_key": prepared.preparation_key,
        },
        "fork": {
            "id": prepared.fork.fork_id,
            "branch_ids": prepared.fork.branch_ids,
            "execution_intents": prepared.execution.intents,
        },
        "next_actions": {
            "workspace": "provision_each_branch_workspace_through_the_governed_vcs_broker",
            "execute": "POST /api/company/companies/{company_id}/run-fork-branches/{branch_id}/execute",
            "bind_frame": "POST /api/company/companies/{company_id}/agent-runs/{run_id}/workflow-frames/{frame_id}/successor",
        },
        "governance": governance,
        "request_receipt_id": request_receipt_id,
    })))
}

async fn preview_operation(
    State(state): State<ConsoleState>,
    Path((company_id, run_id, frame_id)): Path<(Uuid, Uuid, Uuid)>,
    Query(query): Query<PreviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    let row = load_preview_row(&mut tx, company_id, run_id, frame_id).await?;
    let prefix: Vec<ReplayFrameSource> = sqlx::query_as(
        r#"SELECT id,node_id,node_kind,status,node_run_id,workflow_run_id
          FROM company_workflow_frames
         WHERE company_id=$1 AND workflow_run_id=$2
           AND (node_order < $3 OR (node_order=$3 AND id=$4))
         ORDER BY node_order,iteration_index NULLS FIRST,
                  composition_child_index NULLS FIRST,attempt"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(row.node_order)
    .bind(frame_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let subsequent: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_workflow_frames
            WHERE company_id=$1 AND workflow_run_id=$2
              AND (node_order>$3 OR (node_order=$3 AND id<>$4))
            ORDER BY node_order,attempt"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(row.node_order)
    .bind(frame_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    let actions = build_replay_actions(pool, company_id, &prefix).await;
    let mut refusals = preview_refusals(&row, query.operation);
    if actions.iter().any(|action| {
        matches!(
            action.classification,
            ReplayClassification::ReconciliationRequired
        )
    }) {
        refusals.push("replay_plan_requires_reconciliation".to_string());
    }
    if actions
        .iter()
        .any(|action| matches!(action.classification, ReplayClassification::HumanGated))
    {
        refusals.push("replay_plan_requires_human_gate".to_string());
    }
    refusals.sort();
    refusals.dedup();
    let counts = classification_counts(&actions);
    Ok(Json(json!({
        "schema": PREVIEW_SCHEMA,
        "operation": query.operation,
        "source": {
            "run_id":row.workflow_run_id,"frame_id":row.id,"node_id":row.node_id,
            "node_kind":row.node_kind,"frame_status":row.status,"run_status":row.run_status,
            "end_event_seq":row.end_event_seq,
        },
        "allowed": refusals.is_empty(),
        "refusals": refusals,
        "state_effects": {
            "restored": [{
                "kind":"broker_workspace","rewind_point_id":row.rewind_point_id,
                "content_digest":row.rewind_content_digest,
                "workspace_generation":row.rewind_workspace_generation,
            }],
            "retained": ["source run", "historical frames", "receipts", "completed reusable effects"],
            "invalidated_in_successor": subsequent,
            "history_mutated": false,
        },
        "checkpoint": {
            "id":row.checkpoint_id,"rewind_point_id":row.rewind_point_id,
            "snapshot_artifact_id":row.snapshot_artifact_id,"snapshot_hash":row.snapshot_hash,
        },
        "replay_plan": {"actions":actions,"counts":counts},
        "confirmation": {
            "supported":false,
            "reason":"preview-only until successor-run lineage and run-fork evidence integration are complete",
            "required_receipts":["authenticated governance receipt","VCS broker restore/fork receipt","successor run lineage receipt"],
        },
    })))
}

async fn load_preview_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    frame_id: Uuid,
) -> Result<PreviewRow, ApiError> {
    sqlx::query_as(
        r#"SELECT frame.id,frame.workflow_run_id,frame.node_id,frame.node_kind,
               frame.node_order,frame.status,frame.definition_hash,
               version.definition_hash AS catalog_definition_hash,
               frame.input_digest,frame.output_digest,frame.end_event_seq,
               run.status AS run_status,binding.id AS checkpoint_id,
               binding.definition_hash AS checkpoint_definition_hash,
               binding.input_digest AS checkpoint_input_digest,
               binding.output_digest AS checkpoint_output_digest,
               binding.rewind_point_id,rewind.status AS rewind_status,
               rewind.content_digest AS rewind_content_digest,
               rewind.workspace_generation AS rewind_workspace_generation,
               intent.generation AS current_workspace_generation,
               binding.snapshot_artifact_id,snapshot.hash AS snapshot_hash,
               COALESCE((SELECT count(*) FROM company_os_agent_file_leases lease
                 WHERE lease.company_id=frame.company_id AND lease.released_at IS NULL
                   AND lease.expires_at>now()
                   AND (lease.run_id=frame.workflow_run_id OR lease.task_id=frame.workflow_task_id)),0)
                   AS active_lease_count
          FROM company_workflow_frames frame
          JOIN agent_runs run ON run.company_id=frame.company_id AND run.id=frame.workflow_run_id
          JOIN company_workflow_definition_versions version
            ON version.company_id=frame.company_id AND version.id=frame.workflow_definition_version_id
          LEFT JOIN company_workflow_frame_checkpoints binding
            ON binding.company_id=frame.company_id AND binding.frame_id=frame.id
          LEFT JOIN company_vcs_rewind_points rewind
            ON rewind.company_id=frame.company_id AND rewind.snapshot_id=binding.rewind_point_id
          LEFT JOIN company_vcs_workspace_intents intent
            ON intent.company_id=rewind.company_id AND intent.workspace_slug=rewind.workspace_slug
          LEFT JOIN company_snapshots snapshot
            ON snapshot.company_id=frame.company_id AND snapshot.id=binding.snapshot_artifact_id
         WHERE frame.company_id=$1 AND frame.workflow_run_id=$2 AND frame.id=$3"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(frame_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| not_found("workflow frame not found"))
}

fn preview_refusals(row: &PreviewRow, operation: FrameOperationKind) -> Vec<String> {
    let mut reasons = Vec::new();
    if !matches!(
        row.status.as_str(),
        "succeeded" | "failed" | "cancelled" | "skipped" | "interrupted"
    ) || row.end_event_seq.is_none()
    {
        reasons.push("frame_not_terminal".to_string());
    }
    if row.run_status == "settlement_pending" {
        reasons.push("run_settlement_pending".to_string());
    }
    if row.definition_hash != row.catalog_definition_hash {
        reasons.push("definition_digest_mismatch".to_string());
    }
    if row.checkpoint_id.is_none() {
        reasons.push("frame_checkpoint_binding_missing".to_string());
    }
    if row.checkpoint_definition_hash.as_deref() != Some(row.definition_hash.as_str())
        || row.checkpoint_input_digest != row.input_digest
        || row.checkpoint_output_digest != row.output_digest
    {
        reasons.push("frame_checkpoint_digest_mismatch".to_string());
    }
    if matches!(
        operation,
        FrameOperationKind::Rewind | FrameOperationKind::Fork
    ) && row.rewind_point_id.is_none()
    {
        reasons.push("governed_rewind_point_missing".to_string());
    }
    if row.rewind_point_id.is_some() {
        if row.rewind_status.as_deref() != Some("active") {
            reasons.push("rewind_point_not_active".to_string());
        }
        if row.rewind_content_digest.as_deref().is_none() {
            reasons.push("rewind_content_digest_missing".to_string());
        }
        if row.rewind_workspace_generation != row.current_workspace_generation {
            reasons.push("workspace_generation_drift".to_string());
        }
    }
    if row.active_lease_count > 0 {
        reasons.push("active_workspace_leases".to_string());
    }
    reasons
}

/// Successor preparation is the first mutating step after a frame operation
/// preview. Re-read the exact frame/checkpoint under the authenticated
/// mutation transaction and refuse preparation unless the same fork preview
/// invariants are currently true. This prevents a caller from skipping the
/// read-first gate or racing a digest/generation/lease change between preview
/// and preparation; the fork/runtime services remain the mutation authority.
fn validate_successor_preview(
    row: &PreviewRow,
    source_checkpoint_id: Uuid,
) -> Result<(), ApiError> {
    let mut refusals = preview_refusals(row, FrameOperationKind::Fork);
    if row.checkpoint_id != Some(source_checkpoint_id) {
        refusals.push("source_checkpoint_mismatch".to_string());
    }
    refusals.sort();
    refusals.dedup();
    if refusals.is_empty() {
        return Ok(());
    }
    Err(conflict(json!({
        "error": "successor_fork_preview_refused",
        "code": "frame_operation_preview_refused",
        "message": "the exact frame fork preview is no longer admissible",
        "run_id": row.workflow_run_id,
        "frame_id": row.id,
        "source_checkpoint_id": source_checkpoint_id,
        "refusals": refusals,
    })))
}

async fn build_replay_actions(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    frames: &[ReplayFrameSource],
) -> Vec<ReplayAction> {
    let mut actions = Vec::new();
    for frame in frames {
        actions.push(classify_frame(frame));
        let effective_run = frame.node_run_id.unwrap_or(frame.workflow_run_id);
        let cycles: Result<Vec<(String, i64)>, sqlx::Error> = sqlx::query_as(
            r#"SELECT cycle_session_id,cycle_turn
                 FROM company_tool_cycle_journal_heads
                WHERE company_id=$1 AND run_id=$2
                ORDER BY cycle_session_id,cycle_turn LIMIT 500"#,
        )
        .bind(company_id)
        .bind(effective_run)
        .fetch_all(pool)
        .await;
        let Ok(cycles) = cycles else {
            actions.push(reconciliation_action(
                frame,
                "private journal lookup failed closed",
            ));
            continue;
        };
        for (session_id, turn) in cycles {
            let Ok(turn) = u64::try_from(turn) else {
                actions.push(reconciliation_action(
                    frame,
                    "private journal turn is invalid",
                ));
                continue;
            };
            let key = CycleKey { session_id, turn };
            match super::tool_cycle_journal::load(pool, company_id, effective_run, &key).await {
                Ok(records) => match classify_cycle(frame, &key, &records) {
                    Ok(mut classified) => actions.append(&mut classified),
                    Err(()) => actions.push(reconciliation_action(
                        frame,
                        "private journal is inconsistent or corrupt",
                    )),
                },
                Err(_) => actions.push(reconciliation_action(
                    frame,
                    "private journal could not be decrypted or verified",
                )),
            }
        }
    }
    actions
}

fn classify_frame(frame: &ReplayFrameSource) -> ReplayAction {
    let (classification, reason) = if frame.node_kind == "approval" {
        (
            ReplayClassification::HumanGated,
            "approval authority must decide transfer into a new lineage",
        )
    } else if matches!(frame.status.as_str(), "succeeded" | "skipped") {
        (
            ReplayClassification::Reusable,
            "terminal frame evidence can be retained without executing it again",
        )
    } else {
        (
            ReplayClassification::ReExecutable,
            "non-success frame work must execute in the successor lineage",
        )
    };
    ReplayAction {
        source_frame_id: frame.id,
        node_id: frame.node_id.clone(),
        action_kind: "frame_result",
        label: format!("{} frame", frame.node_id),
        classification,
        effect: "workflow_state",
        reason,
    }
}

fn classify_cycle(
    frame: &ReplayFrameSource,
    key: &CycleKey,
    stored: &[super::tool_cycle_journal::StoredCheckpoint],
) -> Result<Vec<ReplayAction>, ()> {
    let records = stored
        .iter()
        .map(|row| row.record.clone())
        .collect::<Vec<_>>();
    let plan = plan_resume(key, &records).map_err(|_| ())?;
    let mut tools = BTreeMap::new();
    let mut destructive = BTreeSet::new();
    for record in &records {
        match record {
            CheckpointRecord::AssistantToolCall {
                call_id, tool_name, ..
            }
            | CheckpointRecord::ToolResult {
                call_id, tool_name, ..
            } => {
                tools.insert(call_id.clone(), tool_name.clone());
            }
            CheckpointRecord::ToolClaim {
                call_id,
                destructive: true,
                ..
            } => {
                destructive.insert(call_id.clone());
            }
            _ => {}
        }
    }
    let mut actions = plan
        .calls
        .into_iter()
        .map(|decision| {
            let (call_id, classification, reason) = match decision {
                CallDecision::ReuseCompletedResult { call_id } => (
                    call_id,
                    ReplayClassification::Reusable,
                    "durable tool result must be reused and never re-executed",
                ),
                CallDecision::ReExecuteSafe { call_id } => (
                    call_id,
                    ReplayClassification::ReExecutable,
                    "unfinished non-destructive claim is safe to execute again",
                ),
                CallDecision::ExecuteFresh { call_id } => (
                    call_id,
                    ReplayClassification::ReExecutable,
                    "requested tool call never crossed the execution boundary",
                ),
                CallDecision::RequiresReconciliation { call_id } => (
                    call_id,
                    ReplayClassification::ReconciliationRequired,
                    "unfinished destructive claim has an ambiguous external effect",
                ),
            };
            let effect = if destructive.contains(&call_id) {
                "destructive"
            } else {
                "non_destructive"
            };
            ReplayAction {
                source_frame_id: frame.id,
                node_id: frame.node_id.clone(),
                action_kind: "tool_call",
                label: tools
                    .get(&call_id)
                    .cloned()
                    .unwrap_or_else(|| "governed tool call".to_string()),
                classification,
                effect,
                reason,
            }
        })
        .collect::<Vec<_>>();
    let provider = match plan.provider_decision {
        ProviderResumeDecision::NoOperation => None,
        ProviderResumeDecision::ReplayAcceptedResponse { .. } => Some((
            ReplayClassification::Reusable,
            "accepted encrypted provider response can be replayed without a second request",
        )),
        ProviderResumeDecision::RetrieveOrRetry { .. } => Some((
            ReplayClassification::ReExecutable,
            "trusted provider broker can retrieve or deduplicate the exact operation",
        )),
        ProviderResumeDecision::RequiresReconciliation => Some((
            ReplayClassification::ReconciliationRequired,
            "provider outcome is ambiguous and cannot be retried blindly",
        )),
    };
    if let Some((classification, reason)) = provider {
        actions.push(ReplayAction {
            source_frame_id: frame.id,
            node_id: frame.node_id.clone(),
            action_kind: "provider_operation",
            label: "private provider operation".to_string(),
            classification,
            effect: "external_provider",
            reason,
        });
    }
    Ok(actions)
}

fn reconciliation_action(frame: &ReplayFrameSource, reason: &'static str) -> ReplayAction {
    ReplayAction {
        source_frame_id: frame.id,
        node_id: frame.node_id.clone(),
        action_kind: "journal_integrity",
        label: "private replay journal".to_string(),
        classification: ReplayClassification::ReconciliationRequired,
        effect: "unknown",
        reason,
    }
}

fn classification_counts(actions: &[ReplayAction]) -> Value {
    let mut counts = BTreeMap::from([
        ("reusable", 0usize),
        ("re_executable", 0),
        ("reconciliation_required", 0),
        ("human_gated", 0),
    ]);
    for action in actions {
        let key = match action.classification {
            ReplayClassification::Reusable => "reusable",
            ReplayClassification::ReExecutable => "re_executable",
            ReplayClassification::ReconciliationRequired => "reconciliation_required",
            ReplayClassification::HumanGated => "human_gated",
        };
        *counts.entry(key).or_default() += 1;
    }
    json!(counts)
}

fn bad_request(message: &str) -> ApiError {
    (StatusCode::BAD_REQUEST, Json(json!({"error":message})))
}

fn conflict(value: Value) -> ApiError {
    (StatusCode::CONFLICT, Json(value))
}

fn not_found(message: &str) -> ApiError {
    (StatusCode::NOT_FOUND, Json(json!({"error":message})))
}

fn internal(error: sqlx::Error) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":error.to_string()})),
    )
}

fn database_error(error: sqlx::Error) -> ApiError {
    let code = error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned());
    match code.as_deref() {
        Some("42501") => (
            StatusCode::FORBIDDEN,
            Json(json!({"error":error.to_string()})),
        ),
        Some("P0002") => not_found("workflow frame not found"),
        Some("23503" | "23505" | "23514" | "40001") => (
            StatusCode::CONFLICT,
            Json(json!({"error":error.to_string()})),
        ),
        _ => internal(error),
    }
}

#[cfg(test)]
mod tests;
