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

use serde::Deserialize;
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

    /// Whether this role's close block may declare mutating authority — the
    /// same split as the worker lane, restated on the close contract so a
    /// read-only child that *claims* mutation is a checkable violation.
    pub const fn may_declare_mutation(self) -> bool {
        matches!(self.worker_lane(), WorkerLane::Full)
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
    /// Children of one run tree that may be in flight at once (`prepared`,
    /// `dispatching`, or `bound`). The cumulative cap bounds how many children
    /// a tree ever spawns; this one paces them, so a parent cannot fan out its
    /// whole budget in one burst.
    pub max_concurrent_children: i64,
}

impl Default for SubagentSpawnLimits {
    fn default() -> Self {
        Self {
            max_depth: 3,
            max_tree_spawns: 16,
            max_tree_spend_micros: None,
            max_concurrent_children: 4,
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
            max_concurrent_children: read(
                "HSM_SUBAGENT_MAX_CONCURRENT",
                defaults.max_concurrent_children,
            ),
        }
    }
}

/// Fewest words a delegated directive may carry. Below this the work is a
/// lookup the parent should run inline, not a child run with its own model
/// calls, workspace, and grant.
pub const MIN_DIRECTIVE_WORDS: usize = 12;

/// The sections every delegated directive must name, each accepted under any
/// of its labels at the start of a line (`Scope:`, `**Done when:**`,
/// `## Do not`, `- Files: ...`).
const DIRECTIVE_SECTIONS: [(&str, &[&str]); 3] = [
    ("Scope", &["scope", "files", "look at"]),
    ("Done when", &["done when", "done", "deliverable"]),
    ("Do not", &["do not", "don't", "avoid", "out of scope"]),
];

/// Why a delegation directive was refused before any ledger work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectiveRefusal {
    /// Too small to be worth a child run.
    Trivial { words: usize },
    /// One or more required sections are absent.
    Unstructured { missing: Vec<&'static str> },
}

impl DirectiveRefusal {
    /// Stable reason code for the refusal receipt.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Trivial { .. } => "subagent_directive_trivial",
            Self::Unstructured { .. } => "subagent_directive_unstructured",
        }
    }
}

impl std::fmt::Display for DirectiveRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Trivial { words } => write!(
                f,
                "subagent directive is too small to delegate ({words} words, minimum \
                 {MIN_DIRECTIVE_WORDS}); run it inline instead of spawning a child"
            ),
            Self::Unstructured { missing } => write!(
                f,
                "subagent directive is missing required section(s): {}. Every directive \
                 names `Scope:` (the files or area to look at), `Done when:` (the exact \
                 deliverable), and `Do not:` (what is out of bounds)",
                missing.join(", ")
            ),
        }
    }
}

fn line_has_section_label(line: &str, labels: &[&str]) -> bool {
    let trimmed = line.trim_start();
    let is_heading = trimmed.starts_with('#');
    let rest = trimmed
        .trim_start_matches(|c: char| c == '#' || c == '-' || c == '*' || c == '>' || c == '(')
        .trim_start()
        .to_ascii_lowercase();
    labels.iter().any(|label| {
        rest.strip_prefix(label).is_some_and(|after| {
            let after = after.trim_start_matches('*').trim_start();
            after.starts_with(':') || (is_heading && after.is_empty())
        })
    })
}

/// Admission check for a delegation directive at the governed spawn
/// boundary: refuse trivial work outright, then require the three sections
/// that make a brief executable by a child that cannot see the parent's
/// conversation. The directive text itself is unchanged, so the spawn key and
/// approval digest stay exactly as before.
pub fn validate_delegation_directive(directive: &str) -> Result<(), DirectiveRefusal> {
    let words = directive.split_whitespace().count();
    if words < MIN_DIRECTIVE_WORDS {
        return Err(DirectiveRefusal::Trivial { words });
    }
    let missing: Vec<&'static str> = DIRECTIVE_SECTIONS
        .iter()
        .filter(|(_, labels)| {
            !directive
                .lines()
                .any(|line| line_has_section_label(line, labels))
        })
        .map(|(name, _)| *name)
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(DirectiveRefusal::Unstructured { missing })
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

fn directive_digest(directive: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(directive.trim().as_bytes()))
}

/// Exact immutable context that a HITL override must authorize for a
/// governed child spawn.  The directive itself is never copied into approval
/// metadata; its digest, role, parent, and idempotency key bind the decision.
pub fn subagent_approval_context(
    company_id: Uuid,
    parent_run_id: Uuid,
    role: SubagentRole,
    directive: &str,
    spawn_key: &str,
) -> Value {
    json!({
        "schema": "hsm.company_os.subagent_approval.v1",
        "company_id": company_id,
        "parent_run_id": parent_run_id,
        "role": role.as_str(),
        "directive_digest": directive_digest(directive),
        "spawn_key": spawn_key,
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
    pub approval_event_id: Option<Uuid>,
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

/// What settlement concluded about the child's close block.
///
/// Absence is recorded, never fatal: children that predate the close
/// contract still settle, but the ledger says the close was missing instead
/// of silently omitting the fact. A close whose declared authority exceeds
/// the role raises the shared escalation envelope.
#[derive(Debug, Clone)]
pub(crate) struct SubagentCloseReview {
    close: Option<company_os_core::subagent_close::SubagentClose>,
    missing: bool,
    rejection: Option<String>,
    violation: Option<&'static str>,
    escalation: Option<Value>,
}

impl SubagentCloseReview {
    fn ledger_fields(&self, payload: &mut Value) {
        payload["close"] = self
            .close
            .as_ref()
            .and_then(|close| serde_json::to_value(close).ok())
            .unwrap_or(Value::Null);
        payload["close_missing"] = json!(self.missing);
        payload["close_rejection"] = json!(self.rejection);
        payload["close_violation"] = json!(self.violation);
        payload["escalation"] = self.escalation.clone().unwrap_or(Value::Null);
    }
}

/// Reviews the child's declared close against the role's authority.
///
/// An unparseable role fails closed to no-mutation: a role the ledger cannot
/// name has no business having exercised write authority.
pub(crate) fn review_subagent_close(
    spawn_id: Uuid,
    role: &str,
    payload: Option<&Value>,
) -> SubagentCloseReview {
    use company_os_core::escalation::{
        EscalationEnvelope, EscalationReason, EscalationScope, EscalationSource, RequestedAuthority,
    };
    use company_os_core::subagent_close::SubagentClose;

    let Some(payload) = payload else {
        return SubagentCloseReview {
            close: None,
            missing: true,
            rejection: None,
            violation: None,
            escalation: None,
        };
    };
    let close = match SubagentClose::parse(payload) {
        Ok(close) => close,
        Err(rejection) => {
            return SubagentCloseReview {
                close: None,
                missing: false,
                rejection: Some(rejection.to_string()),
                violation: None,
                escalation: None,
            };
        }
    };
    let role_may_mutate = SubagentRole::parse(role)
        .map(SubagentRole::may_declare_mutation)
        .unwrap_or(false);
    let violation = close.violation(role_may_mutate);
    let escalation = violation.and_then(|_| {
        EscalationEnvelope::new(
            EscalationSource::SubagentSettlement,
            EscalationScope::Lane,
            "subagent_settlement",
            EscalationReason::CloseContractViolation,
            None,
            None,
            &format!("spawn:{spawn_id}"),
            RequestedAuthority::Advise,
        )
        .ok()
        .map(|envelope| envelope.to_json())
    });
    SubagentCloseReview {
        close: Some(close),
        missing: false,
        rejection: None,
        violation: violation.map(|violation| violation.slug()),
        escalation,
    }
}

#[derive(Debug, Deserialize)]
struct ChildGrantIssuanceReceipt {
    schema: String,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    parent_run_id: Uuid,
    root_run_id: Uuid,
    spawn_id: Uuid,
    subagent_role: String,
    model: String,
    mcp_tools: Vec<String>,
    budget_monthly_cents: Option<i32>,
    settlement: String,
}

#[derive(Debug)]
struct ChildGrantSettlementSnapshot {
    receipt_id: Uuid,
    parent_run_id: Uuid,
    root_run_id: Uuid,
    spawn_id: Uuid,
    child_task_id: Uuid,
    child_run_id: Uuid,
    role: String,
    model: String,
    budget_monthly_cents: Option<i32>,
    tools: Vec<String>,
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
    approval_event_id: Option<Uuid>,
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
                role, spawn_key, approval_event_id, directive, child_task_id, child_run_id,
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

async fn validate_subagent_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_run_id: Uuid,
    role: SubagentRole,
    directive: &str,
    spawn_key: &str,
    actor: &str,
    approval_event_id: Option<Uuid>,
    approval_required: bool,
) -> Result<Option<Uuid>, String> {
    let Some(approval_event_id) = approval_event_id else {
        return if approval_required {
            Err("subagent delegation requires an immutable approval_event_id".to_owned())
        } else {
            Ok(None)
        };
    };
    let event: Option<(String, String, String, String, SqlxJson<Value>, bool)> = sqlx::query_as(
        r#"SELECT user_ref,action_kind,os_decision,human_override,context,
                  ((signing_key_id IS NOT NULL AND signature_base64 IS NOT NULL)
                    OR (webauthn_ceremony_id IS NOT NULL AND webauthn_response IS NOT NULL))
             FROM hitl_override_events
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(approval_event_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("subagent approval lookup failed: {error}"))?;
    let Some((approved_by, action_kind, os_decision, human_override, context, signed)) = event
    else {
        return Err("subagent approval event does not exist for this company".to_owned());
    };
    if approved_by != actor {
        return Err("subagent approval belongs to a different authenticated actor".to_owned());
    }
    if action_kind != "agent_spawn" || os_decision != "pause" || human_override != "confirmed" {
        return Err("subagent approval event is not a confirmed agent_spawn decision".to_owned());
    }
    let expected = subagent_approval_context(company_id, parent_run_id, role, directive, spawn_key);
    if context.0 != expected {
        return Err(
            "subagent approval event does not match the exact delegation request".to_owned(),
        );
    }
    let require_signature = super::work_package_governance::policy_setting_named_tx(
        tx,
        company_id,
        "require_signed_hitl_overrides",
        "HSM_COMPANY_REQUIRE_SIGNED_HITL_OVERRIDES",
        false,
    )
    .await
    .map_err(|error| format!("subagent signed-approval policy lookup failed: {error}"))?;
    if require_signature.effective && !signed {
        return Err(
            "subagent approval must be signed or WebAuthn-backed for this company".to_owned(),
        );
    }
    Ok(Some(approval_event_id))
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

async fn load_child_grant_settlement_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    spawn: &SpawnRow,
    child_run_id: Uuid,
) -> Result<ChildGrantSettlementSnapshot, String> {
    let receipt: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id,payload FROM governance_events
            WHERE company_id=$1 AND action='run_capability_grant_issued'
              AND subject_type='agent_run' AND subject_id=$2
            ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(child_run_id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("subagent child grant receipt lookup failed: {error}"))?;
    let Some((receipt_id, SqlxJson(payload))) = receipt else {
        return Err(
            "subagent settlement requires a child run_capability_grant_issued receipt".to_owned(),
        );
    };
    if !payload
        .as_object()
        .is_some_and(|object| object.contains_key("budget_monthly_cents"))
    {
        return Err(
            "subagent child grant issuance receipt is malformed: missing budget_monthly_cents"
                .to_owned(),
        );
    }
    let receipt: ChildGrantIssuanceReceipt = serde_json::from_value(payload)
        .map_err(|error| format!("subagent child grant issuance receipt is malformed: {error}"))?;
    if receipt.schema != "hsm.company_os.run_capability_grant_issued.v1" {
        return Err("subagent child grant issuance receipt has an unsupported schema".to_owned());
    }
    if receipt.company_id != company_id
        || receipt.run_id != child_run_id
        || receipt.task_id != spawn.child_task_id
        || receipt.parent_run_id != spawn.parent_run_id
        || receipt.root_run_id != spawn.root_run_id
        || receipt.spawn_id != spawn.id
        || receipt.subagent_role != spawn.role
    {
        return Err(
            "subagent child grant issuance receipt does not match the bound spawn lineage"
                .to_owned(),
        );
    }
    if receipt.model.trim().is_empty() {
        return Err("subagent child grant issuance receipt has an empty model".to_owned());
    }
    if receipt.mcp_tools.iter().any(|tool| tool.trim().is_empty()) {
        return Err("subagent child grant issuance receipt contains an invalid tool".to_owned());
    }
    if receipt.settlement != "pending" {
        return Err("subagent child grant issuance receipt is not awaiting settlement".to_owned());
    }
    Ok(ChildGrantSettlementSnapshot {
        receipt_id,
        parent_run_id: receipt.parent_run_id,
        root_run_id: receipt.root_run_id,
        spawn_id: receipt.spawn_id,
        child_task_id: receipt.task_id,
        child_run_id: receipt.run_id,
        role: receipt.subagent_role,
        model: receipt.model,
        budget_monthly_cents: receipt.budget_monthly_cents,
        tools: receipt.mcp_tools,
    })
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
        "{charter}\n\n## Delegated directive\n\n{directive}\n\n## Close block\n\n\
         {close}\n\n## Provenance\n\n\
         Delegated by run `{parent_run_id}` (task `{parent_task_id}`) as a \
         `{role}` subagent. Worker lane: `{lane}`.",
        charter = role.charter(),
        close = company_os_core::subagent_close::CLOSE_BLOCK_INSTRUCTIONS,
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
    prepare_subagent_spawn_with_approval(
        pool,
        company_id,
        parent_run_id,
        role,
        directive,
        actor,
        spawn_key,
        None,
        false,
        limits,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn prepare_subagent_spawn_with_approval(
    pool: &PgPool,
    company_id: Uuid,
    parent_run_id: Uuid,
    role: SubagentRole,
    directive: &str,
    actor: &str,
    spawn_key: Option<&str>,
    approval_event_id: Option<Uuid>,
    approval_required: bool,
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
                role, spawn_key, approval_event_id, directive, child_task_id, child_run_id,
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
            || existing.approval_event_id != approval_event_id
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
            approval_event_id: existing.approval_event_id,
            newly_prepared: false,
        });
    }

    // Canonically admitted run trees charge both the spawn count and the
    // observed depth through the sealed root run's one durable budget owner.
    // Legacy fixture/import rows that predate guardrail sealing retain their
    // existing compatibility limits during rollout.
    let root_has_sealed_budget: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2)",
    )
    .bind(company_id)
    .bind(root_run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent sealed budget lookup failed: {error}"))?;
    if root_has_sealed_budget {
        company_os_core::guardrail_contract::charge_run_budget_tx(
            &mut tx,
            company_os_core::guardrail_contract::RunBudgetCharge::new(
                company_id,
                root_run_id,
                format!("subagent:{spawn_key}:count"),
                company_os_core::guardrail_contract::BudgetDimension::Subagents,
                1,
                "subagent_delegation",
            ),
        )
        .await
        .map_err(|error| format!("subagent run budget refused spawn: {error}"))?;
        company_os_core::guardrail_contract::charge_run_budget_tx(
            &mut tx,
            company_os_core::guardrail_contract::RunBudgetCharge::new(
                company_id,
                root_run_id,
                format!("subagent:{spawn_key}:depth"),
                company_os_core::guardrail_contract::BudgetDimension::RecursionDepth,
                u64::try_from(spawn_depth)
                    .map_err(|_| "subagent spawn depth is invalid".to_owned())?,
                "subagent_delegation",
            ),
        )
        .await
        .map_err(|error| format!("subagent recursion budget refused spawn: {error}"))?;
    }

    let approval_event_id = validate_subagent_approval_tx(
        &mut tx,
        company_id,
        parent_run_id,
        role,
        directive,
        &spawn_key,
        actor,
        approval_event_id,
        approval_required,
    )
    .await?;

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
    let in_flight: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_os_subagent_spawns
          WHERE company_id = $1 AND root_run_id = $2
            AND state IN ('prepared', 'dispatching', 'bound')",
    )
    .bind(company_id)
    .bind(root_run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent in-flight count failed: {error}"))?;
    if in_flight >= limits.max_concurrent_children {
        return Err(format!(
            "subagent concurrency cap reached: run tree {root_run_id} already has \
             {in_flight} of {} children in flight; wait for one to finish (its \
             completion arrives as a nudge) before delegating more",
            limits.max_concurrent_children
        ));
    }
    // The tree spend ceiling counts every task in the tree — the root run's
    // task and every child task ever spawned under the root, failed dispatches
    // included, because their spend was incurred regardless of slot release.
    // An operator-set ceiling on the tree (company_os_run_tree_budgets) takes
    // precedence over the deployment default; the runtime enforces the same
    // row at every provider call, so spawn-prepare and runtime agree.
    let tree_ceiling =
        company_os_core::guardrail_contract::run_tree_ceiling_tx(&mut tx, company_id, root_run_id)
            .await
            .map_err(|error| format!("subagent tree ceiling lookup failed: {error}"))?
            .or(limits.max_tree_spend_micros);
    if let Some(max_tree_spend_micros) = tree_ceiling {
        let spent_micros = company_os_core::guardrail_contract::tree_spend_micros_tx(
            &mut tx,
            company_id,
            root_run_id,
        )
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
    super::human_preferences::inherit_task_subject_tx(
        &mut tx,
        company_id,
        child_task_id,
        parent_task_id,
    )
    .await
    .map_err(|error| format!("subagent human subject inheritance failed: {error}"))?;

    // Prompt-prefix contract: the child runs under the parent's byte-exact
    // prefix (charter travels in the task specification), so it is hot and
    // the parent's provider cache serves it. Recorded as spawn identity.
    let parent_prefix = super::prompt_prefix::PromptPrefix::agent_chat();
    let child_prefix = super::prompt_prefix::child_prompt_prefix();
    let prompt_prefix_digest = child_prefix.digest();
    let prompt_prefix_mode = child_prefix.mode_relative_to(&parent_prefix);
    let spawn_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_subagent_spawns (
             company_id, parent_run_id, parent_task_id, root_run_id,
             spawn_depth, role, directive, spawn_key, actor, child_task_id,
             approval_event_id, prompt_prefix_digest, prompt_prefix_mode
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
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
    .bind(approval_event_id)
    .bind(&prompt_prefix_digest)
    .bind(prompt_prefix_mode.as_str())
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
            "approval_event_id": approval_event_id,
            "prompt_prefix_digest": prompt_prefix_digest,
            "prompt_prefix_mode": prompt_prefix_mode.as_str(),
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
        approval_event_id,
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
            // A cancel that walked this tree while the spawn was mid-dispatch
            // could not see the child; the child inherits it in this binding
            // transaction and its lease heartbeat delivers it.
            super::run_cancellation::inherit_parent_cancel_tx(
                tx,
                company_id,
                spawn.parent_run_id,
                child_run_id,
            )
            .await
            .map_err(|error| format!("subagent parent cancel inheritance failed: {error}"))?;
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
    let snapshot =
        load_child_grant_settlement_snapshot_tx(&mut tx, company_id, &spawn, child_run_id).await?;
    // The child's close block, if it declared one: the last `subagent_close`
    // run event the child appended. The declaration is reviewed against the
    // role's authority before it enters the terminal receipt.
    let close_payload: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT payload FROM run_execution_events
           WHERE run_id=$1 AND company_id=$2 AND event_type='subagent_close'
           ORDER BY event_seq DESC LIMIT 1"#,
    )
    .bind(child_run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent close lookup failed: {error}"))?;
    let close_review = review_subagent_close(
        spawn_id,
        &spawn.role,
        close_payload.as_ref().map(|payload| &payload.0),
    );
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
    let mut terminal_payload = json!({
        "schema": "company_os.subagent_spawn_terminal.v1",
        "grant_receipt_id": snapshot.receipt_id,
        "approval_event_id": spawn.approval_event_id,
        "parent_run_id": snapshot.parent_run_id,
        "root_run_id": snapshot.root_run_id,
        "spawn_id": snapshot.spawn_id,
        "child_task_id": snapshot.child_task_id,
        "child_run_id": snapshot.child_run_id,
        "role": snapshot.role,
        "model": snapshot.model,
        "budget": {"monthly_cents": snapshot.budget_monthly_cents},
        "tools": snapshot.tools,
        "settlement": {"state": "terminal", "status": status},
        "status": status,
        "child_status": status,
    });
    close_review.ledger_fields(&mut terminal_payload);
    append_spawn_event_tx(
        &mut tx,
        company_id,
        actor,
        "subagent_spawn_terminal",
        spawn_id,
        terminal_payload,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| format!("subagent settlement commit failed: {error}"))?;
    // Lessons outlive the child only through governed memory: they enter as
    // review candidates (model-generated claims never self-publish), and a
    // close that violated its role's authority contributes none. Best effort,
    // after the durable settlement, like the nudge below.
    let lessons_offered =
        offer_subagent_lessons(pool, company_id, &snapshot, &close_review, actor).await;
    // Push the completion to the parent instead of leaving it to poll: the
    // child's terminal status becomes a durable nudge on the parent task —
    // injected mid-run if the parent is live, waiting at dispatch otherwise.
    // Best effort: settlement is already durable, so a failed notification
    // is logged, never unwound.
    let notice = settlement_notice(&snapshot, spawn_id, &status, &close_review, lessons_offered);
    if let Err(error) = super::run_steer::send_nudge(
        pool,
        company_id,
        spawn.parent_task_id,
        "subagent-settlement",
        super::run_steer::NudgeAuthority::System,
        &notice,
    )
    .await
    {
        tracing::warn!(target: "hsm_worker_receipts", %error, %spawn_id, "parent completion nudge failed");
    }
    Ok(SubagentSettlement {
        settled: true,
        child_status: status,
    })
}

/// The parent-facing completion notice: what the child did (from its close),
/// and the instruction that makes attribution part of the parent's answer.
fn settlement_notice(
    snapshot: &ChildGrantSettlementSnapshot,
    spawn_id: Uuid,
    status: &str,
    close_review: &SubagentCloseReview,
    lessons_offered: usize,
) -> String {
    let outcome = match (&close_review.close, &close_review.rejection) {
        (Some(close), _) => format!("Completed: {}", close.completed),
        (None, Some(rejection)) => format!("Its close block was rejected: {rejection}"),
        (None, None) => "It returned no close block.".to_owned(),
    };
    let lessons = if lessons_offered == 0 {
        String::new()
    } else {
        format!(" {lessons_offered} lesson(s) were offered to company memory for review.")
    };
    format!(
        "subagent `{role}` (spawn {spawn_id}, child run {child_run}) on task {child_task} \
         finished: {status}. {outcome}{lessons} List this subagent (role and child run id) \
         among the contributors in your final response.",
        role = snapshot.role,
        child_run = snapshot.child_run_id,
        child_task = snapshot.child_task_id,
    )
}

/// Offers a settled child's declared lessons to governed memory as one
/// review candidate. Returns how many lessons were offered.
async fn offer_subagent_lessons(
    pool: &PgPool,
    company_id: Uuid,
    snapshot: &ChildGrantSettlementSnapshot,
    close_review: &SubagentCloseReview,
    actor: &str,
) -> usize {
    let Some(close) = close_review.close.as_ref() else {
        return 0;
    };
    if close.lessons.is_empty() || close_review.violation.is_some() {
        return 0;
    }
    let mut request = super::memory_arbitrator::MemoryWriteRequest::subagent_lessons(
        company_id,
        snapshot.child_task_id,
        &snapshot.role,
        &close.lessons,
        actor,
    );
    request.provenance.run_id = Some(snapshot.child_run_id);
    match super::memory_arbitrator::write_memory_disposition(pool, request).await {
        Ok(_) => close.lessons.len(),
        Err(error) => {
            tracing::warn!(
                target: "hsm_worker_receipts",
                %error,
                spawn_id = %snapshot.spawn_id,
                "subagent lessons could not be offered to memory"
            );
            0
        }
    }
}

/// Records a delegated child's close block as its `subagent_close` run event,
/// which settlement reviews. Called with the child's full final reply before
/// its terminal settlement; a reply without a close records nothing, and
/// settlement then reports the close as missing. Best effort: a failed append
/// is logged and settlement still runs.
pub(crate) async fn record_subagent_close(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    reply: &str,
) -> bool {
    let Some(payload) = company_os_core::subagent_close::extract_close_block(reply) else {
        return false;
    };
    let body = super::run_execution_events::AppendRunEventBody {
        event_type: "subagent_close".into(),
        phase: Some("completed".into()),
        lane: Some("subagent_close".into()),
        backend: Some("company_os".into()),
        model: None,
        tool_name: None,
        duration_ms: None,
        error_code: None,
        fallback_reason: None,
        payload: Some(payload),
    };
    match super::run_execution_events::append(pool, run_id, company_id, Some(task_id), &body).await
    {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(
                target: "hsm_worker_receipts",
                %error,
                %run_id,
                "subagent close block could not be recorded; settlement will report it missing"
            );
            false
        }
    }
}

/// Every child a run delegated, for the parent's terminal receipt: the
/// ledger-side half of attribution (the prose half is the settlement notice
/// asking the parent to name its contributors).
pub(crate) async fn subagent_contributors_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_run_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<(Uuid, String, Uuid, Option<Uuid>, String, Option<String>)> = sqlx::query_as(
        r#"SELECT spawn.id, spawn.role, spawn.child_task_id, spawn.child_run_id,
                  spawn.state, child.status
             FROM company_os_subagent_spawns spawn
             LEFT JOIN agent_runs_stored child
               ON child.company_id = spawn.company_id AND child.id = spawn.child_run_id
            WHERE spawn.company_id = $1 AND spawn.parent_run_id = $2
            ORDER BY spawn.created_at, spawn.id"#,
    )
    .bind(company_id)
    .bind(parent_run_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(spawn_id, role, child_task_id, child_run_id, state, child_status)| {
                json!({
                    "spawn_id": spawn_id,
                    "role": role,
                    "child_task_id": child_task_id,
                    "child_run_id": child_run_id,
                    "spawn_state": state,
                    "child_status": child_status,
                })
            },
        )
        .collect())
}

/// Recover terminal child runs whose owner lost its lease after the child run
/// committed but before the spawn projection reached `terminal`.
/// One refused settlement must not prevent unrelated children from settling.
pub async fn reconcile_terminal_bound_subagent_spawns(
    pool: &PgPool,
    limit: i64,
) -> Result<u64, String> {
    let candidates: Vec<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT spawn.company_id, spawn.id
           FROM company_os_subagent_spawns spawn
           JOIN agent_runs_stored child
             ON child.company_id=spawn.company_id AND child.id=spawn.child_run_id
           WHERE spawn.state='bound'
             AND child.status IN ('waiting','success','error','cancelled')
           -- Give unseen or newly repaired children the bounded batch slots
           -- before failures for which we already have unchanged evidence.
           ORDER BY EXISTS (
             SELECT 1 FROM governance_events refusal
              WHERE refusal.company_id=spawn.company_id
                AND refusal.action='subagent_settlement_refused'
                AND refusal.subject_type='subagent_spawn'
                AND refusal.subject_id=spawn.id::text
                AND refusal.payload->>'grant_receipt_id' IS NOT DISTINCT FROM (
                  SELECT grant_event.id::text FROM governance_events grant_event
                   WHERE grant_event.company_id=spawn.company_id
                     AND grant_event.action='run_capability_grant_issued'
                     AND grant_event.subject_type='agent_run'
                     AND grant_event.subject_id=child.id::text
                   ORDER BY grant_event.created_at DESC,grant_event.id DESC LIMIT 1
                )
           ) ASC, child.finished_at ASC NULLS LAST, spawn.bound_at ASC, spawn.id ASC
           LIMIT $1"#,
    )
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await
    .map_err(|error| format!("subagent settlement reconciliation scan failed: {error}"))?;

    let mut reconciled = 0_u64;
    for (company_id, spawn_id) in candidates {
        match settle_subagent_spawn(pool, company_id, spawn_id, "subagent_settlement_reconciler")
            .await
        {
            Ok(settlement) => reconciled += u64::from(settlement.settled),
            Err(error) => {
                // The failed settlement transaction has rolled back. Record
                // the refusal separately, without granting authority or
                // claiming this child settled. Repeated ticks stay quiet
                // once the same failure has durable evidence.
                match record_settlement_refusal(pool, company_id, spawn_id, &error).await {
                    Ok(true) => tracing::warn!(
                        target: "hsm_company_automation", %company_id, %spawn_id, %error,
                        "subagent settlement refused; continuing reconciliation"
                    ),
                    Ok(false) => {}
                    Err(receipt_error) => tracing::warn!(
                        target: "hsm_company_automation", %company_id, %spawn_id,
                        %error, %receipt_error,
                        "subagent settlement refusal receipt failed; continuing reconciliation"
                    ),
                }
            }
        }
    }
    Ok(reconciled)
}

async fn record_settlement_refusal(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    error: &str,
) -> Result<bool, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent refusal transaction failed: {error}"))?;
    // Serialize receipt deduplication with other reconcilers and settlement.
    let spawn = load_spawn_tx(&mut tx, company_id, spawn_id)
        .await?
        .ok_or("unknown subagent spawn for settlement refusal")?;
    if spawn.state != "bound" {
        return Ok(false);
    }
    let grant_receipt_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM governance_events
          WHERE company_id=$1 AND action='run_capability_grant_issued'
            AND subject_type='agent_run' AND subject_id=$2
          ORDER BY created_at DESC,id DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(spawn.child_run_id.map(|id| id.to_string()))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent refusal grant lookup failed: {error}"))?;
    let payload = SqlxJson(json!({
        "schema": "company_os.subagent_settlement_refused.v1",
        "reason_code": "subagent_settlement_failed",
        "spawn_id": spawn_id,
        "child_task_id": spawn.child_task_id,
        "child_run_id": spawn.child_run_id,
        "grant_receipt_id": grant_receipt_id,
        "message": error,
    }));
    let inserted = sqlx::query(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           SELECT $1,'subagent_settlement_reconciler','subagent_settlement_refused',
                  'subagent_spawn',$2,$3,'warning','system'
           WHERE NOT EXISTS (
             SELECT 1 FROM governance_events
              WHERE company_id=$1 AND action='subagent_settlement_refused'
                AND subject_type='subagent_spawn' AND subject_id=$2 AND payload=$3
           )"#,
    )
    .bind(company_id)
    .bind(spawn_id.to_string())
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("subagent settlement refusal receipt failed: {error}"))?
    .rows_affected();
    tx.commit()
        .await
        .map_err(|error| format!("subagent settlement refusal commit failed: {error}"))?;
    Ok(inserted > 0)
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
    pub(crate) root_run_id: Uuid,
    pub(crate) role: SubagentRole,
    /// Candidate run identity for the canonical admission insert.
    pub(crate) run_id: Uuid,
    pub(crate) dispatch_generation: Uuid,
    pub(crate) actor: String,
    /// Exact package snapshot inherited from the parent run, when the parent
    /// was admitted with a company-wide package. A child must not silently
    /// switch to a newer rollout while the parent tree is still running.
    pub(crate) shared_package: Option<super::shared_packages::ResolvedSharedPackage>,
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
    let parent_package_value: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT CASE
                    WHEN jsonb_typeof(meta->'execution_envelope'->'shared_package') = 'object'
                    THEN meta->'execution_envelope'->'shared_package'
                    ELSE NULL
                END
             FROM agent_runs_stored
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(spawn.parent_run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent parent package lookup failed: {error}"))?;
    let shared_package: Option<super::shared_packages::ResolvedSharedPackage> =
        parent_package_value
            .map(|SqlxJson(value)| {
                serde_json::from_value(value).map_err(|error| {
                    format!("subagent parent package snapshot is malformed: {error}")
                })
            })
            .transpose()?;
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
        root_run_id: spawn.root_run_id,
        role,
        run_id,
        dispatch_generation,
        actor,
        shared_package,
    })
}

#[cfg(test)]
mod close_review_tests {
    use super::*;

    fn close_declaring(authority: Value) -> Value {
        json!({
            "schema": company_os_core::subagent_close::SUBAGENT_CLOSE_SCHEMA,
            "completed": "reviewed the diff",
            "omitted": [],
            "needs_confirmation": [],
            "executable": false,
            "declared_authority": authority,
        })
    }

    #[test]
    fn a_missing_close_is_recorded_not_fatal() {
        let review = review_subagent_close(Uuid::nil(), "reviewer", None);
        assert!(review.missing);
        assert!(review.close.is_none());
        assert!(review.violation.is_none());
        assert!(review.escalation.is_none());
    }

    #[test]
    fn a_malformed_close_records_the_rejection() {
        let review =
            review_subagent_close(Uuid::nil(), "reviewer", Some(&json!({"schema": "wrong"})));
        assert!(!review.missing);
        assert!(review.close.is_none());
        assert!(review.rejection.is_some());
    }

    #[test]
    fn a_reviewer_declaring_mutation_escalates() {
        let close = close_declaring(json!({"mode": "mutating", "domains": ["workspace"]}));
        let review = review_subagent_close(Uuid::nil(), "reviewer", Some(&close));
        assert_eq!(review.violation, Some("mutation_not_permitted_for_role"));
        let escalation = review
            .escalation
            .expect("violation raises the shared envelope");
        assert_eq!(
            escalation["schema"],
            company_os_core::escalation::ESCALATION_SCHEMA
        );
        assert_eq!(escalation["source"], "subagent_settlement");
        assert_eq!(escalation["reason"], "close_contract_violation");
    }

    #[test]
    fn a_worker_declaring_mutation_is_within_contract() {
        let close = close_declaring(json!({"mode": "mutating", "domains": ["workspace"]}));
        let review = review_subagent_close(Uuid::nil(), "worker", Some(&close));
        assert!(review.violation.is_none());
        assert!(review.escalation.is_none());
        assert!(review.close.is_some());
    }

    #[test]
    fn an_unknown_role_fails_closed_to_no_mutation() {
        let close = close_declaring(json!({"mode": "mutating", "domains": ["workspace"]}));
        let review = review_subagent_close(Uuid::nil(), "invented_role", Some(&close));
        assert_eq!(review.violation, Some("mutation_not_permitted_for_role"));
    }

    const STRUCTURED: &str = "Scope: src/company_os/subagent_delegation.rs and its tests.\n\
        Done when: you report every caller of prepare_subagent_spawn with file:line.\n\
        Do not: edit files, run cargo, or open the network.";

    #[test]
    fn a_structured_directive_is_admitted() {
        assert_eq!(validate_delegation_directive(STRUCTURED), Ok(()));
        let markdown = "## Scope\nThe spawn ledger in src/company_os.\n\n\
            **Done when:** a ranked list of race windows with evidence lines.\n\
            - Don't: change code or touch the live database.";
        assert_eq!(validate_delegation_directive(markdown), Ok(()));
    }

    #[test]
    fn a_trivial_directive_is_refused_before_structure() {
        let refusal = validate_delegation_directive("grep for TODO").unwrap_err();
        assert_eq!(refusal, DirectiveRefusal::Trivial { words: 3 });
        assert_eq!(refusal.code(), "subagent_directive_trivial");
        assert!(refusal.to_string().contains("inline"), "{refusal}");
    }

    #[test]
    fn an_unstructured_directive_names_every_missing_section() {
        let refusal = validate_delegation_directive(
            "Please look through the delegation module carefully and tell me \
             everything you think might be wrong with how spawns are settled.",
        )
        .unwrap_err();
        assert_eq!(
            refusal,
            DirectiveRefusal::Unstructured {
                missing: vec!["Scope", "Done when", "Do not"]
            }
        );
        let partial = STRUCTURED.replace("Do not:", "Also:");
        assert_eq!(
            validate_delegation_directive(&partial).unwrap_err(),
            DirectiveRefusal::Unstructured {
                missing: vec!["Do not"]
            }
        );
    }

    #[test]
    fn a_label_must_open_its_line() {
        let buried = "Review the scope: of the work and say when done: it is \
                      finished, and what you do not: want to touch at all.";
        assert!(matches!(
            validate_delegation_directive(buried),
            Err(DirectiveRefusal::Unstructured { .. })
        ));
    }

    #[test]
    fn the_child_specification_carries_the_close_instructions() {
        let spec =
            child_task_specification(SubagentRole::Reviewer, STRUCTURED, Uuid::nil(), Uuid::nil());
        assert!(spec.contains("## Close block"), "{spec}");
        assert!(
            spec.contains(company_os_core::subagent_close::CLOSE_BLOCK_INSTRUCTIONS),
            "{spec}"
        );
    }

    fn snapshot() -> ChildGrantSettlementSnapshot {
        ChildGrantSettlementSnapshot {
            receipt_id: Uuid::nil(),
            parent_run_id: Uuid::nil(),
            root_run_id: Uuid::nil(),
            spawn_id: Uuid::from_u128(1),
            child_task_id: Uuid::from_u128(2),
            child_run_id: Uuid::from_u128(3),
            role: "scout".into(),
            model: "test-model".into(),
            budget_monthly_cents: None,
            tools: Vec::new(),
        }
    }

    #[test]
    fn the_settlement_notice_reports_the_close_and_asks_for_attribution() {
        let mut close = close_declaring(json!({"mode": "read_only"}));
        close["lessons"] = json!(["the spawn ledger is tenant-scoped"]);
        let review = review_subagent_close(Uuid::from_u128(1), "scout", Some(&close));
        let notice = settlement_notice(&snapshot(), Uuid::from_u128(1), "success", &review, 1);
        assert!(notice.contains("Completed: reviewed the diff"), "{notice}");
        assert!(notice.contains("1 lesson(s)"), "{notice}");
        assert!(notice.contains(&Uuid::from_u128(3).to_string()), "{notice}");
        assert!(
            notice.contains("contributors in your final response"),
            "{notice}"
        );

        let missing = review_subagent_close(Uuid::from_u128(1), "scout", None);
        let notice = settlement_notice(&snapshot(), Uuid::from_u128(1), "error", &missing, 0);
        assert!(notice.contains("no close block"), "{notice}");
        assert!(!notice.contains("lesson"), "{notice}");
    }

    #[test]
    fn ledger_fields_are_always_present() {
        let review = review_subagent_close(Uuid::nil(), "reviewer", None);
        let mut payload = json!({"schema": "company_os.subagent_spawn_terminal.v1"});
        review.ledger_fields(&mut payload);
        assert_eq!(payload["close"], Value::Null);
        assert_eq!(payload["close_missing"], json!(true));
        assert_eq!(payload["close_violation"], Value::Null);
        assert_eq!(payload["escalation"], Value::Null);
    }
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

    async fn child_grant_receipt(
        pool: &PgPool,
        company_id: Uuid,
        prepared: &SubagentSpawnPreparation,
        child_run_id: Uuid,
    ) -> Uuid {
        let receipt_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO governance_events
               (id,company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'issuer','run_capability_grant_issued','agent_run',$3,$4,'info','system')"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .bind(child_run_id.to_string())
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.run_capability_grant_issued.v1",
            "grant_id": Uuid::new_v4(),
            "company_id": company_id,
            "run_id": child_run_id,
            "task_id": prepared.child_task_id,
            "parent_run_id": prepared.parent_run_id,
            "root_run_id": prepared.root_run_id,
            "spawn_id": prepared.spawn_id,
            "subagent_role": prepared.role.as_str(),
            "model": "openrouter/stealth/ox-alpha",
            "mcp_tools": ["company_os_dashboard", "company_os_inspect"],
            "budget_monthly_cents": 12_500,
            "settlement": "pending"
        })))
        .execute(pool)
        .await
        .expect("child grant receipt");
        receipt_id
    }

    async fn approval_event(pool: &PgPool, company_id: Uuid, actor: &str, context: Value) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO hitl_override_events
                 (company_id,user_ref,action_kind,os_decision,human_override,direction,context)
               VALUES($1,$2,'agent_spawn','pause','confirmed','toward_auto',$3)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(SqlxJson(context))
        .fetch_one(pool)
        .await
        .expect("approval event")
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn required_approval_is_exact_actor_bound_and_non_replayable(pool: PgPool) {
        let company_id = company(&pool, "subagent-approval").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let role = SubagentRole::Reviewer;
        let directive = "review the signer boundary";
        let spawn_key = subagent_spawn_key(company_id, parent_run, role, directive);

        let missing = prepare_subagent_spawn_with_approval(
            &pool,
            company_id,
            parent_run,
            role,
            directive,
            "operator",
            Some(&spawn_key),
            None,
            true,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect_err("approval-required spawn must fail closed without evidence");
        assert!(missing.contains("approval_event_id"), "{missing}");

        let wrong_context_id = approval_event(
            &pool,
            company_id,
            "operator",
            json!({
                "schema":"hsm.company_os.subagent_approval.v1",
                "company_id":company_id,
                "parent_run_id":parent_run,
                "role":"reviewer",
                "directive_digest":"sha256:deadbeef",
                "spawn_key":spawn_key.clone(),
            }),
        )
        .await;
        let mismatch = prepare_subagent_spawn_with_approval(
            &pool,
            company_id,
            parent_run,
            role,
            directive,
            "operator",
            Some(&spawn_key),
            Some(wrong_context_id),
            true,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect_err("mismatched approval must fail closed");
        assert!(mismatch.contains("exact delegation request"), "{mismatch}");

        let approval_id = approval_event(
            &pool,
            company_id,
            "operator",
            subagent_approval_context(company_id, parent_run, role, directive, &spawn_key),
        )
        .await;
        let runtime_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .expect("runtime role pool");
        let prepared = prepare_subagent_spawn_with_approval(
            &runtime_pool,
            company_id,
            parent_run,
            role,
            directive,
            "operator",
            Some(&spawn_key),
            Some(approval_id),
            true,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("exact approval prepares spawn");
        assert_eq!(prepared.approval_event_id, Some(approval_id));

        let replay = prepare_subagent_spawn_with_approval(
            &pool,
            company_id,
            parent_run,
            role,
            directive,
            "operator",
            Some(&spawn_key),
            Some(approval_id),
            true,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("exact response-loss retry is idempotent");
        assert!(!replay.newly_prepared);
        assert_eq!(replay.spawn_id, prepared.spawn_id);

        let receipt_approval: Option<Uuid> = sqlx::query_scalar(
            "SELECT (payload->>'approval_event_id')::uuid
               FROM governance_events
              WHERE company_id=$1 AND action='subagent_spawn_prepared' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(prepared.spawn_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("approval receipt");
        assert_eq!(receipt_approval, Some(approval_id));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

        let grant_receipt_id =
            child_grant_receipt(&pool, company_id, &prepared, unclaimed_child).await;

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
        assert_eq!(
            reconcile_terminal_bound_subagent_spawns(&pool, 20)
                .await
                .expect("reconcile terminal child"),
            1
        );
        let replay = settle_subagent_spawn(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect("settle replay");
        assert!(!replay.settled);

        let terminal_events: Vec<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
            "SELECT id,payload FROM governance_events
              WHERE company_id=$1 AND action='subagent_spawn_terminal'
                AND subject_type='subagent_spawn' AND subject_id=$2
              ORDER BY created_at,id",
        )
        .bind(company_id)
        .bind(prepared.spawn_id.to_string())
        .fetch_all(&pool)
        .await
        .expect("terminal events");
        assert_eq!(
            terminal_events.len(),
            1,
            "settlement replay must not append"
        );
        let payload = &terminal_events[0].1 .0;
        assert_eq!(payload["parent_run_id"], json!(prepared.parent_run_id));
        assert_eq!(payload["root_run_id"], json!(prepared.root_run_id));
        assert_eq!(payload["spawn_id"], json!(prepared.spawn_id));
        assert_eq!(payload["child_task_id"], json!(prepared.child_task_id));
        assert_eq!(payload["child_run_id"], json!(unclaimed_child));
        assert_eq!(payload["role"], json!("worker"));
        assert_eq!(payload["model"], json!("openrouter/stealth/ox-alpha"));
        assert_eq!(payload["budget"], json!({"monthly_cents": 12_500}));
        assert_eq!(
            payload["tools"],
            json!(["company_os_dashboard", "company_os_inspect"])
        );
        assert_eq!(
            payload["settlement"],
            json!({"state": "terminal", "status": "success"})
        );
        assert_eq!(payload["status"], json!("success"));
        assert_eq!(payload["grant_receipt_id"], json!(grant_receipt_id));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn settlement_fails_closed_without_valid_latest_child_grant_receipt(pool: PgPool) {
        let company_id = company(&pool, "subagent-settlement-evidence").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let prepared = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Reviewer,
            "review the terminal receipt",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("prepare");
        let generation = Uuid::new_v4();
        claim_subagent_dispatch(&pool, company_id, prepared.spawn_id, generation, "rt")
            .await
            .expect("claim");
        let child_run =
            child_worker_run(&pool, company_id, prepared.child_task_id, generation).await;
        bind_subagent_run(&pool, company_id, prepared.spawn_id, child_run, "rt")
            .await
            .expect("bind");
        sqlx::query("UPDATE agent_runs SET status='error',finished_at=now() WHERE id=$1")
            .bind(child_run)
            .execute(&pool)
            .await
            .expect("finish child");

        let error = settle_subagent_spawn(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect_err("missing issuance evidence must refuse settlement");
        assert!(
            error.contains("requires a child run_capability_grant_issued"),
            "{error}"
        );

        child_grant_receipt(&pool, company_id, &prepared, child_run).await;
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at)
               VALUES($1,'issuer','run_capability_grant_issued','agent_run',$2,$3,
                      'info','system',clock_timestamp()+interval '1 second')"#,
        )
        .bind(company_id)
        .bind(child_run.to_string())
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.run_capability_grant_issued.v1",
            "company_id": company_id,
            "run_id": child_run,
            "task_id": prepared.child_task_id,
            "parent_run_id": prepared.parent_run_id,
            "root_run_id": prepared.root_run_id,
            "spawn_id": prepared.spawn_id,
            "subagent_role": prepared.role.as_str(),
            "model": 42,
            "mcp_tools": ["company_os_inspect"],
            "budget_monthly_cents": null,
            "settlement": "pending"
        })))
        .execute(&pool)
        .await
        .expect("malformed latest receipt");

        let error = settle_subagent_spawn(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect_err("malformed latest issuance evidence must refuse settlement");
        assert!(error.contains("issuance receipt is malformed"), "{error}");
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_os_subagent_spawns WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(prepared.spawn_id)
        .fetch_one(&pool)
        .await
        .expect("spawn state");
        assert_eq!(state, "bound");
        let terminal_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='subagent_spawn_terminal'
                AND subject_id=$2",
        )
        .bind(company_id)
        .bind(prepared.spawn_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("terminal event count");
        assert_eq!(terminal_events, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn reconciliation_isolates_unreceipted_children_and_records_refusal_once(pool: PgPool) {
        let company_id = company(&pool, "subagent-reconcile-isolation").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let mut children = Vec::new();
        for (index, directive) in ["missing grant", "valid grant"].iter().enumerate() {
            let prepared = prepare_subagent_spawn(
                &pool,
                company_id,
                parent_run,
                SubagentRole::Reviewer,
                directive,
                "operator",
                None,
                &SubagentSpawnLimits::default(),
            )
            .await
            .expect("prepare child");
            let generation = Uuid::new_v4();
            claim_subagent_dispatch(&pool, company_id, prepared.spawn_id, generation, "rt")
                .await
                .expect("claim child");
            let child_run =
                child_worker_run(&pool, company_id, prepared.child_task_id, generation).await;
            bind_subagent_run(&pool, company_id, prepared.spawn_id, child_run, "rt")
                .await
                .expect("bind child");
            if index == 1 {
                child_grant_receipt(&pool, company_id, &prepared, child_run).await;
            }
            // Guarantee the refused child is scanned first without timing sleeps.
            sqlx::query(
                "UPDATE agent_runs SET status='error',
                    finished_at=TIMESTAMPTZ '2026-01-01' + $2::integer * INTERVAL '1 second'
                  WHERE id=$1",
            )
            .bind(child_run)
            .bind(index as i32)
            .execute(&pool)
            .await
            .expect("finish child");
            children.push((prepared, child_run));
        }

        assert_eq!(
            reconcile_terminal_bound_subagent_spawns(&pool, 1)
                .await
                .expect("one refused child must not abort reconciliation"),
            0
        );
        assert_eq!(
            reconcile_terminal_bound_subagent_spawns(&pool, 1)
                .await
                .expect("known failure must not monopolize the bounded batch"),
            1
        );
        assert_eq!(
            reconcile_terminal_bound_subagent_spawns(&pool, 20)
                .await
                .expect("repeat reconciliation"),
            0
        );
        let refused = &children[0].0;
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_os_subagent_spawns WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(refused.spawn_id)
        .fetch_one(&pool)
        .await
        .expect("refused spawn state");
        assert_eq!(state, "bound", "missing authority must never be fabricated");
        let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
            "SELECT payload FROM governance_events
              WHERE company_id=$1 AND action='subagent_settlement_refused'
                AND subject_type='subagent_spawn' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(refused.spawn_id.to_string())
        .fetch_all(&pool)
        .await
        .expect("refusal receipts");
        assert_eq!(
            receipts.len(),
            1,
            "unchanged failure has one durable receipt"
        );
        assert_eq!(receipts[0].0["child_run_id"], json!(children[0].1));
        assert!(receipts[0].0["message"]
            .as_str()
            .expect("refusal message")
            .contains("requires a child run_capability_grant_issued"));

        child_grant_receipt(&pool, company_id, refused, children[0].1).await;
        assert_eq!(
            reconcile_terminal_bound_subagent_spawns(&pool, 20)
                .await
                .expect("a previously refused child remains eligible after repair"),
            1
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn spawn_ledger_identity_is_immutable_and_append_only(pool: PgPool) {
        let company_id = company(&pool, "subagent-ledger-guard").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let prepared = prepare_subagent_spawn(
            &pool,
            company_id,
            parent_run,
            SubagentRole::Scout,
            "guarded",
            "operator",
            None,
            &SubagentSpawnLimits::default(),
        )
        .await
        .expect("prepare");

        // Re-rooting a spawn would move its child's spend out of the tree
        // ceiling and out of the audit trail; the identity guard refuses it.
        let rehomed = sqlx::query(
            "UPDATE company_os_subagent_spawns SET root_run_id = gen_random_uuid()
              WHERE company_id = $1 AND id = $2",
        )
        .bind(company_id)
        .bind(prepared.spawn_id)
        .execute(&pool)
        .await
        .expect_err("tree identity must be immutable");
        assert!(
            rehomed
                .to_string()
                .contains("subagent spawn identity is immutable"),
            "{rehomed}"
        );

        // Reassigning the child task is the same attribution rewrite.
        let reassigned = sqlx::query(
            "UPDATE company_os_subagent_spawns SET child_task_id = $3
              WHERE company_id = $1 AND id = $2",
        )
        .bind(company_id)
        .bind(prepared.spawn_id)
        .bind(parent_task)
        .execute(&pool)
        .await
        .expect_err("child task identity must be immutable");
        assert!(
            reassigned
                .to_string()
                .contains("subagent spawn identity is immutable"),
            "{reassigned}"
        );

        // Deleting the row would silently drop its spend from the ceiling.
        let deleted =
            sqlx::query("DELETE FROM company_os_subagent_spawns WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(prepared.spawn_id)
                .execute(&pool)
                .await
                .expect_err("spawn ledger must be append-only");
        assert!(
            deleted
                .to_string()
                .contains("subagent spawn ledger rows are append-only"),
            "{deleted}"
        );

        // Lifecycle transitions remain permitted through the guard.
        claim_subagent_execution_for_worker(&pool, company_id, prepared.spawn_id, "rt")
            .await
            .expect("lifecycle transition still permitted");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn depth_and_tree_budget_are_enforced(pool: PgPool) {
        let company_id = company(&pool, "subagent-budget").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let limits = SubagentSpawnLimits {
            max_depth: 2,
            max_tree_spawns: 3,
            max_tree_spend_micros: None,
            max_concurrent_children: 8,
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_children_are_capped_per_tree(pool: PgPool) {
        let company_id = company(&pool, "subagent-concurrency").await;
        let parent_task = task(&pool, company_id, "parent", 1).await;
        let parent_run = running_run(&pool, company_id, parent_task).await;
        let limits = SubagentSpawnLimits {
            max_concurrent_children: 2,
            ..SubagentSpawnLimits::default()
        };
        let prepare = |directive: &'static str| {
            let pool = pool.clone();
            async move {
                prepare_subagent_spawn(
                    &pool,
                    company_id,
                    parent_run,
                    SubagentRole::Scout,
                    directive,
                    "operator",
                    None,
                    &limits,
                )
                .await
            }
        };

        let first = prepare("first in flight").await.expect("first spawn");
        prepare("second in flight").await.expect("second spawn");
        let error = prepare("third waits")
            .await
            .expect_err("a third in-flight child must be refused");
        assert!(error.contains("concurrency cap reached"), "{error}");
        assert!(error.contains("2 of 2"), "{error}");

        // A child leaving flight frees its slot; the cumulative cap is untouched.
        let generation = Uuid::new_v4();
        claim_subagent_dispatch(&pool, company_id, first.spawn_id, generation, "rt")
            .await
            .expect("claim first");
        assert!(fail_subagent_dispatch(
            &pool,
            company_id,
            first.spawn_id,
            "worker_never_started",
            "rt"
        )
        .await
        .expect("fail first"));
        prepare("third waits")
            .await
            .expect("a freed slot admits the next child");
    }
}
