//! Durable handoff between the run-fork ledger and the canonical task/runtime
//! path.
//!
//! This module deliberately does not schedule work.  It prepares ordinary
//! child tasks, records the immutable parent-prefix evidence that the branch
//! is allowed to replay, and exposes a small recovery state machine for the
//! existing worker admission path to claim and bind.  A caller that has not
//! got an exact child task/run/generation match is refused rather than being
//! allowed to infer identity from a branch label or workspace name.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db};

const PARENT_PREFIX_DOMAIN: &str = "company_os.run_fork.parent_event_prefix.v1";

type ApiError = (StatusCode, Json<Value>);

/// Authenticated Gate selection request for one prepared run fork.
///
/// The request is intentionally small: branch evidence, spend, terminal
/// settlement, and owner/admin authority are recomputed by PostgreSQL. A
/// client cannot submit a winner by copying a branch score or a provider
/// result into this body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectForkWinnerBody {
    winner_branch_id: Uuid,
    rationale: String,
}

/// The canonical run-fork API is an adapter over the existing Gate function;
/// it does not create a scheduler or a second branch execution path.
pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/run-forks/:fork_id/select",
            post(select_fork_winner),
        )
        .route("/api/company/operator-vocabulary", get(operator_vocabulary))
        .route("/api/company/operator-utilities", get(operator_utilities))
}

async fn operator_vocabulary() -> Json<Value> {
    Json(json!(company_os_api::operator::operator_vocabulary()))
}

async fn operator_utilities() -> Json<Value> {
    Json(json!(company_os_api::operator::operator_utilities()))
}

async fn select_fork_winner(
    State(state): State<ConsoleState>,
    Path((company_id, fork_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SelectForkWinnerBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let principal_token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error": "authenticated Gate selection requires the principal token header"
                })),
            )
        })?;
    let rationale = body.rationale.trim();
    if rationale.is_empty() || rationale.len() > 1000 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Gate selection rationale must contain 1..1000 characters"
            })),
        ));
    }
    if body.winner_branch_id.is_nil() || fork_id.is_nil() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "fork and winner branch ids must be non-nil" })),
        ));
    }

    // The central admission middleware releases its connection for this
    // handler-owned route. Re-take the canonical task authority lock and
    // revalidate the exact principal before invoking the database-owned Gate
    // transition. The Gate function then locks the fork and appends its own
    // authenticated receipt atomically with winner/loser state changes.
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("Gate selection tenant transaction", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let selected = super::run_fork::select_winner_authenticated_tx(
        &mut tx,
        company_id,
        principal_token,
        fork_id,
        body.winner_branch_id,
        rationale,
    )
    .await
    .map_err(gate_database_error)?;
    let spend_evidence: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_flywheel_choice_run_fork_spend_evidence($1,$2)")
            .bind(company_id)
            .bind(fork_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(gate_database_error)?;
    let spend_evidence_digest: Option<String> =
        sqlx::query_scalar("SELECT company_flywheel_choice_run_fork_spend_evidence_digest($1,$2)")
            .bind(company_id)
            .bind(fork_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(gate_database_error)?;
    tx.commit()
        .await
        .map_err(|error| db_err("Gate selection commit", error))?;

    Ok(Json(json!({
        "schema": "hsm.company_os.run_fork_gate_selection.v1",
        "fork_id": fork_id,
        "winner_branch_id": selected.winner_branch_id,
        "archived_branch_ids": selected.archived_branch_ids,
        "selected_by": admission.actor,
        "spend_evidence": spend_evidence.0,
        "spend_evidence_digest": spend_evidence_digest,
        "authority": "authenticated_gate_only",
        "settlement": "winner_and_losers_committed_by_company_os",
    })))
}

fn gate_database_error(error: sqlx::Error) -> ApiError {
    let code = error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned());
    match code.as_deref() {
        Some("42501") => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "authenticated owner or admin Gate selector required",
                "code": "gate_selector_authority_required"
            })),
        ),
        Some("23503" | "23505" | "23514" | "22023" | "40001") => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "Gate selection refused by settled branch evidence or fork state",
                "code": "gate_selection_refused"
            })),
        ),
        _ => db_err("Gate selection", error),
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BranchExecutionIntent {
    pub id: Uuid,
    pub fork_id: Uuid,
    pub branch_id: Uuid,
    pub parent_run_id: Uuid,
    pub parent_task_id: Uuid,
    pub branch_task_id: Uuid,
    pub fork_point_sequence: i64,
    pub parent_event_count: i64,
    pub parent_history_digest: String,
    pub state: String,
    pub branch_run_id: Option<Uuid>,
    pub dispatch_generation: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub struct BranchExecutionPreparation {
    pub fork_id: Uuid,
    pub parent_run_id: Uuid,
    pub parent_task_id: Uuid,
    pub fork_point_sequence: i64,
    pub parent_event_count: i64,
    pub parent_history_digest: String,
    pub intents: Vec<BranchExecutionIntent>,
}

/// A frame-targeted fork preparation.  This is deliberately a preparation
/// receipt, not an execution handle: the returned branch intents still have to
/// pass through the canonical branch workspace and worker admission paths.
#[derive(Clone, Debug)]
pub struct SuccessorForkPreparation {
    pub source_frame_id: Uuid,
    pub source_workflow_run_id: Uuid,
    pub source_checkpoint_id: Uuid,
    pub source_end_event_seq: i64,
    pub preparation_key: String,
    pub fork: super::run_fork::ForkOutcome,
    pub execution: BranchExecutionPreparation,
}

#[derive(sqlx::FromRow)]
struct SuccessorSourceFrame {
    workflow_run_id: Uuid,
    status: String,
    end_event_seq: Option<i64>,
    checkpoint_id: Option<Uuid>,
    run_status: String,
}

/// Prepare a recoverable successor fork from one exact terminal frame.
///
/// The source frame and checkpoint are read before creating the fork, then the
/// existing parent-prefix digest is rechecked by `prepare_branch_execution`.
/// Once the returned fork id is known, branch-intent retries use that existing
/// idempotent preparation path; this function itself is a single preparation
/// boundary and never invents a scheduler or infers lineage from a workspace
/// slug.
pub async fn prepare_successor_fork(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    source_frame_id: Uuid,
    source_checkpoint_id: Uuid,
    created_by: &str,
    branches: &[super::run_fork::ForkBranchSpec],
) -> Result<SuccessorForkPreparation, String> {
    let actor = require_actor(created_by)?;
    if source_checkpoint_id.is_nil() {
        return Err("successor fork requires a non-nil source checkpoint".to_owned());
    }
    if branches.len() < 2 {
        return Err("a successor fork requires at least two branches".to_owned());
    }

    let mut source_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("successor source tenant transaction failed: {error}"))?;
    let source = sqlx::query_as::<_, SuccessorSourceFrame>(
        r#"SELECT frame.workflow_run_id, frame.status, frame.end_event_seq,
                  checkpoint.id AS checkpoint_id, run.status AS run_status
             FROM company_workflow_frames frame
             JOIN agent_runs run
               ON run.company_id=frame.company_id AND run.id=frame.workflow_run_id
             LEFT JOIN company_workflow_frame_checkpoints checkpoint
               ON checkpoint.company_id=frame.company_id AND checkpoint.frame_id=frame.id
            WHERE frame.company_id=$1 AND frame.workflow_run_id=$2
              AND frame.id=$3"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(source_frame_id)
    .fetch_optional(&mut *source_tx)
    .await
    .map_err(|error| format!("successor source frame lookup failed: {error}"))?
    .ok_or("successor source frame was not found for this company/run")?;
    source_tx
        .commit()
        .await
        .map_err(|error| format!("successor source tenant transaction commit failed: {error}"))?;
    if !matches!(
        source.status.as_str(),
        "succeeded" | "failed" | "cancelled" | "skipped" | "interrupted"
    ) {
        return Err("successor fork requires a terminal source frame".to_owned());
    }
    let source_end_event_seq = source
        .end_event_seq
        .ok_or("successor source frame has no terminal event sequence")?;
    if source.run_status == "settlement_pending" {
        return Err(
            "successor fork is refused while the source run is settlement-pending".to_owned(),
        );
    }
    if source.checkpoint_id != Some(source_checkpoint_id) {
        return Err(
            "successor source checkpoint does not match the bound frame checkpoint".to_owned(),
        );
    }

    let preparation_key = successor_preparation_key(
        company_id,
        run_id,
        source_frame_id,
        source_checkpoint_id,
        branches,
    );
    let fork = super::run_fork::fork_run_with_successor_preparation_key(
        pool,
        company_id,
        run_id,
        source_end_event_seq,
        actor,
        branches,
        &preparation_key,
    )
    .await?;
    let execution = prepare_branch_execution(pool, company_id, fork.fork_id, actor).await?;
    if execution.parent_run_id != run_id || execution.fork_point_sequence != source_end_event_seq {
        return Err("successor fork preparation returned mismatched parent lineage".to_owned());
    }

    let mut receipt_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("successor fork receipt tenant transaction failed: {error}"))?;
    sqlx::query(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           )
           SELECT $1,$2,'workflow_frame_successor_fork_prepared','workflow_frame',$3,$4,'info','system'
            WHERE NOT EXISTS (
                SELECT 1 FROM governance_events
                 WHERE company_id=$1
                   AND action='workflow_frame_successor_fork_prepared'
                   AND subject_type='workflow_frame'
                   AND subject_id=$3
                   AND payload->>'preparation_key'=$5
            )"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(source_frame_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "hsm.company_os.workflow_frame_successor_preparation.v1",
        "source_frame_id": source_frame_id,
        "source_workflow_run_id": run_id,
        "source_checkpoint_id": source_checkpoint_id,
        "source_end_event_seq": source_end_event_seq,
        "preparation_key": preparation_key,
        "fork_id": fork.fork_id,
        "branch_ids": fork.branch_ids,
        "intent_ids": execution.intents.iter().map(|intent| intent.id).collect::<Vec<_>>(),
    })))
    .bind(&preparation_key)
    .execute(&mut *receipt_tx)
    .await
    .map_err(|error| format!("successor fork preparation receipt failed: {error}"))?;
    receipt_tx.commit().await.map_err(|error| {
        format!("successor fork receipt tenant transaction commit failed: {error}")
    })?;

    Ok(SuccessorForkPreparation {
        source_frame_id,
        source_workflow_run_id: source.workflow_run_id,
        source_checkpoint_id,
        source_end_event_seq,
        preparation_key,
        fork,
        execution,
    })
}

#[derive(Clone, Debug)]
pub struct BranchDispatchClaim {
    pub intent_id: Uuid,
    pub branch_id: Uuid,
    pub branch_task_id: Uuid,
    pub dispatch_generation: Uuid,
    /// False means this exact claim was already durable (including a replay
    /// after a crash); no second dispatch lease was minted.
    pub claimed: bool,
}

/// The exact identity handed from a prepared fork branch to the canonical
/// worker admission path. `run_id` is a candidate for a fresh admission; if a
/// crash left the same generation's run already live, admission reuses that
/// persisted run and the later bind still fences on the generation.
#[derive(Clone, Debug)]
pub(crate) struct BranchExecutionDispatch {
    pub(crate) company_id: Uuid,
    pub(crate) intent_id: Uuid,
    pub(crate) fork_id: Uuid,
    pub(crate) branch_id: Uuid,
    pub(crate) branch_task_id: Uuid,
    pub(crate) parent_run_id: Uuid,
    pub(crate) parent_task_id: Uuid,
    pub(crate) fork_point_sequence: i64,
    pub(crate) parent_event_count: i64,
    pub(crate) parent_history_digest: String,
    pub(crate) workspace_slug: String,
    pub(crate) budget_scope: String,
    pub(crate) run_id: Uuid,
    pub(crate) dispatch_generation: Uuid,
    pub(crate) actor: String,
    /// Exact package snapshot inherited from the parent run, when the fork
    /// was created from a package-backed execution. Branch workers stay on the
    /// same package even if the company rollout changes while the fork runs.
    pub(crate) shared_package: Option<super::shared_packages::ResolvedSharedPackage>,
}

/// The branch workspace handoff is intentionally a small composition result:
/// the canonical worker has already persisted the child run identity, and this
/// function makes the exact broker clone (or reuses its previously verified
/// evidence) before provider/tool execution starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BranchWorkspaceProvisioning {
    pub(crate) workspace_slug: String,
    pub(crate) reused: bool,
}

#[derive(sqlx::FromRow)]
struct BranchParentPublication {
    repository_id: Uuid,
    repository_generation: i64,
    workspace_generation: i64,
    workspace_slug: String,
    backend: String,
}

fn valid_governed_branch_workspace_slug(slug: &str) -> bool {
    slug.strip_prefix("workspace-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn branch_vault_from_environment() -> Result<super::vcs_broker::VcsBrokerVault, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let published_root = std::env::var("HSM_CODING_WORKER_PUBLICATION_ROOT")
            .map(std::path::PathBuf::from)
            .map_err(|_| {
                "HSM_CODING_WORKER_PUBLICATION_ROOT is required for branch workspace provisioning"
                    .to_owned()
            })?;
        if !published_root.is_absolute() {
            return Err("branch workspace publication root must be absolute".to_owned());
        }
        let published_root = published_root.canonicalize().map_err(|error| {
            format!("branch workspace publication root is unavailable: {error}")
        })?;
        let vault_root = published_root
            .parent()
            .ok_or("branch workspace publication root has no broker vault parent")?;
        let metadata = std::fs::metadata(vault_root)
            .map_err(|error| format!("branch workspace broker vault is unavailable: {error}"))?;
        super::vcs_broker::VcsBrokerVault::open(vault_root, metadata.uid(), metadata.gid())
    }
    #[cfg(not(unix))]
    {
        Err("branch workspace provisioning requires a Unix VCS broker vault".to_owned())
    }
}

async fn branch_clone_capability(
    pool: &PgPool,
    company_id: Uuid,
    branch_id: Uuid,
    dispatch_generation: Uuid,
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    actor: &str,
    generation: i64,
    backend: &str,
    workspace_slug: &str,
) -> Result<String, String> {
    if actor.is_empty()
        || actor.len() > 128
        || !actor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err("branch workspace actor is not a governed VCS agent id".to_owned());
    }
    if dispatch_generation.is_nil() || repository_generation <= 0 || generation < 0 {
        return Err("branch workspace VCS generations are invalid".to_owned());
    }

    // The bearer is returned only to this in-process broker request. The
    // database-owned bridge reuses an active exact-scope capability on retry
    // and refuses every identity that is not already a bound branch run.
    let capability_hash = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "company_os.run_fork.branch_workspace_capability.v1|{}|{}|{}|{}|{}|{}",
                company_id,
                repository_id,
                task_id,
                run_id,
                workspace_slug,
                Uuid::new_v4()
            )
            .as_bytes(),
        )
    );
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("branch workspace capability transaction failed: {error}"))?;
    let issued_capability: String = sqlx::query_scalar(
        r#"SELECT company_vcs_workspace_issue_bound_branch_capability(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,
               clock_timestamp() + interval '1 hour')"#,
    )
    .bind(&capability_hash)
    .bind(company_id)
    .bind(branch_id)
    .bind(run_id)
    .bind(dispatch_generation)
    .bind(actor)
    .bind(repository_id)
    .bind(repository_generation)
    .bind(task_id)
    .bind(generation)
    .bind(backend)
    .bind(workspace_slug)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("branch workspace capability issuance failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("branch workspace capability commit failed: {error}"))?;
    Ok(issued_capability)
}

/// Ensure one prepared branch has an exact broker clone before provider/tool
/// execution. The child run is deliberately an input: the canonical worker
/// admission transaction has already persisted it, which closes the old seam
/// where clone evidence needed an identity that existed only in memory.
pub(crate) async fn ensure_branch_workspace_for_worker(
    pool: &PgPool,
    dispatch: &BranchExecutionDispatch,
    admitted_run_id: Uuid,
    admitted_dispatch_generation: Uuid,
) -> Result<BranchWorkspaceProvisioning, String> {
    if admitted_run_id.is_nil() || admitted_dispatch_generation.is_nil() {
        return Err("branch workspace provisioning requires a persisted run identity".to_owned());
    }
    if dispatch.run_id != admitted_run_id
        || dispatch.dispatch_generation != admitted_dispatch_generation
    {
        return Err("branch workspace provisioning identity changed during admission".to_owned());
    }
    if !valid_governed_branch_workspace_slug(&dispatch.workspace_slug) {
        return Err("branch workspace slug is not a governed workspace slug".to_owned());
    }

    // The clone ledger plus filesystem proof is the idempotent replay boundary.
    // A retry never attempts to replace an existing published directory.
    if super::coding_worker_runtime::resolve_branch_workspace(
        pool,
        dispatch.company_id,
        dispatch.branch_task_id,
        admitted_run_id,
        &dispatch.actor,
        &dispatch.workspace_slug,
    )
    .await
    .is_ok()
    {
        return Ok(BranchWorkspaceProvisioning {
            workspace_slug: dispatch.workspace_slug.clone(),
            reused: true,
        });
    }

    let mut parent_tx =
        company_os_core::database::begin_tenant_transaction(pool, dispatch.company_id)
            .await
            .map_err(|error| {
                format!("branch parent workspace tenant transaction failed: {error}")
            })?;
    let parent = sqlx::query_as::<_, BranchParentPublication>(
        r#"SELECT repository_id, repository_generation, workspace_generation,
                  workspace_slug, backend
             FROM company_vcs_broker_publications
            WHERE company_id=$1 AND task_id=$2 AND run_id=$3
              AND state='completed'
            ORDER BY completed_at DESC, request_id DESC
            LIMIT 1"#,
    )
    .bind(dispatch.company_id)
    .bind(dispatch.parent_task_id)
    .bind(dispatch.parent_run_id)
    .fetch_optional(&mut *parent_tx)
    .await
    .map_err(|error| format!("branch parent workspace evidence lookup failed: {error}"))?;
    parent_tx.commit().await.map_err(|error| {
        format!("branch parent workspace tenant transaction commit failed: {error}")
    })?;
    let parent = parent.ok_or("branch execution requires a completed parent VCS publication")?;
    if !valid_governed_branch_workspace_slug(&parent.workspace_slug) {
        return Err("parent VCS publication is not a governed workspace slug".to_owned());
    }
    let backend = match parent.backend.as_str() {
        "git" => super::vcs_backend::VcsBackendKind::Git,
        "jujutsu" => super::vcs_backend::VcsBackendKind::Jujutsu,
        _ => return Err("parent VCS publication backend is unsupported".to_owned()),
    };
    let repository_generation = parent.repository_generation;
    let generation = parent.workspace_generation;
    let capability_hash = branch_clone_capability(
        pool,
        dispatch.company_id,
        dispatch.branch_id,
        admitted_dispatch_generation,
        parent.repository_id,
        repository_generation,
        dispatch.branch_task_id,
        admitted_run_id,
        &dispatch.actor,
        generation,
        &parent.backend,
        &dispatch.workspace_slug,
    )
    .await?;
    let request = super::vcs_broker::VcsBrokerCloneRequest {
        capability_hash,
        company_id: dispatch.company_id,
        repository_id: parent.repository_id,
        repository_generation: u64::try_from(repository_generation)
            .map_err(|_| "parent VCS repository generation is invalid".to_owned())?,
        task_id: dispatch.branch_task_id,
        run_id: admitted_run_id,
        agent_id: dispatch.actor.clone(),
        generation: u64::try_from(generation)
            .map_err(|_| "parent VCS workspace generation is invalid".to_owned())?,
        backend,
        parent_slug: parent.workspace_slug,
        clone_slug: dispatch.workspace_slug.clone(),
        force_fallback: false,
    };
    let vault = branch_vault_from_environment()?;
    super::run_fork::provision_branch_workspace(
        &vault,
        pool,
        dispatch.company_id,
        dispatch.branch_id,
        &request,
    )
    .await
    .map_err(|error| format!("branch workspace provisioning failed: {error}"))?;
    Ok(BranchWorkspaceProvisioning {
        workspace_slug: dispatch.workspace_slug.clone(),
        reused: false,
    })
}

#[derive(sqlx::FromRow)]
struct ParentTask {
    id: Uuid,
    primary_goal_id: Option<Uuid>,
    project_id: Option<Uuid>,
    goal_ancestry: SqlxJson<Value>,
    title: String,
    specification: Option<String>,
    workspace_attachment_paths: SqlxJson<Value>,
    capability_refs: SqlxJson<Value>,
    owner_persona: Option<String>,
    priority: i32,
    requires_human: bool,
}

#[derive(sqlx::FromRow)]
struct IntentRow {
    id: Uuid,
    fork_id: Uuid,
    branch_id: Uuid,
    parent_run_id: Uuid,
    parent_task_id: Uuid,
    branch_task_id: Uuid,
    fork_point_sequence: i64,
    parent_event_count: i64,
    parent_history_digest: String,
    state: String,
    branch_run_id: Option<Uuid>,
    dispatch_generation: Option<Uuid>,
}

impl IntentRow {
    fn into_public(self) -> BranchExecutionIntent {
        BranchExecutionIntent {
            id: self.id,
            fork_id: self.fork_id,
            branch_id: self.branch_id,
            parent_run_id: self.parent_run_id,
            parent_task_id: self.parent_task_id,
            branch_task_id: self.branch_task_id,
            fork_point_sequence: self.fork_point_sequence,
            parent_event_count: self.parent_event_count,
            parent_history_digest: self.parent_history_digest,
            state: self.state,
            branch_run_id: self.branch_run_id,
            dispatch_generation: self.dispatch_generation,
        }
    }
}

fn frame_bytes(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

pub(crate) fn successor_preparation_key(
    company_id: Uuid,
    run_id: Uuid,
    source_frame_id: Uuid,
    source_checkpoint_id: Uuid,
    branches: &[super::run_fork::ForkBranchSpec],
) -> String {
    let mut hasher = Sha256::new();
    frame_bytes(
        &mut hasher,
        b"company_os.workflow_frame.successor_preparation.v1",
    );
    for value in [
        company_id.to_string(),
        run_id.to_string(),
        source_frame_id.to_string(),
        source_checkpoint_id.to_string(),
    ] {
        frame_bytes(&mut hasher, value.as_bytes());
    }
    frame_bytes(&mut hasher, &(branches.len() as u64).to_be_bytes());
    for branch in branches {
        frame_bytes(&mut hasher, branch.label.as_bytes());
        frame_bytes(&mut hasher, branch.workspace_slug.as_bytes());
        frame_bytes(&mut hasher, branch.budget_scope.as_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn parent_prefix_digest(rows: &[(i64, Value)]) -> Result<String, String> {
    let mut hasher = Sha256::new();
    frame_bytes(&mut hasher, PARENT_PREFIX_DOMAIN.as_bytes());
    frame_bytes(&mut hasher, &(rows.len() as u64).to_be_bytes());
    for (event_seq, event) in rows {
        frame_bytes(&mut hasher, &event_seq.to_be_bytes());
        let bytes = serde_json::to_vec(event)
            .map_err(|error| format!("parent event prefix serialization failed: {error}"))?;
        frame_bytes(&mut hasher, &bytes);
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

async fn parent_prefix_digest_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_run_id: Uuid,
    fork_point_sequence: i64,
) -> Result<(i64, String), String> {
    let rows: Vec<(i64, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT event.event_seq, to_jsonb(event)
           FROM run_execution_events AS event
          WHERE event.company_id = $1
            AND event.run_id = $2
            AND event.event_seq <= $3
          ORDER BY event.event_seq ASC",
    )
    .bind(company_id)
    .bind(parent_run_id)
    .bind(fork_point_sequence)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| format!("parent event prefix lookup failed: {error}"))?;

    for (expected, (event_seq, _)) in rows.iter().enumerate() {
        let expected = (expected + 1) as i64;
        if *event_seq != expected {
            return Err(format!(
                "parent event prefix is not contiguous at sequence {expected} (found {event_seq})"
            ));
        }
    }
    if rows.len() as i64 != fork_point_sequence {
        return Err(format!(
            "parent event prefix ends before requested fork point sequence {fork_point_sequence}"
        ));
    }
    let digest_rows = rows
        .into_iter()
        .map(|(seq, event)| (seq, event.0))
        .collect::<Vec<_>>();
    let count = digest_rows.len() as i64;
    Ok((count, parent_prefix_digest(&digest_rows)?))
}

fn require_actor(actor: &str) -> Result<&str, String> {
    let actor = actor.trim();
    if actor.is_empty() {
        Err("run-fork branch execution requires a non-empty actor".to_owned())
    } else {
        Ok(actor)
    }
}

// `branch_task_id` is deliberately not a parameter here: on the retry path
// (the only caller, below) it is read from `intent` itself, since the task is
// created once and then only ever loaded back from this same row. There is no
// independently computed value to check it against, unlike every other field
// here, which the caller recomputes fresh from the current fork/branch
// context before comparing it to what was persisted.
fn validate_intent(
    intent: &IntentRow,
    fork_id: Uuid,
    branch_id: Uuid,
    parent_run_id: Uuid,
    parent_task_id: Uuid,
    fork_point_sequence: i64,
    parent_event_count: i64,
    parent_history_digest: &str,
) -> Result<(), String> {
    if intent.fork_id != fork_id
        || intent.branch_id != branch_id
        || intent.parent_run_id != parent_run_id
        || intent.parent_task_id != parent_task_id
        || intent.fork_point_sequence != fork_point_sequence
        || intent.parent_event_count != parent_event_count
        || intent.parent_history_digest != parent_history_digest
    {
        return Err(
            "run-fork branch execution retry does not match the immutable prepared intent"
                .to_owned(),
        );
    }
    Ok(())
}

async fn load_intent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    branch_id: Uuid,
) -> Result<Option<IntentRow>, String> {
    sqlx::query_as(
        "SELECT id, fork_id, branch_id, parent_run_id, parent_task_id,
                branch_task_id, fork_point_sequence, parent_event_count,
                parent_history_digest, state, branch_run_id, dispatch_generation
           FROM company_os_run_fork_branch_execution_intents
          WHERE company_id = $1 AND branch_id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("branch execution intent lookup failed: {error}"))
}

/// Prepare one ordinary child task and one durable execution intent per fork
/// branch.  A retry returns the exact existing rows after rechecking every
/// immutable identity; it never creates a second task for a branch.
pub async fn prepare_branch_execution(
    pool: &PgPool,
    company_id: Uuid,
    fork_id: Uuid,
    actor: &str,
) -> Result<BranchExecutionPreparation, String> {
    let actor = require_actor(actor)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("branch execution preparation transaction failed: {error}"))?;

    let fork: Option<(Uuid, i64, Option<Uuid>)> = sqlx::query_as(
        "SELECT parent_run_id, fork_point_sequence, winner_branch_id
           FROM company_os_run_forks
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("branch execution fork lock failed: {error}"))?;
    let Some((parent_run_id, fork_point_sequence, winner_branch_id)) = fork else {
        return Err("unknown fork for this company".to_owned());
    };
    if winner_branch_id.is_some() {
        return Err("branch execution preparation is refused after Gate settlement".to_owned());
    }

    let parent: Option<(Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT company_id, task_id, status
           FROM agent_runs_stored
          WHERE id = $1
          FOR UPDATE",
    )
    .bind(parent_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("parent run lookup failed: {error}"))?;
    let Some((parent_company_id, parent_task_id, _parent_status)) = parent else {
        return Err("parent run does not exist".to_owned());
    };
    if parent_company_id != company_id {
        return Err("parent run belongs to a different company".to_owned());
    }
    let parent_task_id =
        parent_task_id.ok_or("branch execution preparation requires a task-bound parent run")?;
    let parent_task: Option<ParentTask> = sqlx::query_as(
        "SELECT id, primary_goal_id, project_id, goal_ancestry, title,
                specification, workspace_attachment_paths, capability_refs,
                owner_persona, priority, requires_human
           FROM tasks
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(parent_task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("parent task lookup failed: {error}"))?;
    let Some(parent_task) = parent_task else {
        return Err("parent run task is missing for this company".to_owned());
    };

    let (parent_event_count, parent_history_digest) =
        parent_prefix_digest_tx(&mut tx, company_id, parent_run_id, fork_point_sequence).await?;

    let branches: Vec<(Uuid, String, String, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, label, workspace_slug, budget_scope, state, branch_run_id
          FROM company_os_run_fork_branches
          WHERE company_id = $1 AND fork_id = $2
          -- created_at is only a coarse insertion hint and concurrent inserts
          -- can share it; label gives callers a stable, replayable intent
          -- order instead of making intents[1] depend on UUID allocation.
          ORDER BY label ASC, id ASC
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| format!("fork branch lock failed: {error}"))?;
    if branches.len() < 2 {
        return Err("branch execution preparation requires at least two branches".to_owned());
    }
    if branches
        .iter()
        .any(|(_, _, _, _, state, branch_run_id)| state != "executing" || branch_run_id.is_some())
    {
        return Err(
            "branch execution preparation requires all branches to be unbound and executing"
                .to_owned(),
        );
    }

    // The task baseline triggers read this transaction-local actor, so the
    // ordinary task insert participates in the existing immutable ledgers.
    sqlx::query("SELECT set_config('hsm.task_event_actor', $1, true)")
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("branch task actor binding failed: {error}"))?;

    let mut intents = Vec::with_capacity(branches.len());
    for (branch_id, label, workspace_slug, budget_scope, _state, _branch_run_id) in branches {
        let existing = load_intent_tx(&mut tx, company_id, branch_id).await?;
        let branch_task_id = if let Some(existing) = existing.as_ref() {
            validate_intent(
                existing,
                fork_id,
                branch_id,
                parent_run_id,
                parent_task_id,
                fork_point_sequence,
                parent_event_count,
                &parent_history_digest,
            )?;
            existing.branch_task_id
        } else {
            let display_number =
                super::http_tasks::next_task_display_number_tx(&mut tx, company_id)
                    .await
                    .map_err(|error| {
                        format!("branch task display number allocation failed: {error}")
                    })?;
            let branch_task_id: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks (
                     company_id, primary_goal_id, project_id, goal_ancestry,
                     title, specification, workspace_attachment_paths,
                     capability_refs, owner_persona, parent_task_id, priority,
                     requires_human, display_number, forked_from_task_id,
                     forked_from_seq
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                           $12, $13, $14, $15)
                 RETURNING id",
            )
            .bind(company_id)
            .bind(parent_task.primary_goal_id)
            .bind(parent_task.project_id)
            .bind(&parent_task.goal_ancestry)
            .bind(&parent_task.title)
            .bind(&parent_task.specification)
            .bind(&parent_task.workspace_attachment_paths)
            .bind(&parent_task.capability_refs)
            .bind(&parent_task.owner_persona)
            .bind(Some(parent_task.id))
            .bind(parent_task.priority)
            .bind(parent_task.requires_human)
            .bind(display_number)
            .bind(Some(parent_task.id))
            .bind(fork_point_sequence)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("branch task creation failed for `{label}`: {error}"))?;
            super::human_preferences::inherit_task_subject_tx(
                &mut tx,
                company_id,
                branch_task_id,
                parent_task_id,
            )
            .await
            .map_err(|error| {
                format!("branch human subject inheritance failed for `{label}`: {error}")
            })?;

            let intent_id: Uuid = sqlx::query_scalar(
                "INSERT INTO company_os_run_fork_branch_execution_intents (
                     company_id, fork_id, branch_id, parent_run_id,
                     parent_task_id, branch_task_id, fork_point_sequence,
                     parent_event_count, parent_history_digest, actor
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 RETURNING id",
            )
            .bind(company_id)
            .bind(fork_id)
            .bind(branch_id)
            .bind(parent_run_id)
            .bind(parent_task_id)
            .bind(branch_task_id)
            .bind(fork_point_sequence)
            .bind(parent_event_count)
            .bind(&parent_history_digest)
            .bind(actor)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("branch execution intent creation failed: {error}"))?;

            sqlx::query(
                "INSERT INTO governance_events
                     (company_id, actor, action, subject_type, subject_id,
                      payload, severity, origin)
                 VALUES ($1, $2, 'run_fork_branch_execution_prepared',
                         'run_fork_branch', $3, $4, 'info', 'system')",
            )
            .bind(company_id)
            .bind(actor)
            .bind(branch_id.to_string())
            .bind(sqlx::types::Json(json!({
                "schema": "company_os.run_fork_branch_execution.v1",
                "intent_id": intent_id,
                "fork_id": fork_id,
                "branch_id": branch_id,
                "parent_run_id": parent_run_id,
                "parent_task_id": parent_task_id,
                "branch_task_id": branch_task_id,
                "fork_point_sequence": fork_point_sequence,
                "parent_event_count": parent_event_count,
                "parent_history_digest": parent_history_digest,
                "workspace_slug": workspace_slug,
                "budget_scope": budget_scope,
                "capability_refs_copied": true,
                "task_lineage": {
                    "parent_task_id": parent_task_id,
                    "forked_from_seq": fork_point_sequence,
                },
            })))
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch execution preparation receipt failed: {error}"))?;

            branch_task_id
        };

        let intent = load_intent_tx(&mut tx, company_id, branch_id)
            .await?
            .ok_or("branch execution intent disappeared before commit")?;
        if intent.branch_task_id != branch_task_id {
            return Err(
                "branch execution intent task identity changed during preparation".to_owned(),
            );
        }
        intents.push(intent.into_public());
    }

    tx.commit()
        .await
        .map_err(|error| format!("branch execution preparation commit failed: {error}"))?;
    Ok(BranchExecutionPreparation {
        fork_id,
        parent_run_id,
        parent_task_id,
        fork_point_sequence,
        parent_event_count,
        parent_history_digest,
        intents,
    })
}

/// Claim one prepared branch for dispatch by the existing worker runtime.
/// Supplying the generation here gives the later bind step an exact value to
/// compare against the canonical run's persisted metadata.
pub async fn claim_branch_execution_dispatch(
    pool: &PgPool,
    company_id: Uuid,
    branch_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
) -> Result<BranchDispatchClaim, String> {
    let actor = require_actor(actor)?;
    if dispatch_generation.is_nil() {
        return Err("branch execution dispatch generation must be non-nil".to_owned());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("branch dispatch claim transaction failed: {error}"))?;
    let intent = load_intent_tx(&mut tx, company_id, branch_id)
        .await?
        .ok_or("branch execution intent is not prepared")?;
    let branch_task_id = intent.branch_task_id;
    match intent.state.as_str() {
        "prepared" => {
            let branch_state: Option<String> = sqlx::query_scalar(
                "SELECT state FROM company_os_run_fork_branches
                  WHERE company_id = $1 AND id = $2",
            )
            .bind(company_id)
            .bind(branch_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| format!("branch dispatch state lookup failed: {error}"))?;
            if branch_state.as_deref() != Some("executing") {
                return Err("only an executing branch can be dispatched".to_owned());
            }
            let winner: Option<Uuid> = sqlx::query_scalar(
                "SELECT winner_branch_id FROM company_os_run_forks
                  WHERE company_id = $1 AND id = $2",
            )
            .bind(company_id)
            .bind(intent.fork_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("branch dispatch fork lookup failed: {error}"))?;
            if winner.is_some() {
                return Err("branch dispatch is refused after Gate settlement".to_owned());
            }
            sqlx::query(
                "UPDATE company_os_run_fork_branch_execution_intents
                    SET state = 'dispatching', dispatch_generation = $3,
                        dispatch_started_at = clock_timestamp()
                  WHERE company_id = $1 AND branch_id = $2 AND state = 'prepared'",
            )
            .bind(company_id)
            .bind(branch_id)
            .bind(dispatch_generation)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch dispatch claim failed: {error}"))?;
            sqlx::query(
                "INSERT INTO governance_events
                     (company_id, actor, action, subject_type, subject_id,
                      payload, severity, origin)
                 VALUES ($1, $2, 'run_fork_branch_execution_dispatching',
                         'run_fork_branch', $3, $4, 'info', 'system')",
            )
            .bind(company_id)
            .bind(actor)
            .bind(branch_id.to_string())
            .bind(sqlx::types::Json(json!({
                "schema": "company_os.run_fork_branch_dispatch.v1",
                "intent_id": intent.id,
                "branch_id": branch_id,
                "branch_task_id": branch_task_id,
                "dispatch_generation": dispatch_generation,
            })))
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch dispatch claim receipt failed: {error}"))?;
            tx.commit()
                .await
                .map_err(|error| format!("branch dispatch claim commit failed: {error}"))?;
            Ok(BranchDispatchClaim {
                intent_id: intent.id,
                branch_id,
                branch_task_id,
                dispatch_generation,
                claimed: true,
            })
        }
        "dispatching" => {
            if intent.dispatch_generation != Some(dispatch_generation) {
                return Err(
                    "branch execution intent is already claimed by another generation".to_owned(),
                );
            }
            tx.commit()
                .await
                .map_err(|error| format!("branch dispatch replay commit failed: {error}"))?;
            Ok(BranchDispatchClaim {
                intent_id: intent.id,
                branch_id,
                branch_task_id,
                dispatch_generation,
                claimed: false,
            })
        }
        "bound" => {
            if intent.dispatch_generation != Some(dispatch_generation) {
                return Err("bound branch execution generation does not match".to_owned());
            }
            tx.commit()
                .await
                .map_err(|error| format!("bound branch dispatch replay commit failed: {error}"))?;
            Ok(BranchDispatchClaim {
                intent_id: intent.id,
                branch_id,
                branch_task_id,
                dispatch_generation,
                claimed: false,
            })
        }
        "failed" => Err("failed branch execution intent cannot be dispatched again".to_owned()),
        other => Err(format!(
            "unsupported branch execution intent state: {other}"
        )),
    }
}

/// Claim or recover one branch for the canonical worker entry point. This is
/// intentionally the only helper that mints a fresh worker identity for a
/// prepared branch; it does not run work or create a scheduler. A retry of an
/// already-dispatching intent reuses its persisted generation, while a bound
/// intent reuses the exact bound run.
pub(crate) async fn claim_branch_execution_for_worker(
    pool: &PgPool,
    company_id: Uuid,
    branch_id: Uuid,
    actor: &str,
) -> Result<BranchExecutionDispatch, String> {
    let actor = require_actor(actor)?.to_owned();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("branch worker claim transaction failed: {error}"))?;
    let intent = load_intent_tx(&mut tx, company_id, branch_id)
        .await?
        .ok_or("branch execution intent is not prepared")?;
    // The scalar itself is nullable: a parent run that predates shared packages
    // (or simply ran without one) keeps a row here whose CASE evaluates to SQL
    // NULL. Decoding that into a non-optional `Json` is an `UnexpectedNull`
    // decode error, so the column type must be `Option` and the missing-row
    // `Option` from `fetch_optional` is flattened into it.
    let parent_package_value: Option<SqlxJson<Value>> =
        sqlx::query_scalar::<_, Option<SqlxJson<Value>>>(
            r#"SELECT CASE
                    WHEN jsonb_typeof(meta->'execution_envelope'->'shared_package') = 'object'
                    THEN meta->'execution_envelope'->'shared_package'
                    ELSE NULL
                END
             FROM agent_runs_stored
            WHERE company_id=$1 AND id=$2"#,
        )
        .bind(company_id)
        .bind(intent.parent_run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("branch parent package lookup failed: {error}"))?
        .flatten();
    let shared_package: Option<super::shared_packages::ResolvedSharedPackage> =
        parent_package_value
            .map(|SqlxJson(value)| {
                serde_json::from_value(value).map_err(|error| {
                    format!("branch parent package snapshot is malformed: {error}")
                })
            })
            .transpose()?;
    let (workspace_slug, budget_scope, branch_state, winner_branch_id): (
        String,
        String,
        String,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT branch.workspace_slug, branch.budget_scope, branch.state, fork.winner_branch_id
               FROM company_os_run_fork_branches branch
               JOIN company_os_run_forks fork
                 ON fork.company_id=branch.company_id AND fork.id=branch.fork_id
              WHERE branch.company_id=$1 AND branch.id=$2",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("branch worker workspace lookup failed: {error}"))?
    .ok_or("fork branch is missing for this company")?;

    let (dispatch_generation, run_id) = match intent.state.as_str() {
        "prepared" => {
            if branch_state != "executing" {
                return Err("only an executing branch can be dispatched".to_owned());
            }
            if winner_branch_id.is_some() {
                return Err("branch dispatch is refused after Gate settlement".to_owned());
            }
            let generation = Uuid::new_v4();
            sqlx::query(
                "UPDATE company_os_run_fork_branch_execution_intents
                    SET state='dispatching', dispatch_generation=$3,
                        dispatch_started_at=clock_timestamp()
                  WHERE company_id=$1 AND branch_id=$2 AND state='prepared'",
            )
            .bind(company_id)
            .bind(branch_id)
            .bind(generation)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch worker dispatch claim failed: {error}"))?;
            sqlx::query(
                "INSERT INTO governance_events
                     (company_id, actor, action, subject_type, subject_id,
                      payload, severity, origin)
                 VALUES ($1,$2,'run_fork_branch_execution_dispatching',
                         'run_fork_branch',$3,$4,'info','system')",
            )
            .bind(company_id)
            .bind(&actor)
            .bind(branch_id.to_string())
            .bind(sqlx::types::Json(json!({
                "schema": "company_os.run_fork_branch_dispatch.v1",
                "intent_id": intent.id,
                "branch_id": branch_id,
                "branch_task_id": intent.branch_task_id,
                "dispatch_generation": generation,
                "worker_entrypoint": "canonical_execute_worker",
            })))
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch worker dispatch receipt failed: {error}"))?;
            (generation, Uuid::new_v4())
        }
        "dispatching" => {
            if branch_state != "executing" || winner_branch_id.is_some() {
                return Err(
                    "dispatching branch execution cannot be retried after Gate settlement"
                        .to_owned(),
                );
            }
            let generation = intent
                .dispatch_generation
                .ok_or("dispatching branch intent has no persisted generation")?;
            (
                generation,
                intent.branch_run_id.unwrap_or_else(Uuid::new_v4),
            )
        }
        "bound" => {
            if branch_state == "archived"
                || winner_branch_id.is_some_and(|winner_branch_id| winner_branch_id != branch_id)
            {
                return Err("archived losing branch execution cannot be resumed".to_owned());
            }
            (
                intent
                    .dispatch_generation
                    .ok_or("bound branch intent has no persisted generation")?,
                intent
                    .branch_run_id
                    .ok_or("bound branch intent has no persisted run")?,
            )
        }
        "failed" => return Err("failed branch execution intent cannot be dispatched again".into()),
        other => {
            return Err(format!(
                "unsupported branch execution intent state: {other}"
            ));
        }
    };
    tx.commit()
        .await
        .map_err(|error| format!("branch worker claim commit failed: {error}"))?;
    Ok(BranchExecutionDispatch {
        company_id,
        intent_id: intent.id,
        fork_id: intent.fork_id,
        branch_id,
        branch_task_id: intent.branch_task_id,
        parent_run_id: intent.parent_run_id,
        parent_task_id: intent.parent_task_id,
        fork_point_sequence: intent.fork_point_sequence,
        parent_event_count: intent.parent_event_count,
        parent_history_digest: intent.parent_history_digest,
        workspace_slug,
        budget_scope,
        run_id,
        dispatch_generation,
        actor,
        shared_package,
    })
}

/// Record a bounded dispatch failure.  This is terminal by design: recovery
/// must create a new governed fork rather than silently rebinding a failed
/// branch to an unrelated run.
pub async fn fail_branch_execution_dispatch(
    pool: &PgPool,
    company_id: Uuid,
    branch_id: Uuid,
    dispatch_generation: Uuid,
    failure_code: &str,
    actor: &str,
) -> Result<bool, String> {
    let actor = require_actor(actor)?;
    let failure_code = failure_code.trim();
    if failure_code.is_empty() || failure_code.len() > 256 {
        return Err("branch dispatch failure code must be 1..256 characters".to_owned());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("branch dispatch failure transaction failed: {error}"))?;
    let intent = load_intent_tx(&mut tx, company_id, branch_id)
        .await?
        .ok_or("branch execution intent is not prepared")?;
    match intent.state.as_str() {
        "dispatching" => {
            if intent.dispatch_generation != Some(dispatch_generation) {
                return Err("branch dispatch failure generation does not match".to_owned());
            }
            sqlx::query(
                "UPDATE company_os_run_fork_branch_execution_intents
                    SET state = 'failed', failure_code = $4,
                        failed_at = clock_timestamp()
                  WHERE company_id = $1 AND branch_id = $2
                    AND state = 'dispatching'
                    AND dispatch_generation = $3",
            )
            .bind(company_id)
            .bind(branch_id)
            .bind(dispatch_generation)
            .bind(failure_code)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch dispatch failure update failed: {error}"))?;
            sqlx::query(
                "INSERT INTO governance_events
                     (company_id, actor, action, subject_type, subject_id,
                      payload, severity, origin)
                 VALUES ($1, $2, 'run_fork_branch_execution_failed',
                         'run_fork_branch', $3, $4, 'warning', 'system')",
            )
            .bind(company_id)
            .bind(actor)
            .bind(branch_id.to_string())
            .bind(sqlx::types::Json(json!({
                "schema": "company_os.run_fork_branch_dispatch_failure.v1",
                "intent_id": intent.id,
                "branch_id": branch_id,
                "branch_task_id": intent.branch_task_id,
                "dispatch_generation": dispatch_generation,
                "failure_code": failure_code,
            })))
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("branch dispatch failure receipt failed: {error}"))?;
            tx.commit()
                .await
                .map_err(|error| format!("branch dispatch failure commit failed: {error}"))?;
            Ok(true)
        }
        "failed" => {
            if intent.dispatch_generation != Some(dispatch_generation)
                || intent.branch_run_id.is_some()
            {
                return Err(
                    "failed branch execution intent does not match the requested generation"
                        .to_owned(),
                );
            }
            tx.commit().await.map_err(|error| {
                format!("branch dispatch failure replay commit failed: {error}")
            })?;
            Ok(false)
        }
        "bound" => Err("a bound branch cannot be marked failed".to_owned()),
        "prepared" => Err("a branch must be dispatching before it can fail".to_owned()),
        other => Err(format!(
            "unsupported branch execution intent state: {other}"
        )),
    }
}

/// Append one redacted terminal receipt for a canonical branch run.
///
/// The worker's normal terminal settlement remains the authority for task/run
/// state and for `company_terminal_receipts`; this event is only the
/// run-fork-specific projection edge that lets operators tell whether a
/// prepared branch crossed the same settlement boundary.  It is deliberately
/// a no-op for historical branch rows without an execution intent, and is
/// idempotent for a replay of the exact run/generation.
pub(crate) async fn record_branch_terminal_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    branch_run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    run_status: &str,
    task_state: &str,
    terminal_fingerprint: &str,
    external_close_required: bool,
) -> Result<(), sqlx::Error> {
    let branch: Option<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT intent.id, intent.fork_id, intent.branch_id
           FROM company_os_run_fork_branch_execution_intents intent
          WHERE intent.company_id = $1
            AND intent.branch_run_id = $2
            AND intent.dispatch_generation = $3
            AND intent.state = 'bound'",
    )
    .bind(company_id)
    .bind(branch_run_id)
    .bind(dispatch_generation)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((intent_id, fork_id, branch_id)) = branch else {
        return Ok(());
    };

    // Serialize the semantic replay key before checking it. The old
    // INSERT ... WHERE NOT EXISTS admitted two rows when two settlement
    // transactions observed the empty set concurrently.
    let replay_key = format!("{company_id}:{branch_id}:{branch_run_id}:{dispatch_generation}");
    sqlx::query(
        "SELECT pg_advisory_xact_lock(
             hashtext('hsm.run-fork-terminal.v1'), hashtext($1)
         )",
    )
    .bind(&replay_key)
    .execute(&mut **tx)
    .await?;

    let payload = json!({
        "schema": "company_os.run_fork_branch_execution_terminal.v1",
        "intent_id": intent_id,
        "fork_id": fork_id,
        "branch_id": branch_id,
        "run_id": branch_run_id,
        "dispatch_generation": dispatch_generation,
        "run_status": run_status,
        "task_state": task_state,
        "terminal_fingerprint": terminal_fingerprint,
        "external_close_required": external_close_required,
    });
    let existing: Option<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT event.payload
           FROM governance_events_stored event
          WHERE event.company_id = $1
            AND event.action = 'run_fork_branch_execution_terminal'
            AND event.subject_type = 'run_fork_branch'
            AND event.subject_id = $2
            AND event.payload->>'run_id' = $3
            AND event.payload->>'dispatch_generation' = $4
          LIMIT 1",
    )
    .bind(company_id)
    .bind(branch_id.to_string())
    .bind(branch_run_id.to_string())
    .bind(dispatch_generation.to_string())
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(existing) = existing {
        if existing.0 == payload {
            return Ok(());
        }
        return Err(sqlx::Error::Protocol(
            "conflicting run-fork terminal receipt replay".to_owned(),
        ));
    }

    sqlx::query(
        r#"INSERT INTO governance_events(
               company_id, actor, action, subject_type, subject_id,
               payload, severity, origin
           ) VALUES ($1, $2, 'run_fork_branch_execution_terminal',
                    'run_fork_branch', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(branch_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Validate and advance an intent while `run_fork::bind_branch_run` owns the
/// surrounding transaction.  `None` means this branch predates the durable
/// intent migration and retains the legacy binding behavior.
pub(crate) async fn bind_branch_execution_intent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    branch_id: Uuid,
    branch_run_id: Uuid,
    actor: &str,
) -> Result<Option<Uuid>, String> {
    let intent = load_intent_tx(tx, company_id, branch_id).await?;
    let Some(intent) = intent else {
        return Ok(None);
    };
    let run: Option<(Uuid, Option<Uuid>, String, Option<String>)> = sqlx::query_as(
        "SELECT company_id, task_id, external_system,
                meta->>'dispatch_generation'
           FROM agent_runs_stored
          WHERE id = $1",
    )
    .bind(branch_run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("branch canonical run lookup failed: {error}"))?;
    let Some((run_company_id, run_task_id, external_system, generation)) = run else {
        return Err("branch canonical run does not exist".to_owned());
    };
    if run_company_id != company_id {
        return Err("branch canonical run belongs to a different company".to_owned());
    }
    if run_task_id != Some(intent.branch_task_id) {
        return Err("branch canonical run is not bound to the exact branch task".to_owned());
    }
    if external_system != "hsm" {
        return Err("branch execution intent requires a canonical hsm worker run".to_owned());
    }
    let generation = generation
        .as_deref()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or("branch canonical run has no valid dispatch generation")?;
    if intent.dispatch_generation != Some(generation) {
        return Err(
            "branch canonical run dispatch generation does not match the intent".to_owned(),
        );
    }
    match intent.state.as_str() {
        "dispatching" => {
            sqlx::query(
                "UPDATE company_os_run_fork_branch_execution_intents
                    SET state = 'bound', branch_run_id = $3,
                        bound_at = clock_timestamp()
                  WHERE company_id = $1 AND branch_id = $2
                    AND state = 'dispatching'
                    AND dispatch_generation = $4",
            )
            .bind(company_id)
            .bind(branch_id)
            .bind(branch_run_id)
            .bind(generation)
            .execute(&mut **tx)
            .await
            .map_err(|error| format!("branch execution intent binding failed: {error}"))?;
            sqlx::query(
                "INSERT INTO governance_events
                     (company_id, actor, action, subject_type, subject_id,
                      payload, severity, origin)
                 VALUES ($1, $2, 'run_fork_branch_execution_bound',
                         'run_fork_branch', $3, $4, 'info', 'system')",
            )
            .bind(company_id)
            .bind(actor)
            .bind(branch_id.to_string())
            .bind(sqlx::types::Json(json!({
                "schema": "company_os.run_fork_branch_execution_bound.v1",
                "intent_id": intent.id,
                "branch_id": branch_id,
                "branch_task_id": intent.branch_task_id,
                "branch_run_id": branch_run_id,
                "dispatch_generation": generation,
            })))
            .execute(&mut **tx)
            .await
            .map_err(|error| format!("branch execution binding receipt failed: {error}"))?;
            Ok(Some(intent.id))
        }
        "bound" if intent.branch_run_id == Some(branch_run_id) => Ok(Some(intent.id)),
        "prepared" => Err("branch execution intent must be claimed before run binding".to_owned()),
        "failed" => Err("failed branch execution intent cannot bind a run".to_owned()),
        other => Err(format!(
            "unsupported branch execution intent state: {other}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::run_fork::{
        bind_branch_run, fork_run, fork_run_with_successor_preparation_key,
        valid_successor_preparation_key, ForkBranchSpec,
    };

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("company")
    }

    #[test]
    fn parent_prefix_digest_is_domain_separated_and_order_sensitive() {
        let first = vec![(1, json!({"event_type":"started"}))];
        let second = vec![(2, json!({"event_type":"finished"}))];
        let digest_a = parent_prefix_digest(&first).expect("digest");
        let digest_b = parent_prefix_digest(&second).expect("digest");
        assert!(digest_a.starts_with("sha256:"));
        assert_ne!(digest_a, digest_b);
        assert_ne!(digest_a, format!("sha256:{:x}", Sha256::digest(b"started")));
    }

    #[test]
    fn successor_preparation_key_is_stable_and_request_specific() {
        let branches = vec![
            ForkBranchSpec {
                label: "primary".into(),
                workspace_slug: "workspace-primary".into(),
                budget_scope: "fork/primary".into(),
            },
            ForkBranchSpec {
                label: "alternate".into(),
                workspace_slug: "workspace-alternate".into(),
                budget_scope: "fork/alternate".into(),
            },
        ];
        let company_id = Uuid::from_u128(1);
        let run_id = Uuid::from_u128(2);
        let frame_id = Uuid::from_u128(3);
        let checkpoint_id = Uuid::from_u128(4);
        let first =
            successor_preparation_key(company_id, run_id, frame_id, checkpoint_id, &branches);
        let retry =
            successor_preparation_key(company_id, run_id, frame_id, checkpoint_id, &branches);
        assert_eq!(first, retry);
        assert!(valid_successor_preparation_key(&first));

        let mut changed = branches;
        changed[1].budget_scope = "fork/changed".into();
        let changed_key =
            successor_preparation_key(company_id, run_id, frame_id, checkpoint_id, &changed);
        assert_ne!(first, changed_key);
    }

    #[tokio::test]
    async fn branch_workspace_provisioning_requires_a_persisted_identity() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://hsm:hsm@127.0.0.1:1/not-used")
            .expect("lazy pool");
        let dispatch = BranchExecutionDispatch {
            company_id: Uuid::new_v4(),
            intent_id: Uuid::new_v4(),
            fork_id: Uuid::new_v4(),
            branch_id: Uuid::new_v4(),
            branch_task_id: Uuid::new_v4(),
            parent_run_id: Uuid::new_v4(),
            parent_task_id: Uuid::new_v4(),
            fork_point_sequence: 0,
            parent_event_count: 0,
            parent_history_digest:
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            workspace_slug: format!("workspace-{}", "a".repeat(32)),
            budget_scope: "fork/test".into(),
            run_id: Uuid::new_v4(),
            dispatch_generation: Uuid::new_v4(),
            actor: "runtime".into(),
            shared_package: None,
        };
        let error = ensure_branch_workspace_for_worker(
            &pool,
            &dispatch,
            Uuid::nil(),
            dispatch.dispatch_generation,
        )
        .await
        .expect_err("nil admitted run must be refused before database/filesystem work");
        assert!(error.contains("persisted run identity"), "{error}");
    }

    #[tokio::test]
    async fn branch_workspace_provisioning_refuses_ungoverned_slug() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://hsm:hsm@127.0.0.1:1/not-used")
            .expect("lazy pool");
        let run_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        let dispatch = BranchExecutionDispatch {
            company_id: Uuid::new_v4(),
            intent_id: Uuid::new_v4(),
            fork_id: Uuid::new_v4(),
            branch_id: Uuid::new_v4(),
            branch_task_id: Uuid::new_v4(),
            parent_run_id: Uuid::new_v4(),
            parent_task_id: Uuid::new_v4(),
            fork_point_sequence: 0,
            parent_event_count: 0,
            parent_history_digest:
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            workspace_slug: "workspace-not-a-digest".into(),
            budget_scope: "fork/test".into(),
            run_id,
            dispatch_generation: generation,
            actor: "runtime".into(),
            shared_package: None,
        };
        let error = ensure_branch_workspace_for_worker(&pool, &dispatch, run_id, generation)
            .await
            .expect_err("ungoverned branch workspace must fail closed");
        assert!(error.contains("governed workspace slug"), "{error}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bound_branch_capability_is_exact_and_idempotent(pool: PgPool) {
        let company_id = company(&pool, "bound-branch-capability").await;
        let parent_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number)
             VALUES($1,'parent task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("parent task");
        let parent_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status)
             VALUES($1,$2,'hsm','success') RETURNING id",
        )
        .bind(company_id)
        .bind(parent_task)
        .fetch_one(&pool)
        .await
        .expect("parent run");
        let repository_id = Uuid::new_v4();
        let parent_workspace_slug = format!("workspace-{}", "a".repeat(32));
        let fork = fork_run(
            &pool,
            company_id,
            parent_run,
            0,
            "operator",
            &[
                ForkBranchSpec {
                    label: "one".into(),
                    workspace_slug: format!("workspace-{}", "b".repeat(32)),
                    budget_scope: "fork/one".into(),
                },
                ForkBranchSpec {
                    label: "two".into(),
                    workspace_slug: format!("workspace-{}", "c".repeat(32)),
                    budget_scope: "fork/two".into(),
                },
            ],
        )
        .await
        .expect("fork");
        let prepared = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
            .await
            .expect("prepare branch execution");
        let branch = &prepared.intents[0];
        let dispatch_generation = Uuid::new_v4();
        claim_branch_execution_dispatch(
            &pool,
            company_id,
            branch.branch_id,
            dispatch_generation,
            "runtime",
        )
        .await
        .expect("claim branch");
        let branch_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
             VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3))
             RETURNING id",
        )
        .bind(company_id)
        .bind(branch.branch_task_id)
        .bind(dispatch_generation.to_string())
        .fetch_one(&pool)
        .await
        .expect("branch run");
        bind_branch_run(&pool, company_id, branch.branch_id, branch_run, "runtime")
            .await
            .expect("bind branch run");

        let branch_workspace_slug: String = sqlx::query_scalar(
            "SELECT workspace_slug
               FROM company_os_run_fork_branches
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(branch.branch_id)
        .fetch_one(&pool)
        .await
        .expect("branch workspace slug");

        let mut admin = pool.begin().await.expect("admin transaction");
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .expect("hsm_admin role");
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind("0".repeat(64))
            .execute(&mut *admin)
            .await
            .expect("repository");
        admin.commit().await.expect("admin commit");

        let mut ledger = pool.begin().await.expect("ledger transaction");
        sqlx::query("SET LOCAL ROLE hsm_vcs_ledger_owner")
            .execute(&mut *ledger)
            .await
            .expect("ledger role");
        sqlx::query(
            "INSERT INTO company_vcs_broker_publications(
                 company_id,request_id,repository_id,repository_generation,
                 task_id,run_id,agent_id,workspace_generation,workspace_slug,
                 backend,state,content_digest,vcs_commit_id,successor_device,
                 successor_inode,completed_at
             ) VALUES($1,$2,$3,7,$4,$5,'parent-agent',3,$6,'git','completed',
                      $7,$8,1,2,clock_timestamp())",
        )
        .bind(company_id)
        .bind(Uuid::new_v4())
        .bind(repository_id)
        .bind(parent_task)
        .bind(parent_run)
        .bind(&parent_workspace_slug)
        .bind("0".repeat(64))
        .bind("0".repeat(40))
        .execute(&mut *ledger)
        .await
        .expect("completed parent publication");
        ledger.commit().await.expect("ledger commit");

        let capability_hash = "d".repeat(64);
        let mut tx = pool.begin().await.expect("capability transaction");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .expect("tenant context");
        let issued: String = sqlx::query_scalar(
            "SELECT company_vcs_workspace_issue_bound_branch_capability(
                 $1,$2,$3,$4,$5,$6,$7,7,$8,3,'git',$9,
                 clock_timestamp() + interval '1 hour')",
        )
        .bind(&capability_hash)
        .bind(company_id)
        .bind(branch.branch_id)
        .bind(branch_run)
        .bind(dispatch_generation)
        .bind("runtime")
        .bind(repository_id)
        .bind(branch.branch_task_id)
        .bind(&branch_workspace_slug)
        .fetch_one(&mut *tx)
        .await
        .expect("bound branch capability");
        tx.commit().await.expect("capability commit");
        assert_eq!(issued, capability_hash);

        let retry_hash = "e".repeat(64);
        let mut retry = pool.begin().await.expect("capability retry transaction");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *retry)
            .await
            .expect("retry tenant context");
        let reused: String = sqlx::query_scalar(
            "SELECT company_vcs_workspace_issue_bound_branch_capability(
                 $1,$2,$3,$4,$5,$6,$7,7,$8,3,'git',$9,
                 clock_timestamp() + interval '1 hour')",
        )
        .bind(&retry_hash)
        .bind(company_id)
        .bind(branch.branch_id)
        .bind(branch_run)
        .bind(dispatch_generation)
        .bind("runtime")
        .bind(repository_id)
        .bind(branch.branch_task_id)
        .bind(&branch_workspace_slug)
        .fetch_one(&mut *retry)
        .await
        .expect("idempotent bound capability");
        retry.commit().await.expect("retry commit");
        assert_eq!(reused, capability_hash);

        let mut mismatch = pool.begin().await.expect("mismatch transaction");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *mismatch)
            .await
            .expect("mismatch tenant context");
        let error = sqlx::query_scalar::<_, String>(
            "SELECT company_vcs_workspace_issue_bound_branch_capability(
                 $1,$2,$3,$4,$5,$6,$7,7,$8,3,'git',$9,
                 clock_timestamp() + interval '1 hour')",
        )
        .bind("f".repeat(64))
        .bind(company_id)
        .bind(branch.branch_id)
        .bind(branch_run)
        .bind(Uuid::new_v4())
        .bind("runtime")
        .bind(repository_id)
        .bind(branch.branch_task_id)
        .bind(&branch_workspace_slug)
        .fetch_one(&mut *mismatch)
        .await
        .expect_err("mismatched dispatch generation must be refused");
        assert!(error.to_string().contains("exact canonical run binding"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn preparation_is_idempotent_and_binding_requires_exact_canonical_identity(pool: PgPool) {
        let company_id = company(&pool, "fork-execution-preparation").await;
        let parent_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(
                 company_id,title,specification,workspace_attachment_paths,
                 capability_refs,display_number
             ) VALUES($1,'parent task','parent specification',
                      '[\"parent-workspace\"]'::jsonb,
                      '[{\"kind\":\"workflow_definition\",\"ref\":\"wf-1\"}]'::jsonb,
                      1)
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("parent task");
        let parent_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
             VALUES($1,$2,'hsm','running','{}'::jsonb) RETURNING id",
        )
        .bind(company_id)
        .bind(parent_task)
        .fetch_one(&pool)
        .await
        .expect("parent run");
        sqlx::query(
            "INSERT INTO run_execution_events(
                 run_id,company_id,task_id,event_seq,event_type,payload
             ) VALUES($1,$2,$3,1,'workflow_started','{\"node\":\"root\"}'::jsonb)",
        )
        .bind(parent_run)
        .bind(company_id)
        .bind(parent_task)
        .execute(&pool)
        .await
        .expect("parent event");

        let preparation_key =
            "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        let fork = fork_run_with_successor_preparation_key(
            &pool,
            company_id,
            parent_run,
            1,
            "operator",
            &[
                ForkBranchSpec {
                    label: "one".into(),
                    workspace_slug: "fork-one".into(),
                    budget_scope: "fork/one".into(),
                },
                ForkBranchSpec {
                    label: "two".into(),
                    workspace_slug: "fork-two".into(),
                    budget_scope: "fork/two".into(),
                },
            ],
            preparation_key,
        )
        .await
        .expect("fork");
        let fork_retry = fork_run_with_successor_preparation_key(
            &pool,
            company_id,
            parent_run,
            1,
            "operator",
            &[
                ForkBranchSpec {
                    label: "one".into(),
                    workspace_slug: "fork-one".into(),
                    budget_scope: "fork/one".into(),
                },
                ForkBranchSpec {
                    label: "two".into(),
                    workspace_slug: "fork-two".into(),
                    budget_scope: "fork/two".into(),
                },
            ],
            preparation_key,
        )
        .await
        .expect("idempotent fork retry");
        assert_eq!(fork_retry.fork_id, fork.fork_id);
        assert_eq!(fork_retry.branch_ids, fork.branch_ids);
        let key_rewrite = sqlx::query(
            "UPDATE company_os_run_forks
                SET successor_preparation_key=$3
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(fork.fork_id)
        .bind("sha256:2222222222222222222222222222222222222222222222222222222222222222")
        .execute(&pool)
        .await
        .expect_err("successor preparation identity must be immutable");
        assert!(key_rewrite.to_string().contains("identity is immutable"));

        let prepared = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
            .await
            .expect("prepare branch execution");
        assert_eq!(prepared.intents.len(), 2);
        assert_eq!(prepared.parent_event_count, 1);
        assert!(prepared.parent_history_digest.starts_with("sha256:"));
        let copied_refs: SqlxJson<Value> =
            sqlx::query_scalar("SELECT capability_refs FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(prepared.intents[0].branch_task_id)
                .fetch_one(&pool)
                .await
                .expect("branch capability refs");
        assert_eq!(
            copied_refs.0,
            json!([{ "kind": "workflow_definition", "ref": "wf-1" }])
        );
        let lineage: (Option<Uuid>, Option<Uuid>, Option<i64>) = sqlx::query_as(
            "SELECT parent_task_id,forked_from_task_id,forked_from_seq
               FROM tasks WHERE id=$1",
        )
        .bind(prepared.intents[0].branch_task_id)
        .fetch_one(&pool)
        .await
        .expect("branch lineage");
        assert_eq!(lineage, (Some(parent_task), Some(parent_task), Some(1)));

        let retry = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
            .await
            .expect("idempotent preparation retry");
        assert_eq!(
            retry
                .intents
                .iter()
                .map(|intent| intent.branch_task_id)
                .collect::<Vec<_>>(),
            prepared
                .intents
                .iter()
                .map(|intent| intent.branch_task_id)
                .collect::<Vec<_>>()
        );
        let task_count: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("task count");
        assert_eq!(
            task_count, 3,
            "retry must not create duplicate branch tasks"
        );

        let worker_dispatch = claim_branch_execution_for_worker(
            &pool,
            company_id,
            prepared.intents[1].branch_id,
            "runtime",
        )
        .await
        .expect("canonical worker branch claim");
        assert_eq!(worker_dispatch.company_id, company_id);
        assert_eq!(
            worker_dispatch.branch_task_id,
            prepared.intents[1].branch_task_id
        );
        assert_eq!(worker_dispatch.workspace_slug, "fork-two");
        assert!(!worker_dispatch.run_id.is_nil());
        let persisted_generation: Uuid = sqlx::query_scalar(
            "SELECT dispatch_generation
               FROM company_os_run_fork_branch_execution_intents
              WHERE company_id=$1 AND branch_id=$2",
        )
        .bind(company_id)
        .bind(prepared.intents[1].branch_id)
        .fetch_one(&pool)
        .await
        .expect("persisted worker generation");
        assert_eq!(persisted_generation, worker_dispatch.dispatch_generation);
        let recovered_dispatch = claim_branch_execution_for_worker(
            &pool,
            company_id,
            prepared.intents[1].branch_id,
            "runtime",
        )
        .await
        .expect("canonical worker branch retry");
        assert_eq!(
            recovered_dispatch.dispatch_generation,
            worker_dispatch.dispatch_generation
        );

        let branch = &prepared.intents[0];
        let generation = Uuid::new_v4();
        let claim = claim_branch_execution_dispatch(
            &pool,
            company_id,
            branch.branch_id,
            generation,
            "runtime",
        )
        .await
        .expect("claim dispatch");
        assert!(claim.claimed);
        let rewritten_generation = Uuid::new_v4();
        let rewrite_error = sqlx::query(
            "UPDATE company_os_run_fork_branch_execution_intents
                SET dispatch_generation = $3
              WHERE company_id = $1 AND branch_id = $2",
        )
        .bind(company_id)
        .bind(branch.branch_id)
        .bind(rewritten_generation)
        .execute(&pool)
        .await
        .expect_err("a durable dispatch claim must not be rewritable");
        assert!(
            rewrite_error
                .to_string()
                .contains("state transition fields are immutable"),
            "{rewrite_error}"
        );
        let failed_with_run_error = sqlx::query(
            "UPDATE company_os_run_fork_branch_execution_intents
                SET state = 'failed', branch_run_id = $3,
                    failure_code = 'forged_binding', failed_at = clock_timestamp()
              WHERE company_id = $1 AND branch_id = $2",
        )
        .bind(company_id)
        .bind(branch.branch_id)
        .bind(parent_run)
        .execute(&pool)
        .await
        .expect_err("a failed dispatch must not retain a forged run binding");
        assert!(
            failed_with_run_error
                .to_string()
                .contains("failed branch intent cannot retain a bound run"),
            "{failed_with_run_error}"
        );
        let child_run = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agent_runs(
                 id,company_id,task_id,external_system,status,meta
             ) VALUES($1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4))",
        )
        .bind(child_run)
        .bind(company_id)
        .bind(branch.branch_task_id)
        .bind(generation.to_string())
        .execute(&pool)
        .await
        .expect("canonical child run");
        let binding = bind_branch_run(&pool, company_id, branch.branch_id, child_run, "runtime")
            .await
            .expect("bind canonical child run");
        assert!(binding.bound);
        let state: (String, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
            "SELECT state,branch_run_id,dispatch_generation
               FROM company_os_run_fork_branch_execution_intents
              WHERE company_id=$1 AND branch_id=$2",
        )
        .bind(company_id)
        .bind(branch.branch_id)
        .fetch_one(&pool)
        .await
        .expect("bound intent");
        assert_eq!(state, ("bound".into(), Some(child_run), Some(generation)));

        let mut settlement_tx = pool.begin().await.expect("branch settlement transaction");
        record_branch_terminal_receipt_tx(
            &mut settlement_tx,
            company_id,
            child_run,
            generation,
            "runtime",
            "success",
            "done",
            "sha256:terminal-fingerprint",
            false,
        )
        .await
        .expect("branch terminal receipt");
        record_branch_terminal_receipt_tx(
            &mut settlement_tx,
            company_id,
            child_run,
            generation,
            "runtime",
            "success",
            "done",
            "sha256:terminal-fingerprint",
            false,
        )
        .await
        .expect("idempotent branch terminal receipt");
        settlement_tx
            .commit()
            .await
            .expect("branch settlement commit");
        let terminal_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
              WHERE company_id=$1
                AND action='run_fork_branch_execution_terminal'
                AND subject_id=$2
                AND payload->>'run_id'=$3
                AND payload->>'dispatch_generation'=$4",
        )
        .bind(company_id)
        .bind(branch.branch_id.to_string())
        .bind(child_run.to_string())
        .bind(generation.to_string())
        .fetch_one(&pool)
        .await
        .expect("branch terminal receipt count");
        assert_eq!(terminal_receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn mismatched_generation_stays_dispatching_then_fails_once(pool: PgPool) {
        let company_id = company(&pool, "fork-execution-failure").await;
        let parent_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number)
             VALUES($1,'parent task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("parent task");
        let parent_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status)
             VALUES($1,$2,'hsm','running') RETURNING id",
        )
        .bind(company_id)
        .bind(parent_task)
        .fetch_one(&pool)
        .await
        .expect("parent run");
        let fork = fork_run(
            &pool,
            company_id,
            parent_run,
            0,
            "operator",
            &[
                ForkBranchSpec {
                    label: "one".into(),
                    workspace_slug: "failure-one".into(),
                    budget_scope: "failure/one".into(),
                },
                ForkBranchSpec {
                    label: "two".into(),
                    workspace_slug: "failure-two".into(),
                    budget_scope: "failure/two".into(),
                },
            ],
        )
        .await
        .expect("fork");
        let prepared = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
            .await
            .expect("prepare");
        let branch = &prepared.intents[0];
        let generation = Uuid::new_v4();
        claim_branch_execution_dispatch(&pool, company_id, branch.branch_id, generation, "runtime")
            .await
            .expect("claim");
        let wrong_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
             VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3))
             RETURNING id",
        )
        .bind(company_id)
        .bind(branch.branch_task_id)
        .bind(Uuid::new_v4().to_string())
        .fetch_one(&pool)
        .await
        .expect("wrong-generation run");
        let error = bind_branch_run(&pool, company_id, branch.branch_id, wrong_run, "runtime")
            .await
            .expect_err("wrong generation must be refused");
        assert!(error.contains("generation"), "{error}");
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_os_run_fork_branch_execution_intents
              WHERE company_id=$1 AND branch_id=$2",
        )
        .bind(company_id)
        .bind(branch.branch_id)
        .fetch_one(&pool)
        .await
        .expect("dispatching state");
        assert_eq!(state, "dispatching");
        assert!(fail_branch_execution_dispatch(
            &pool,
            company_id,
            branch.branch_id,
            generation,
            "worker_generation_mismatch",
            "runtime",
        )
        .await
        .expect("record failure"));
        assert!(!fail_branch_execution_dispatch(
            &pool,
            company_id,
            branch.branch_id,
            generation,
            "worker_generation_mismatch",
            "runtime",
        )
        .await
        .expect("failure retry"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dispatching_retry_is_refused_after_gate_settlement(pool: PgPool) {
        let company_id = company(&pool, "fork-execution-gate-fence").await;
        let parent_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number)
             VALUES($1,'parent task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("parent task");
        let parent_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status)
             VALUES($1,$2,'hsm','running') RETURNING id",
        )
        .bind(company_id)
        .bind(parent_task)
        .fetch_one(&pool)
        .await
        .expect("parent run");
        let fork = fork_run(
            &pool,
            company_id,
            parent_run,
            0,
            "operator",
            &[
                ForkBranchSpec {
                    label: "one".into(),
                    workspace_slug: "gate-fence-one".into(),
                    budget_scope: "gate-fence/one".into(),
                },
                ForkBranchSpec {
                    label: "two".into(),
                    workspace_slug: "gate-fence-two".into(),
                    budget_scope: "gate-fence/two".into(),
                },
            ],
        )
        .await
        .expect("fork");
        let prepared = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
            .await
            .expect("prepare");
        let loser = &prepared.intents[0];
        claim_branch_execution_for_worker(&pool, company_id, loser.branch_id, "runtime")
            .await
            .expect("claim");
        // Record the Gate outcome directly rather than driving a real
        // selection. Once a fork has prepared an execution intent, settlement is
        // Gate-only (`company_run_fork_gate_only_transition_guard`), and the
        // Gate additionally demands every branch executing plus definitive
        // workspace and terminal evidence -- an end-to-end setup already covered
        // by `prepared_branch_worker_route_clones_settles_and_binds_successor_lineage`.
        // The subject *here* is narrower: a `dispatching` intent must not resume
        // once a winner exists. Establish exactly that precondition through the
        // schema's own `run_fork` projection-rebuild authorization, which is how
        // the gate-only guard is meant to be satisfied outside the Gate.
        let mut settle_tx = pool.begin().await.expect("begin gate settlement rebuild");
        sqlx::query("SET LOCAL hsm.projection_rebuild_kind = 'run_fork'")
            .execute(&mut *settle_tx)
            .await
            .expect("authorize run_fork projection rebuild");
        sqlx::query(
            "UPDATE company_os_run_forks
                SET winner_branch_id=$3,
                    selected_at=now(),
                    selection_rationale='the second branch has the stronger evidence'
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(fork.fork_id)
        .bind(prepared.intents[1].branch_id)
        .execute(&mut *settle_tx)
        .await
        .expect("record gate winner");
        settle_tx
            .commit()
            .await
            .expect("commit gate settlement rebuild");

        let retry =
            claim_branch_execution_for_worker(&pool, company_id, loser.branch_id, "runtime")
                .await
                .expect_err("a dispatching loser cannot resume after Gate settlement");
        assert!(retry.contains("after Gate settlement"), "{retry}");
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_os_run_fork_branch_execution_intents
              WHERE company_id=$1 AND branch_id=$2",
        )
        .bind(company_id)
        .bind(loser.branch_id)
        .fetch_one(&pool)
        .await
        .expect("intent state");
        assert_eq!(state, "dispatching");
    }
}
