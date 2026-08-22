//! Governed subagent delegation: the parent→child run primitive.
//!
//! A parent agent run delegates one focused unit of work to one child agent
//! run under a fixed role (bead `hsm-subagent-spawn-ledger-k4cn`, slice 1 of
//! `hsm-governed-subagent-delegation-5pp6`).  This module deliberately does
//! not schedule work — it mirrors the run-fork execution intent discipline:
//! child tasks are ordinary Company OS tasks, child runs are admitted by the
//! existing worker runtime, and this ledger only records the lineage and a
//! small recovery state machine (`prepared → dispatching → bound → terminal`,
//! with `failed` off the dispatching edge) that refuses anything but an exact
//! child task/run/generation match.
//!
//! Spawn-tree bounds are stamped at spawn time (`root_run_id`, `spawn_depth`)
//! so depth and cumulative spawn-count caps are one flat indexed query under
//! a per-tree advisory lock — never a recursive walk, never a prompt-level
//! convention.
//!
//! Distinct from the task spawn-rule engine (`http_tasks::spawn_subagent_tasks`
//! over `task_spawn_rules`): that surface fans a TASK into persona subtasks
//! when it reaches a trigger state, with no run lineage. This one lets a
//! RUNNING agent delegate mid-run to a role-scoped child run with exact run
//! binding and lane authority. Both create ordinary tasks and compose.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::run_status::RunStatus;
use super::worker_lane::WorkerLane;

/// Domain tag for the derived idempotency key.
const SPAWN_KEY_DOMAIN: &str = "company_os.subagent_spawn.request.v1";
/// Advisory-lock domain serializing spawns within one run tree.
const SPAWN_TREE_LOCK_DOMAIN: &str = "hsm.subagent-spawn-tree.v1";

/// The fixed, governed role vocabulary (pi-subagents parity).  Roles map onto
/// the existing worker-lane authority split: only `worker` runs in the
/// mutating lane; every other role is scout-lane (read-only) by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentRole {
    Scout,
    Researcher,
    Reviewer,
    Oracle,
    Worker,
}

impl SubagentRole {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "scout" => Ok(Self::Scout),
            "researcher" => Ok(Self::Researcher),
            "reviewer" => Ok(Self::Reviewer),
            "oracle" => Ok(Self::Oracle),
            "worker" => Ok(Self::Worker),
            other => Err(format!(
                "unknown subagent role `{other}` (expected scout, researcher, reviewer, oracle, or worker)"
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scout => "scout",
            Self::Researcher => "researcher",
            Self::Reviewer => "reviewer",
            Self::Oracle => "oracle",
            Self::Worker => "worker",
        }
    }

    /// Which worker lane the child run is admitted under.  This is the
    /// authority boundary: the lane, not the charter prose, is what blocks
    /// mutation tools for non-worker roles.
    pub const fn worker_lane(self) -> WorkerLane {
        match self {
            Self::Worker => WorkerLane::Full,
            _ => WorkerLane::Lite,
        }
    }

    /// The role charter prepended to the child task's specification.
    pub const fn charter(self) -> &'static str {
        match self {
            Self::Scout => {
                "You are a scout subagent: reconnoiter the codebase or system \
                 named in the directive and report findings with exact paths \
                 and identifiers. You do not modify anything."
            }
            Self::Researcher => {
                "You are a researcher subagent: gather evidence from \
                 documentation and external sources for the directive and \
                 report conclusions with citations. You do not modify anything."
            }
            Self::Reviewer => {
                "You are a reviewer subagent: assess the work named in the \
                 directive for correctness, safety, and fit, and report \
                 concrete findings ranked by severity. You do not modify \
                 anything; verdicts are reported, not applied."
            }
            Self::Oracle => {
                "You are an oracle subagent: challenge the assumptions in the \
                 directive, find the strongest counterarguments, and report \
                 them. You do not modify anything."
            }
            Self::Worker => {
                "You are a worker subagent: implement exactly what the \
                 directive asks, verify it, and report what changed."
            }
        }
    }
}

/// Caps enforced at prepare time, under the per-tree advisory lock.
/// Resolved from env only at governed call sites (`from_env`); the core takes
/// them as data so tests never mutate process environment.
#[derive(Debug, Clone, Copy)]
pub struct SubagentSpawnLimits {
    pub max_depth: i32,
    /// Cumulative non-failed spawns per run tree (failed dispatches release
    /// their slot so a transient dispatch failure is retryable).
    pub max_tree_spawns: i64,
    /// Cumulative USD spend (micros) across the run tree's tasks before new
    /// spawns are refused, mirroring `composition_hard_stop` semantics.
    /// `None` skips the check: every child dispatch already passes the
    /// company/role monthly hard stop, and depth + count bound the tree, so
    /// this cap is an additional per-tree ceiling, not the only one.
    pub max_tree_spend_micros: Option<i64>,
}

impl Default for SubagentSpawnLimits {
    fn default() -> Self {
        Self {
            max_depth: 3,
            max_tree_spawns: 16,
            max_tree_spend_micros: None,
        }
    }
}

impl SubagentSpawnLimits {
    pub fn from_env() -> Self {
        let defaults = Self::default();
        let read = |name: &str, fallback: i64| {
            std::env::var(name)
                .ok()
                .and_then(|raw| raw.trim().parse::<i64>().ok())
                .filter(|value| *value >= 1)
                .unwrap_or(fallback)
        };
        Self {
            max_depth: read("HSM_SUBAGENT_MAX_DEPTH", defaults.max_depth as i64) as i32,
            max_tree_spawns: read("HSM_SUBAGENT_MAX_TREE_SPAWNS", defaults.max_tree_spawns),
            max_tree_spend_micros: std::env::var("HSM_SUBAGENT_MAX_TREE_SPEND_MICROS")
                .ok()
                .and_then(|raw| raw.trim().parse::<i64>().ok())
                .filter(|value| *value >= 1),
        }
    }
}

/// Derived response-loss-safe idempotency key: retrying the same delegation
/// request lands on the same ledger row instead of a second child.
pub fn subagent_spawn_key(
    company_id: Uuid,
    parent_run_id: Uuid,
    role: SubagentRole,
    directive: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(SPAWN_KEY_DOMAIN.as_bytes());
    hasher.update([0u8]);
    hasher.update(company_id.as_bytes());
    hasher.update(parent_run_id.as_bytes());
    hasher.update(role.as_str().as_bytes());
    hasher.update([0u8]);
    hasher.update(directive.trim().as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

pub fn valid_subagent_spawn_key(key: &str) -> bool {
    key.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

#[derive(Debug, Clone)]
pub struct SubagentSpawnPreparation {
    pub spawn_id: Uuid,
    pub child_task_id: Uuid,
    pub parent_run_id: Uuid,
    pub parent_task_id: Uuid,
    pub root_run_id: Uuid,
    pub spawn_depth: i32,
    pub role: SubagentRole,
    pub spawn_key: String,
    pub newly_prepared: bool,
}

#[derive(Debug, Clone)]
pub struct SubagentDispatchClaim {
    pub spawn_id: Uuid,
    pub child_task_id: Uuid,
    pub dispatch_generation: Uuid,
    pub claimed: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SubagentRunBinding {
    pub bound: bool,
}

#[derive(Debug, Clone)]
pub struct SubagentSettlement {
    pub settled: bool,
    pub child_status: String,
}

#[derive(sqlx::FromRow)]
struct SpawnRow {
    id: Uuid,
    parent_run_id: Uuid,
    parent_task_id: Uuid,
    root_run_id: Uuid,
    spawn_depth: i32,
    role: String,
    spawn_key: String,
    directive: String,
    child_task_id: Uuid,
    child_run_id: Option<Uuid>,
    dispatch_generation: Option<Uuid>,
    state: String,
    failure_code: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ParentTask {
    id: Uuid,
    primary_goal_id: Option<Uuid>,
    project_id: Option<Uuid>,
    goal_ancestry: SqlxJson<Value>,
    workspace_attachment_paths: SqlxJson<Value>,
    capability_refs: SqlxJson<Value>,
    owner_persona: Option<String>,
    priority: i32,
}

fn require_actor(actor: &str) -> Result<&str, String> {
    let actor = actor.trim();
    if actor.is_empty() {
        Err("subagent delegation requires a non-empty actor".to_owned())
    } else {
        Ok(actor)
    }
}

fn require_directive(directive: &str) -> Result<&str, String> {
    let trimmed = directive.trim();
    if trimmed.is_empty() {
        return Err("subagent delegation requires a non-empty directive".to_owned());
    }
    if trimmed.len() > 8192 {
        return Err("subagent directive exceeds 8192 bytes".to_owned());
    }
    Ok(trimmed)
}

async fn load_spawn_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    spawn_id: Uuid,
) -> Result<Option<SpawnRow>, String> {
    sqlx::query_as::<_, SpawnRow>(
        "SELECT id, parent_run_id, parent_task_id, root_run_id, spawn_depth,
                role, spawn_key, directive, child_task_id, child_run_id,
                dispatch_generation, state, failure_code
           FROM company_os_subagent_spawns
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(spawn_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("subagent spawn lookup failed: {error}"))
}

async fn append_spawn_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    spawn_id: Uuid,
    payload: Value,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, $3, 'subagent_spawn', $4, $5, 'info', 'system')",
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(spawn_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("subagent spawn receipt failed: {error}"))?;
    Ok(())
}

fn child_task_title(role: SubagentRole, directive: &str) -> String {
    let mut summary: String = directive.chars().take(96).collect();
    if directive.chars().count() > 96 {
        summary.push('…');
    }
    format!("{} subagent: {}", role.as_str(), summary)
}

fn child_task_specification(
    role: SubagentRole,
    directive: &str,
    parent_run_id: Uuid,
    parent_task_id: Uuid,
) -> String {
    format!(
        "{charter}\n\n## Delegated directive\n\n{directive}\n\n## Provenance\n\n\
         Delegated by run `{parent_run_id}` (task `{parent_task_id}`) as a \
         `{role}` subagent. Worker lane: `{lane}`.",
        charter = role.charter(),
        role = role.as_str(),
        lane = role.worker_lane().as_str(),
    )
}

/// Prepare one subagent spawn: create the ordinary child task and the ledger
/// row, under the per-tree advisory lock that makes the depth and cumulative
/// spawn caps race-free.  Idempotent on `spawn_key` — replaying the same
/// request returns the existing preparation instead of a second child.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_subagent_spawn(
    pool: &PgPool,
    company_id: Uuid,
    parent_run_id: Uuid,
    role: SubagentRole,
    directive: &str,
    actor: &str,
    spawn_key: Option<&str>,
    limits: &SubagentSpawnLimits,
) -> Result<SubagentSpawnPreparation, String> {
    let actor = require_actor(actor)?;
    let directive = require_directive(directive)?;
    let spawn_key = match spawn_key {
        Some(key) => {
            if !valid_subagent_spawn_key(key) {
                return Err("subagent spawn key must match sha256:<64 lowercase hex>".to_owned());
            }
            key.to_owned()
        }
        None => subagent_spawn_key(company_id, parent_run_id, role, directive),
    };

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent spawn transaction failed: {error}"))?;

    // Serialize on the parent run and refuse finished parents: a run that is
    // over cannot delegate new work.
    let parent: Option<(Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT company_id, task_id, status
           FROM agent_runs_stored
          WHERE id = $1
          FOR UPDATE",
    )
    .bind(parent_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent parent run lookup failed: {error}"))?;
    let Some((parent_company_id, parent_task_id, parent_status)) = parent else {
        return Err("subagent parent run does not exist".to_owned());
    };
    if parent_company_id != company_id {
        return Err("subagent parent run belongs to a different company".to_owned());
    }
    let parent_status = RunStatus::parse_agent_run(&parent_status)
        .map_err(|error| format!("subagent parent run status is invalid: {error}"))?;
    if parent_status.is_finished() {
        return Err("a finished parent run cannot spawn a subagent".to_owned());
    }
    let parent_task_id =
        parent_task_id.ok_or("subagent delegation requires a task-bound parent run")?;

    // Resolve the run tree this spawn belongs to.  A parent that is itself a
    // subagent inherits its root and sits one level deeper.
    let parent_lineage: Option<(Uuid, i32)> = sqlx::query_as(
        "SELECT root_run_id, spawn_depth
           FROM company_os_subagent_spawns
          WHERE company_id = $1 AND child_run_id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(parent_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent lineage lookup failed: {error}"))?;
    let (root_run_id, spawn_depth) = match parent_lineage {
        Some((root, parent_depth)) => (root, parent_depth + 1),
        None => (parent_run_id, 1),
    };

    // One advisory lock per run tree: every spawn in the tree serializes here,
    // so the caps below cannot be raced past by concurrent prepares.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(SPAWN_TREE_LOCK_DOMAIN)
        .bind(root_run_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("subagent spawn-tree lock failed: {error}"))?;

    // Idempotent replay must be answered before the caps: a spawn that already
    // exists already holds its slot.
    let existing: Option<SpawnRow> = sqlx::query_as(
        "SELECT id, parent_run_id, parent_task_id, root_run_id, spawn_depth,
                role, spawn_key, directive, child_task_id, child_run_id,
                dispatch_generation, state, failure_code
           FROM company_os_subagent_spawns
          WHERE company_id = $1 AND spawn_key = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(&spawn_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent spawn replay lookup failed: {error}"))?;
    if let Some(existing) = existing {
        if existing.parent_run_id != parent_run_id
            || existing.role != role.as_str()
            || existing.directive != directive
        {
            return Err(
                "subagent spawn key is already bound to a different delegation request".to_owned(),
            );
        }
        tx.commit()
            .await
            .map_err(|error| format!("subagent spawn replay commit failed: {error}"))?;
        return Ok(SubagentSpawnPreparation {
            spawn_id: existing.id,
            child_task_id: existing.child_task_id,
            parent_run_id: existing.parent_run_id,
            parent_task_id: existing.parent_task_id,
            root_run_id: existing.root_run_id,
            spawn_depth: existing.spawn_depth,
            role,
            spawn_key: existing.spawn_key,
            newly_prepared: false,
        });
    }

    if spawn_depth > limits.max_depth {
        return Err(format!(
            "subagent spawn depth {spawn_depth} exceeds the maximum of {}",
            limits.max_depth
        ));
    }
    let tree_spawns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_os_subagent_spawns
          WHERE company_id = $1 AND root_run_id = $2 AND state <> 'failed'",
    )
    .bind(company_id)
    .bind(root_run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent spawn budget count failed: {error}"))?;
    if tree_spawns >= limits.max_tree_spawns {
        return Err(format!(
            "subagent spawn budget exhausted: run tree {root_run_id} already holds \
             {tree_spawns} of {} spawns",
            limits.max_tree_spawns
        ));
    }
    // The tree spend ceiling counts every task in the tree — the root run's
    // task and every child task ever spawned under the root, failed dispatches
    // included, because their spend was incurred regardless of slot release.
    if let Some(max_tree_spend_micros) = limits.max_tree_spend_micros {
        let spent_micros: i64 = sqlx::query_scalar(
            r#"SELECT COALESCE(ROUND(SUM(spend.amount) * 1000000),0)::bigint
               FROM spend_events spend
               WHERE spend.company_id=$1 AND spend.unit='usd'
                 AND spend.task_id IN (
                     SELECT run.task_id FROM agent_runs_stored run
                      WHERE run.company_id=$1 AND run.id=$2 AND run.task_id IS NOT NULL
                     UNION
                     SELECT spawn.child_task_id FROM company_os_subagent_spawns spawn
                      WHERE spawn.company_id=$1 AND spawn.root_run_id=$2)"#,
        )
        .bind(company_id)
        .bind(root_run_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("subagent tree spend lookup failed: {error}"))?;
        if spent_micros >= max_tree_spend_micros {
            return Err(format!(
                "subagent tree spend budget exhausted: run tree {root_run_id} has spent \
                 {spent_micros} of {max_tree_spend_micros} micros"
            ));
        }
    }

    let parent_task: Option<ParentTask> = sqlx::query_as(
        "SELECT id, primary_goal_id, project_id, goal_ancestry,
                workspace_attachment_paths, capability_refs, owner_persona,
                priority
           FROM tasks
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(parent_task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent parent task lookup failed: {error}"))?;
    let Some(parent_task) = parent_task else {
        return Err("subagent parent run task is missing for this company".to_owned());
    };

    // The task baseline triggers read this transaction-local actor, so the
    // ordinary task insert participates in the existing immutable ledgers.
    sqlx::query("SELECT set_config('hsm.task_event_actor', $1, true)")
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("subagent task actor binding failed: {error}"))?;

    let display_number = super::http_tasks::next_task_display_number_tx(&mut tx, company_id)
        .await
        .map_err(|error| format!("subagent task display number allocation failed: {error}"))?;
    let child_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks (
             company_id, primary_goal_id, project_id, goal_ancestry,
             title, specification, workspace_attachment_paths,
             capability_refs, owner_persona, parent_task_id, priority,
             requires_human, display_number
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, false, $12)
         RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task.primary_goal_id)
    .bind(parent_task.project_id)
    .bind(&parent_task.goal_ancestry)
    .bind(child_task_title(role, directive))
    .bind(child_task_specification(
        role,
        directive,
        parent_run_id,
        parent_task_id,
    ))
    .bind(&parent_task.workspace_attachment_paths)
    .bind(&parent_task.capability_refs)
    .bind(&parent_task.owner_persona)
    .bind(Some(parent_task.id))
    .bind(parent_task.priority)
    .bind(display_number)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent child task creation failed: {error}"))?;

    let spawn_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_subagent_spawns (
             company_id, parent_run_id, parent_task_id, root_run_id,
             spawn_depth, role, directive, spawn_key, actor, child_task_id
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING id",
    )
    .bind(company_id)
    .bind(parent_run_id)
    .bind(parent_task_id)
    .bind(root_run_id)
    .bind(spawn_depth)
    .bind(role.as_str())
    .bind(directive)
    .bind(&spawn_key)
    .bind(actor)
    .bind(child_task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent spawn ledger insert failed: {error}"))?;

    append_spawn_event_tx(
        &mut tx,
        company_id,
        actor,
        "subagent_spawn_prepared",
        spawn_id,
        json!({
            "schema": "company_os.subagent_spawn.v1",
            "spawn_id": spawn_id,
            "parent_run_id": parent_run_id,
            "parent_task_id": parent_task_id,
            "root_run_id": root_run_id,
            "spawn_depth": spawn_depth,
            "role": role.as_str(),
            "worker_lane": role.worker_lane().as_str(),
            "child_task_id": child_task_id,
            "spawn_key": spawn_key,
        }),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|error| format!("subagent spawn commit failed: {error}"))?;
    Ok(SubagentSpawnPreparation {
        spawn_id,
        child_task_id,
        parent_run_id,
        parent_task_id,
        root_run_id,
        spawn_depth,
        role,
        spawn_key,
        newly_prepared: true,
    })
}

/// Claim one prepared spawn for dispatch by the existing worker runtime.
/// Supplying the generation here gives the later bind step an exact value to
/// compare against the canonical run's persisted metadata.
pub async fn claim_subagent_dispatch(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
) -> Result<SubagentDispatchClaim, String> {
    let actor = require_actor(actor)?;
    if dispatch_generation.is_nil() {
        return Err("subagent dispatch generation must be non-nil".to_owned());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent dispatch claim transaction failed: {error}"))?;
    let spawn = load_spawn_tx(&mut tx, company_id, spawn_id)
        .await?
        .ok_or("subagent spawn is not prepared")?;
    match spawn.state.as_str() {
        "prepared" => {
            sqlx::query(
                "UPDATE company_os_subagent_spawns
                    SET state = 'dispatching', dispatch_generation = $3,
                        dispatch_started_at = clock_timestamp()
                  WHERE company_id = $1 AND id = $2 AND state = 'prepared'",
            )
            .bind(company_id)
            .bind(spawn_id)
            .bind(dispatch_generation)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("subagent dispatch claim failed: {error}"))?;
            append_spawn_event_tx(
                &mut tx,
                company_id,
                actor,
                "subagent_spawn_dispatching",
                spawn_id,
                json!({
                    "schema": "company_os.subagent_spawn_dispatch.v1",
                    "spawn_id": spawn_id,
                    "child_task_id": spawn.child_task_id,
                    "dispatch_generation": dispatch_generation,
                }),
            )
            .await?;
            tx.commit()
                .await
                .map_err(|error| format!("subagent dispatch claim commit failed: {error}"))?;
            Ok(SubagentDispatchClaim {
                spawn_id,
                child_task_id: spawn.child_task_id,
                dispatch_generation,
                claimed: true,
            })
        }
        "dispatching" => {
            if spawn.dispatch_generation != Some(dispatch_generation) {
                return Err(
                    "subagent spawn is already claimed by another dispatch generation".to_owned(),
                );
            }
            tx.commit()
                .await
                .map_err(|error| format!("subagent dispatch replay commit failed: {error}"))?;
            Ok(SubagentDispatchClaim {
                spawn_id,
                child_task_id: spawn.child_task_id,
                dispatch_generation,
                claimed: false,
            })
        }
        other => Err(format!(
            "subagent spawn in state `{other}` cannot be claimed for dispatch"
        )),
    }
}

pub async fn bind_subagent_run(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    child_run_id: Uuid,
    actor: &str,
) -> Result<SubagentRunBinding, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent run binding transaction failed: {error}"))?;
    let binding = bind_subagent_run_tx(&mut tx, company_id, spawn_id, child_run_id, actor).await?;
    tx.commit()
        .await
        .map_err(|error| format!("subagent run binding commit failed: {error}"))?;
    Ok(binding)
}

/// Transaction-bound spawn/run binding for the canonical worker admission
/// transaction: the ledger row and the admitted run commit or roll back
/// together, so a crash cannot leave a false binding.
pub(crate) async fn bind_subagent_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    spawn_id: Uuid,
    child_run_id: Uuid,
    actor: &str,
) -> Result<SubagentRunBinding, String> {
    let actor = require_actor(actor)?;
    let spawn = load_spawn_tx(tx, company_id, spawn_id)
        .await?
        .ok_or("unknown subagent spawn for this company")?;
    let run: Option<(Uuid, Option<Uuid>, String, Option<String>)> = sqlx::query_as(
        "SELECT company_id, task_id, external_system,
                meta->>'dispatch_generation'
           FROM agent_runs_stored
          WHERE id = $1",
    )
    .bind(child_run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("subagent child run lookup failed: {error}"))?;
    let Some((run_company_id, run_task_id, external_system, generation)) = run else {
        return Err("subagent child run does not exist".to_owned());
    };
    if run_company_id != company_id {
        return Err("subagent child run belongs to a different company".to_owned());
    }
    if run_task_id != Some(spawn.child_task_id) {
        return Err("subagent child run is not bound to the exact child task".to_owned());
    }
    if external_system != "hsm" {
        return Err("subagent delegation requires a canonical hsm worker run".to_owned());
    }
    match spawn.state.as_str() {
        "dispatching" => {
            let generation = generation
                .as_deref()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or("subagent child run has no valid dispatch generation")?;
            if spawn.dispatch_generation != Some(generation) {
                return Err(
                    "subagent child run dispatch generation does not match the claimed spawn"
                        .to_owned(),
                );
            }
            sqlx::query(
                "UPDATE company_os_subagent_spawns
                    SET state = 'bound', child_run_id = $3,
                        bound_at = clock_timestamp()
                  WHERE company_id = $1 AND id = $2
                    AND state = 'dispatching'
                    AND dispatch_generation = $4",
            )
            .bind(company_id)
            .bind(spawn_id)
            .bind(child_run_id)
            .bind(generation)
            .execute(&mut **tx)
            .await
            .map_err(|error| format!("subagent run binding failed: {error}"))?;
            append_spawn_event_tx(
                tx,
                company_id,
                actor,
                "subagent_run_bound",
                spawn_id,
                json!({
                    "schema": "company_os.subagent_run_bound.v1",
                    "spawn_id": spawn_id,
                    "child_task_id": spawn.child_task_id,
                    "child_run_id": child_run_id,
                    "dispatch_generation": generation,
                }),
            )
            .await?;
            Ok(SubagentRunBinding { bound: true })
        }
        "bound" if spawn.child_run_id == Some(child_run_id) => {
            Ok(SubagentRunBinding { bound: false })
        }
        "prepared" => Err("subagent spawn must be claimed before run binding".to_owned()),
        "failed" => Err("a failed subagent spawn cannot bind a run".to_owned()),
        other => Err(format!("unsupported subagent spawn state: {other}")),
    }
}

/// Mark a claimed dispatch as failed, releasing the spawn's budget slot.
/// Returns `true` when this call performed the transition.
pub async fn fail_subagent_dispatch(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    failure_code: &str,
    actor: &str,
) -> Result<bool, String> {
    let actor = require_actor(actor)?;
    let failure_code = failure_code.trim();
    if failure_code.is_empty() {
        return Err("subagent dispatch failure requires a failure code".to_owned());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent dispatch failure transaction failed: {error}"))?;
    let spawn = load_spawn_tx(&mut tx, company_id, spawn_id)
        .await?
        .ok_or("unknown subagent spawn for this company")?;
    match spawn.state.as_str() {
        "dispatching" => {
            sqlx::query(
                "UPDATE company_os_subagent_spawns
                    SET state = 'failed', failure_code = $3,
                        failed_at = clock_timestamp()
                  WHERE company_id = $1 AND id = $2 AND state = 'dispatching'",
            )
            .bind(company_id)
            .bind(spawn_id)
            .bind(failure_code)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("subagent dispatch failure update failed: {error}"))?;
            append_spawn_event_tx(
                &mut tx,
                company_id,
                actor,
                "subagent_spawn_failed",
                spawn_id,
                json!({
                    "schema": "company_os.subagent_spawn_failed.v1",
                    "spawn_id": spawn_id,
                    "child_task_id": spawn.child_task_id,
                    "failure_code": failure_code,
                }),
            )
            .await?;
            tx.commit()
                .await
                .map_err(|error| format!("subagent dispatch failure commit failed: {error}"))?;
            Ok(true)
        }
        "failed" if spawn.failure_code.as_deref() == Some(failure_code) => {
            tx.commit()
                .await
                .map_err(|error| format!("subagent failure replay commit failed: {error}"))?;
            Ok(false)
        }
        other => Err(format!(
            "subagent spawn in state `{other}` cannot record a dispatch failure"
        )),
    }
}

/// Settle a bound spawn once its child run is over.  Refuses while the child
/// is still live so the ledger can never claim a delegation finished before
/// the run-status authority says it did.
pub async fn settle_subagent_spawn(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    actor: &str,
) -> Result<SubagentSettlement, String> {
    let actor = require_actor(actor)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent settlement transaction failed: {error}"))?;
    let spawn = load_spawn_tx(&mut tx, company_id, spawn_id)
        .await?
        .ok_or("unknown subagent spawn for this company")?;
    let child_run_id = match spawn.state.as_str() {
        "bound" => spawn
            .child_run_id
            .ok_or("bound subagent spawn is missing its child run")?,
        "terminal" => {
            let child_run_id = spawn
                .child_run_id
                .ok_or("terminal subagent spawn is missing its child run")?;
            let status: String =
                sqlx::query_scalar("SELECT status FROM agent_runs_stored WHERE id = $1")
                    .bind(child_run_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|error| format!("subagent child status lookup failed: {error}"))?;
            tx.commit()
                .await
                .map_err(|error| format!("subagent settlement replay commit failed: {error}"))?;
            return Ok(SubagentSettlement {
                settled: false,
                child_status: status,
            });
        }
        other => {
            return Err(format!(
                "subagent spawn in state `{other}` cannot be settled"
            ));
        }
    };
    let status: String = sqlx::query_scalar("SELECT status FROM agent_runs_stored WHERE id = $1")
        .bind(child_run_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("subagent child status lookup failed: {error}"))?;
    let parsed = RunStatus::parse_agent_run(&status)
        .map_err(|error| format!("subagent child run status is invalid: {error}"))?;
    if !parsed.is_finished() {
        return Err("subagent spawn settlement requires a finished child run".to_owned());
    }
    sqlx::query(
        "UPDATE company_os_subagent_spawns
            SET state = 'terminal', settled_at = clock_timestamp()
          WHERE company_id = $1 AND id = $2 AND state = 'bound'",
    )
    .bind(company_id)
    .bind(spawn_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("subagent settlement update failed: {error}"))?;
    append_spawn_event_tx(
        &mut tx,
        company_id,
        actor,
        "subagent_spawn_terminal",
        spawn_id,
        json!({
            "schema": "company_os.subagent_spawn_terminal.v1",
            "spawn_id": spawn_id,
            "child_task_id": spawn.child_task_id,
            "child_run_id": child_run_id,
            "child_status": status,
        }),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| format!("subagent settlement commit failed: {error}"))?;
    Ok(SubagentSettlement {
        settled: true,
        child_status: status,
    })
}

/// Everything the canonical worker admission path needs to dispatch a claimed
/// subagent spawn with exact identity.  Mirrors the run-fork
/// `BranchExecutionDispatch` handoff shape.
#[derive(Debug, Clone)]
pub(crate) struct SubagentExecutionDispatch {
    pub(crate) company_id: Uuid,
    pub(crate) spawn_id: Uuid,
    pub(crate) child_task_id: Uuid,
    #[allow(dead_code)]
    pub(crate) parent_run_id: Uuid,
    pub(crate) role: SubagentRole,
    /// Candidate run identity for the canonical admission insert.
    pub(crate) run_id: Uuid,
    pub(crate) dispatch_generation: Uuid,
    pub(crate) actor: String,
}

/// Claim one spawn for dispatch by the existing worker runtime, returning the
/// exact identity the canonical admission transaction must use.  `prepared`
/// claims fresh; `dispatching` and `bound` are recovery re-entries that reuse
/// the persisted generation (and run, when bound); `failed`/`terminal` refuse.
pub(crate) async fn claim_subagent_execution_for_worker(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    actor: &str,
) -> Result<SubagentExecutionDispatch, String> {
    let actor = require_actor(actor)?.to_owned();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent worker claim transaction failed: {error}"))?;
    let spawn = load_spawn_tx(&mut tx, company_id, spawn_id)
        .await?
        .ok_or("unknown subagent spawn for this company")?;
    let role = SubagentRole::parse(&spawn.role)?;
    let (dispatch_generation, run_id) = match spawn.state.as_str() {
        "prepared" => {
            let generation = Uuid::new_v4();
            sqlx::query(
                "UPDATE company_os_subagent_spawns
                    SET state = 'dispatching', dispatch_generation = $3,
                        dispatch_started_at = clock_timestamp()
                  WHERE company_id = $1 AND id = $2 AND state = 'prepared'",
            )
            .bind(company_id)
            .bind(spawn_id)
            .bind(generation)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("subagent worker dispatch claim failed: {error}"))?;
            append_spawn_event_tx(
                &mut tx,
                company_id,
                &actor,
                "subagent_spawn_dispatching",
                spawn_id,
                json!({
                    "schema": "company_os.subagent_spawn_dispatch.v1",
                    "spawn_id": spawn_id,
                    "child_task_id": spawn.child_task_id,
                    "dispatch_generation": generation,
                    "worker_entrypoint": "canonical_execute_worker",
                }),
            )
            .await?;
            (generation, Uuid::new_v4())
        }
        "dispatching" => {
            let generation = spawn
                .dispatch_generation
                .ok_or("dispatching subagent spawn has no persisted generation")?;
            (generation, Uuid::new_v4())
        }
        "bound" => (
            spawn
                .dispatch_generation
                .ok_or("bound subagent spawn has no persisted generation")?,
            spawn
                .child_run_id
                .ok_or("bound subagent spawn has no persisted run")?,
        ),
        "failed" => return Err("a failed subagent spawn cannot be dispatched again".to_owned()),
        other => return Err(format!("unsupported subagent spawn state: {other}")),
    };
    tx.commit()
        .await
        .map_err(|error| format!("subagent worker claim commit failed: {error}"))?;
    Ok(SubagentExecutionDispatch {
        company_id,
        spawn_id,
        child_task_id: spawn.child_task_id,
        parent_run_id: spawn.parent_run_id,
        role,
        run_id,
        dispatch_generation,
        actor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("company")
    }

    async fn task(pool: &PgPool, company_id: Uuid, title: &str, display_number: i32) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number)
             VALUES($1,$2,$3) RETURNING id",
        )
        .bind(company_id)
        .bind(title)
        .bind(display_number)
        .fetch_one(pool)
        .await
        .expect("task")
    }

    async fn running_run(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status)
             VALUES($1,$2,'hsm','running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("running run")
    }

    async fn child_worker_run(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        generation: Uuid,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
             VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3))
             RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(generation.to_string())
        .fetch_one(pool)
        .await
        .expect("child run")
    }

    #[test]
    fn spawn_key_is_stable_and_request_specific() {
        let company_id = Uuid::from_u128(1);
        let run_id = Uuid::from_u128(2);
        let first = subagent_spawn_key(company_id, run_id, SubagentRole::Scout, "map the tree");
        let retry = subagent_spawn_key(company_id, run_id, SubagentRole::Scout, "map the tree");
        assert_eq!(first, retry);
        assert!(valid_subagent_spawn_key(&first));
        let other_role =
            subagent_spawn_key(company_id, run_id, SubagentRole::Oracle, "map the tree");
        assert_ne!(first, other_role);
        let other_directive =
            subagent_spawn_key(company_id, run_id, SubagentRole::Scout, "map the moon");
        assert_ne!(first, other_directive);
    }

    #[test]
    fn roles_map_to_lanes_and_parse() {
        assert_eq!(SubagentRole::Worker.worker_lane(), WorkerLane::Full);
        for role in [
            SubagentRole::Scout,
            SubagentRole::Researcher,
            SubagentRole::Reviewer,
            SubagentRole::Oracle,
        ] {
            assert_eq!(role.worker_lane(), WorkerLane::Lite);
        }
        assert_eq!(
            SubagentRole::parse(" Reviewer ").expect("parse"),
            SubagentRole::Reviewer
        );
        assert!(SubagentRole::parse("manager").is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn prepare_creates_child_task_and_is_idempotent(pool: PgPool) {
        let company_id = company(&pool, "subagent-prepare").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;

        let prepared = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Scout,
            "survey the repository layout",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("prepare");
        assert!(prepared.newly_prepared);
        assert_eq!(prepared.spawn_depth, 1);
        assert_eq!(prepared.root_run_id, parent_run);

        let (title, spec, task_parent): (String, String, Option<Uuid>) = sqlx::query_as(
            "SELECT title, specification, parent_task_id FROM tasks
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(prepared.child_task_id)
        .fetch_one(&pool)
        .await
        .expect("child task");
        assert!(title.starts_with("scout subagent:"), "{title}");
        assert!(spec.contains("Delegated directive"), "{spec}");
        assert_eq!(task_parent, Some(parent_task));

        let replay = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Scout,
            "survey the repository layout",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("replay");
        assert!(!replay.newly_prepared);
        assert_eq!(replay.spawn_id, prepared.spawn_id);
        assert_eq!(replay.child_task_id, prepared.child_task_id);

        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='subagent_spawn_prepared'
                AND subject_id=$2",
        )
        .bind(company_id)
        .bind(prepared.spawn_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("events");
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn prepare_refuses_finished_or_foreign_parent(pool: PgPool) {
        let company_id = company(&pool, "subagent-refusals").await;
        let other_company = company(&pool, "subagent-refusals-other").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let finished_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status)
             VALUES($1,$2,'hsm','success') RETURNING id",
        )
        .bind(company_id)
        .bind(parent_task)
        .fetch_one(&pool)
        .await
        .expect("finished run");
        let error = prepare_subagent_spawn(
            &pool,
            company_id,
            finished_run,
            SubagentRole::Scout,
            "anything",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect_err("finished parent must refuse");
        assert!(error.contains("finished parent run"), "{error}");

        let running = running_run(&pool, company_id, parent_task).await;
        let error = prepare_subagent_spawn(
            &pool,
            other_company,
            running,
            SubagentRole::Scout,
            "anything",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect_err("cross-company parent must refuse");
        assert!(error.contains("different company"), "{error}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn lifecycle_binds_exactly_and_settles_on_finished_child(pool: PgPool) {
        let company_id = company(&pool, "subagent-lifecycle").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let prepared = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Worker,
            "implement the widget",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("prepare");

        let generation = Uuid::new_v4();
        // Binding before claim is refused.
        let unclaimed_child =
            child_worker_run(&pool, company_id, prepared.child_task_id, generation).await;
        let error = bind_subagent_run(&pool, company_id, prepared.spawn_id, unclaimed_child, "rt")
            .await
            .expect_err("bind before claim must refuse");
        assert!(error.contains("claimed before run binding"), "{error}");

        let claim = claim_subagent_dispatch(&pool, company_id, prepared.spawn_id, generation, "rt")
            .await
            .expect("claim");
        assert!(claim.claimed);
        let replay =
            claim_subagent_dispatch(&pool, company_id, prepared.spawn_id, generation, "rt")
                .await
                .expect("claim replay");
        assert!(!replay.claimed);
        let error =
            claim_subagent_dispatch(&pool, company_id, prepared.spawn_id, Uuid::new_v4(), "rt")
                .await
                .expect_err("other generation must refuse");
        assert!(error.contains("another dispatch generation"), "{error}");

        // A run on the wrong task is refused.
        let stray_task = task(&pool, company_id, "stray", 999).await;
        let stray_run = child_worker_run(&pool, company_id, stray_task, generation).await;
        let error = bind_subagent_run(&pool, company_id, prepared.spawn_id, stray_run, "rt")
            .await
            .expect_err("wrong task must refuse");
        assert!(error.contains("exact child task"), "{error}");

        // A run with the wrong generation is refused. (Not `running`: the
        // single-canonical-running-run trigger forbids a second live run on
        // the child task, which is itself the invariant we rely on.)
        let wrong_generation_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,finished_at,meta)
             VALUES($1,$2,'hsm','success',now(),jsonb_build_object('dispatch_generation',$3))
             RETURNING id",
        )
        .bind(company_id)
        .bind(prepared.child_task_id)
        .bind(Uuid::new_v4().to_string())
        .fetch_one(&pool)
        .await
        .expect("wrong generation run");
        let error = bind_subagent_run(
            &pool,
            company_id,
            prepared.spawn_id,
            wrong_generation_run,
            "rt",
        )
        .await
        .expect_err("wrong generation must refuse");
        assert!(error.contains("dispatch generation"), "{error}");

        let bound = bind_subagent_run(&pool, company_id, prepared.spawn_id, unclaimed_child, "rt")
            .await
            .expect("bind");
        assert!(bound.bound);
        let rebound =
            bind_subagent_run(&pool, company_id, prepared.spawn_id, unclaimed_child, "rt")
                .await
                .expect("idempotent rebind");
        assert!(!rebound.bound);

        // Settlement refuses while the child is live.
        let error = settle_subagent_spawn(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect_err("live child must refuse settlement");
        assert!(error.contains("finished child run"), "{error}");

        sqlx::query("UPDATE agent_runs SET status='success', finished_at=now() WHERE id=$1")
            .bind(unclaimed_child)
            .execute(&pool)
            .await
            .expect("finish child");
        let settlement = settle_subagent_spawn(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect("settle");
        assert!(settlement.settled);
        assert_eq!(settlement.child_status, "success");
        let replay = settle_subagent_spawn(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect("settle replay");
        assert!(!replay.settled);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn tree_spend_budget_blocks_new_spawns(pool: PgPool) {
        let company_id = company(&pool, "subagent-tree-spend").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let capped = SubagentSpawnLimits {
            // 2.5 USD ceiling.
            max_tree_spend_micros: Some(2_500_000),
            ..SubagentSpawnLimits::default()
        };

        // Under the ceiling: 1 USD spent on the root task.
        sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,kind,amount,unit)
             VALUES($1,$2,'llm',1.0,'usd')",
        )
        .bind(company_id)
        .bind(parent_task)
        .execute(&pool)
        .await
        .expect("root spend");
        let first = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Scout,
            "under the ceiling",
            "operator",
            None,
            &capped,
        )
        .await
        .expect("spawn under the spend ceiling");

        // A child task's spend counts toward the same tree ceiling.
        sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,kind,amount,unit)
             VALUES($1,$2,'llm',2.0,'usd')",
        )
        .bind(company_id)
        .bind(first.child_task_id)
        .execute(&pool)
        .await
        .expect("child spend");
        let error = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Oracle,
            "over the ceiling",
            "operator",
            None,
            &capped,
        )
        .await
        .expect_err("tree spend ceiling must refuse");
        assert!(error.contains("tree spend budget exhausted"), "{error}");

        // No ceiling: the same tree still spawns.
        let uncapped = SubagentSpawnLimits::default();
        prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Oracle,
            "over the ceiling",
            "operator",
            None,
            &uncapped,
        )
        .await
        .expect("uncapped tree spawns");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn worker_claim_recovers_exact_identity_across_states(pool: PgPool) {
        let company_id = company(&pool, "subagent-worker-claim").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let prepared = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Scout,
            "survey",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("prepare");

        // prepared -> claims fresh identity and transitions to dispatching.
        let first = claim_subagent_execution_for_worker(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect("first claim");
        assert_eq!(first.child_task_id, prepared.child_task_id);
        assert!(!first.dispatch_generation.is_nil());

        // dispatching -> recovery re-entry reuses the persisted generation but
        // a fresh candidate run (none was persisted).
        let retry = claim_subagent_execution_for_worker(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect("retry claim");
        assert_eq!(retry.dispatch_generation, first.dispatch_generation);
        assert_ne!(retry.run_id, first.run_id);

        // bound -> returns the exact persisted identity.
        let child_run = child_worker_run(
            &pool,
            company_id,
            prepared.child_task_id,
            first.dispatch_generation,
        )
        .await;
        bind_subagent_run(&pool, company_id, prepared.spawn_id, child_run, "rt")
            .await
            .expect("bind");
        let resumed =
            claim_subagent_execution_for_worker(&pool, company_id, prepared.spawn_id, "rt")
                .await
                .expect("bound claim");
        assert_eq!(resumed.run_id, child_run);
        assert_eq!(resumed.dispatch_generation, first.dispatch_generation);

        // failed -> refuses re-dispatch.
        let second = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Oracle,
            "challenge",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("second prepare");
        claim_subagent_execution_for_worker(&pool, company_id, second.spawn_id, "rt")
            .await
            .expect("claim second");
        fail_subagent_dispatch(
            &pool,
            company_id,
            second.spawn_id,
            "worker_never_started",
            "rt",
        )
        .await
        .expect("fail second");
        let error = claim_subagent_execution_for_worker(&pool, company_id, second.spawn_id, "rt")
            .await
            .expect_err("failed spawn cannot re-dispatch");
        assert!(error.contains("cannot be dispatched again"), "{error}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn depth_and_tree_budget_are_enforced(pool: PgPool) {
        let company_id = company(&pool, "subagent-budget").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let limits = SubagentSpawnLimits {
            max_depth: 2,
            max_tree_spawns: 3,
            max_tree_spend_micros: None,
        };

        // Depth 1 spawn, bound so a grandchild can resolve its lineage.
        let first = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Scout,
            "level one",
            "operator",
            None,
            &limits,
        )
        .await
        .expect("first spawn");
        let generation = Uuid::new_v4();
        claim_subagent_dispatch(&pool, company_id, first.spawn_id, generation, "rt")
            .await
            .expect("claim first");
        let child_run = child_worker_run(&pool, company_id, first.child_task_id, generation).await;
        bind_subagent_run(&pool, company_id, first.spawn_id, child_run, "rt")
            .await
            .expect("bind first");

        // Depth 2 spawn from the child inherits the root.
        let second = prepare_subagent_spawn(
            &pool,
            company_id,
            child_run,
            SubagentRole::Researcher,
            "level two",
            "operator",
            None,
            &limits,
        )
        .await
        .expect("second spawn");
        assert_eq!(second.spawn_depth, 2);
        assert_eq!(second.root_run_id, parent_run);

        // Depth 3 exceeds max_depth: bind the second child, then spawn from it.
        let second_generation = Uuid::new_v4();
        claim_subagent_dispatch(&pool, company_id, second.spawn_id, second_generation, "rt")
            .await
            .expect("claim second");
        let grandchild_run =
            child_worker_run(&pool, company_id, second.child_task_id, second_generation).await;
        bind_subagent_run(&pool, company_id, second.spawn_id, grandchild_run, "rt")
            .await
            .expect("bind second");
        let error = prepare_subagent_spawn(
            &pool,
            company_id,
            grandchild_run,
            SubagentRole::Oracle,
            "level three",
            "operator",
            None,
            &limits,
        )
        .await
        .expect_err("depth cap must refuse");
        assert!(error.contains("exceeds the maximum"), "{error}");

        // Tree budget: two spawns exist; a third fits, a fourth is refused.
        let third = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Reviewer,
            "third slot",
            "operator",
            None,
            &limits,
        )
        .await
        .expect("third spawn");
        assert_eq!(third.spawn_depth, 1);
        let error = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Oracle,
            "fourth slot",
            "operator",
            None,
            &limits,
        )
        .await
        .expect_err("tree budget must refuse");
        assert!(error.contains("budget exhausted"), "{error}");

        // A failed dispatch releases its slot.
        let third_generation = Uuid::new_v4();
        claim_subagent_dispatch(&pool, company_id, third.spawn_id, third_generation, "rt")
            .await
            .expect("claim third");
        let failed = fail_subagent_dispatch(
            &pool,
            company_id,
            third.spawn_id,
            "worker_never_started",
            "rt",
        )
        .await
        .expect("fail third");
        assert!(failed);
        let refill = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Oracle,
            "fourth slot",
            "operator",
            None,
            &limits,
        )
        .await
        .expect("slot released by failure");
        assert!(refill.newly_prepared);

        // The failed spawn cannot bind afterwards.
        let stray =
            child_worker_run(&pool, company_id, third.child_task_id, third_generation).await;
        let error = bind_subagent_run(&pool, company_id, third.spawn_id, stray, "rt")
            .await
            .expect_err("failed spawn cannot bind");
        assert!(error.contains("failed subagent spawn"), "{error}");
    }
}
