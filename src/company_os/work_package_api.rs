//! API persistence layer for repo-authored Company OS work packages.
//!
//! The pure `work_packages` module validates and emits deterministic artifacts.
//! This module consumes those artifacts and writes existing Company OS rows:
//! routines, trigger subscriptions, tasks, routine runs, task events, and
//! governance receipts.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Row, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, hash_principal_token, known_scopes,
    mint_principal_token, model_id_hint, policy_setting_named_tx, principal_identity_ref_tx,
    principal_is_active_tx, redact_text, redact_value, resolve_admin_principal_tx,
    resolve_principal_tx, usable_admin_token_count_tx, with_governance, SCOPE_ANY, SCOPE_CONTEXT,
    SCOPE_DAEMON, SCOPE_HALO, SCOPE_POLICY, SCOPE_WORKFLOW,
};
use super::work_packages::{
    context_canvas_branch, daemon_install_plan, daemon_wake_receipt, halo_trace_report,
    read_daemon_from_path, workflow_root_from_param, workflow_trigger_path,
};
use super::{bad_request, db_err, next_task_display_number_tx, no_db, verify_company};

const RECEIPT_DAEMON_INSTALL: &str = "authored_daemon_install";
const RECEIPT_DAEMON_WAKE: &str = "authored_daemon_wake";
const RECEIPT_DAEMON_WAKE_COALESCED: &str = "daemon_wake_coalesced";
const RECEIPT_WORKFLOW_TRIGGER: &str = "authored_workflow_trigger";
const RECEIPT_CONTEXT_BRANCH: &str = "authored_context_canvas_branch";
const RECEIPT_HALO_REPORT: &str = "authored_halo_trace_report";
const RECEIPT_DELEGATION_GRANT: &str = "authored_delegation_grant";
const RECEIPT_DELEGATION_REVOKE: &str = "authored_delegation_revoked";
const RECEIPT_SIGNING_KEY_REGISTER: &str = "authored_signing_key_register";
const RECEIPT_SIGNING_KEY_REVOKE: &str = "authored_signing_key_revoked";
// hsm-20f: moved to `work_package_governance` so the shared-runtime scope table
// can name it; re-exported here so the call sites below read unchanged.
use super::work_package_governance::SCOPE_SIGNING_KEYS;
const RECEIPT_PRINCIPAL_TOKEN_REVOKE: &str = "authored_principal_token_revoked";
const RECEIPT_PRINCIPAL_TOKEN_ROTATE: &str = "authored_principal_token_rotated";
const RECEIPT_POLICY_CHANGE: &str = "authored_work_package_policy_changed";
const RECEIPT_DELEGATION_EXPIRY_WARNING_WINDOW_CHANGE: &str =
    "authored_delegation_expiry_warning_window_changed";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DaemonPackageBody {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DaemonWakeBody {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    event: Option<Value>,
    #[serde(default = "default_true")]
    #[serde(alias = "create_bead")]
    create_bead: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowTriggerBody {
    #[serde(default)]
    root: Option<String>,
    event: String,
    #[serde(default)]
    payload: Option<Value>,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default = "default_true")]
    #[serde(alias = "create_tasks")]
    create_tasks: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextBranchBody {
    #[serde(alias = "source_kind")]
    source_kind: String,
    #[serde(alias = "source_id")]
    source_id: String,
    selection: String,
    question: String,
    lens: String,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default = "default_true")]
    #[serde(alias = "create_bead")]
    create_bead: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HaloReportBody {
    trace: Value,
    /// Optional durable trace artifact. Only reports derived from a real,
    /// company-owned trace and submitted by an authenticated principal are
    /// eligible for the promotion streak.
    #[serde(default)]
    #[serde(alias = "trace_id")]
    trace_id: Option<Uuid>,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    actor: Option<String>,
    /// Halo reports default to receipt-only persistence: a task is operator
    /// noise unless the report actually diagnosed something worth acting on.
    #[serde(default)]
    #[serde(alias = "create_task")]
    create_task: bool,
    /// Model that produced the trace, for drift linkage. Defaults to the
    /// runtime's configured model when omitted.
    #[serde(default)]
    #[serde(alias = "model_id")]
    model_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DelegationBody {
    grantor: String,
    grantee: String,
    #[serde(alias = "action_scope")]
    action_scope: String,
    #[serde(default)]
    #[serde(alias = "expires_in_hours")]
    expires_in_hours: Option<i64>,
    #[serde(default)]
    actor: Option<String>,
    /// Names the grant this one is carved from. Present means the caller is
    /// sub-delegating: authority then comes from holding that parent and from the
    /// grantee sitting inside the grantor's `reports_to` subtree, not from being an
    /// owner/admin. Absent means a root grant, which keeps the owner/admin rule.
    #[serde(default)]
    #[serde(alias = "parent_delegation_id")]
    parent_delegation_id: Option<Uuid>,
    /// Whether the grantee may in turn carve grants out of this one for its own
    /// reports. Defaults to false, so authority never becomes re-grantable by
    /// accident — a caller has to ask for it.
    #[serde(default)]
    redelegable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HaloPromotionQuery {
    #[serde(default)]
    goal: Option<String>,
    /// Consecutive clean (zero-diagnosis) reports required before the gate
    /// reads ready. Defaults to 2; clamped to 1..=10.
    #[serde(default)]
    #[serde(alias = "required_clean_streak")]
    required_clean_streak: Option<i64>,
}

fn default_true() -> bool {
    true
}

fn actor_or_default(actor: Option<&str>) -> String {
    actor
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("operator")
        .to_string()
}

const PRINCIPAL_TOKEN_HEADER: &str = "x-hsm-principal-token";
const RECEIPT_WORK_PACKAGE_DENIED: &str = "work_package_denied";
const RECEIPT_PRINCIPAL_TOKEN: &str =
    super::work_package_governance::RECEIPT_PRINCIPAL_TOKEN_ISSUED;

/// Resolve the acting identity. When a principal token is presented it
/// AUTHENTICATES the actor: an invalid token is a 401, a token whose principal
/// contradicts the claimed actor is a 403 (impersonation attempt), and a valid
/// token binds the effective actor to the token's principal. Without a token,
/// the claimed actor is used and the transport-level auth mode is recorded.
/// Handler-owned admission for the work-package work-action lane.
///
/// Every route reaching this helper is registered in
/// `HANDLER_OWNED_ADMISSION_ROUTES`, so the central guard has already released
/// its connection and the serialization it used to provide now lives here — in
/// the same transaction that performs the mutation. Registration and the lock
/// have to move together: taking the authority lock here while the central
/// guard still held it across `next.run` would be a self-deadlock, not a fix.
///
/// Same order and the same four properties as
/// [`super::http_tasks`]'s `task_mutation_guard_tx`, which the inventory gate
/// verifies against this body rather than against its name: take the company
/// authority lock first (matching the order the central guard used), resolve
/// the principal inside the caller's transaction, build the governance context,
/// and refuse an unscoped bearer where the company enforces delegation.
///
/// That last check is the substantive one. `resolve_principal_tx` alone admits
/// an unscoped bearer whenever the company has not opted into delegation
/// enforcement, so without it this lane would keep the shape of an
/// authorization check while granting mutation authority to a shared token.
///
/// The guard resolves identity and builds the governance context; it does NOT
/// decide the delegation refusal. That stays with the handler, which owns the
/// transaction: [`enforce_delegation_or_deny`] takes the transaction by value
/// because a denial must WRITE its `work_package_denied` receipt and commit it
/// before the 403 returns. A borrow-based check here would refuse the request
/// correctly and lose the audit record — caught by
/// `enforcement_denies_unscoped_and_admits_delegated`, which asserts the denial
/// lands in the ledger.
///
/// The governance context and the delegation-enforcement flag are returned
/// rather than recomputed, so this is one read of each feeding both the
/// handler's refusal decision and its receipt.
///
/// The `delegation_enforced_tx` call has to happen in THIS body, not merely
/// somewhere down the call chain: the inventory resolves "reach" as this
/// function plus its same-file transaction-taking siblings, and
/// `resolve_principal_tx` lives in `work_package_governance`. Relying on that
/// indirect call left the gate reporting "handler-owned admission route does
/// not revalidate in its own transaction" for all five routes — correctly.
async fn work_package_mutation_guard_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
    scope: &str,
) -> Result<(String, Value, Value, bool), (StatusCode, Json<Value>)> {
    // Install the request envelope before this lane writes routines, triggers,
    // tasks, or workflow state.  The event triggers copy the transaction-local
    // settings into every immutable row touched by a work-package operation.
    // Identity is minted when the client did not send it; only the retry key
    // stays optional.
    super::event_provenance::install_from_headers_tx(tx, headers).await?;
    super::http_api::lock_mutation_authority_tx(tx, company_id, scope).await?;
    // Thin wrapper over the shared guard; this lane's callers expect `Value::Null`
    // (not `None`) for the no-token auth context.
    let (actor, auth) =
        resolve_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    let governance = governance_context_tx(tx, company_id, &actor, scope, auth.as_ref())
        .await
        .map_err(|e| db_err("work_package_api.governance_context", e))?;
    let enforced = delegation_enforced_tx(tx, company_id)
        .await
        .map_err(|e| db_err("work_package_api.enforcement_lookup", e))?;
    Ok((actor, auth.unwrap_or(Value::Null), governance, enforced))
}

/// Lifecycle-administration variant of [`work_package_mutation_guard_tx`]: the anonymous
/// fallback is available only while the company has no active principal token.
/// Every operation that administers authority (tokens, delegations, policy)
/// must resolve through this — never through the work-action resolver, whose
/// fallback is governed by the per-company `principal_token_required` toggle.
async fn resolve_admin_principal(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    Ok((actor, auth.unwrap_or(Value::Null)))
}

/// Canonical handler-owned authority administration guard. The caller already
/// holds the transaction-local company lock; this helper keeps the
/// authenticated admin identity and active owner/admin role check on that same
/// transaction for policy/token mutations.
async fn work_package_admin_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    // Authority administration emits immutable principal/policy events too;
    // preserve the request command envelope on the same transaction before
    // resolving the caller or invoking a SECURITY DEFINER writer.
    super::event_provenance::install_from_headers_tx(tx, headers).await?;
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.admin.role", e))?;
    if !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"active owner/admin principal required for authority administration"}),
            ),
        ));
    }
    Ok((actor, auth.unwrap_or(Value::Null)))
}

/// Lifecycle authority for token/delegation revocation and rotation. A
/// principal may manage its own record; an active owner/admin may manage a
/// different principal. The canonical lock is taken by the caller before the
/// target row is locked, preserving the company-wide lock order.
async fn work_package_lifecycle_guard_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
    target_principal: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    super::event_provenance::install_from_headers_tx(tx, headers).await?;
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    if actor != target_principal {
        let is_admin: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| db_err("work_package_api.lifecycle.role", e))?;
        if !is_admin {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error":"self-service or active owner/admin principal required"})),
            ));
        }
    }
    Ok((actor, auth.unwrap_or(Value::Null)))
}

/// Handler-owned admission for signing-key administration. Key enrollment and
/// revocation mint or repudiate the ability to author attributable events, so
/// the caller must be an authenticated active owner/admin. The authority lock,
/// identity check, registry mutation, and governance receipt all stay on the
/// caller's transaction.
async fn signing_key_admin_guard_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    super::event_provenance::install_from_headers_tx(tx, headers).await?;
    super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_SIGNING_KEYS).await?;
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.signing_key.admin", e))?;
    if !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"active owner/admin principal required for signing-key administration"}),
            ),
        ));
    }
    Ok((actor, auth.unwrap_or(Value::Null)))
}

/// Enforcement: when the company (or env default) requires delegation, an
/// unscoped action is refused — and the refusal itself is written to the
/// governance ledger before the 403 returns, so denied attempts are auditable.
fn auth_ref(auth: &Value) -> Option<&Value> {
    (!auth.is_null()).then_some(auth)
}

/// Return the one-way credential proof used by database authority wrappers.
/// The plaintext remains transport-only; SQL receives the same SHA-256 hash
/// used by the normal principal-token authentication routine.
fn caller_token_hash(headers: &HeaderMap) -> Option<String> {
    headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(hash_principal_token)
}

/// Auth modes that identify the platform acting on its own timer rather than a
/// caller presenting a credential.
///
/// Safe to exempt from delegation enforcement because they are not
/// caller-reachable: every HTTP entry point derives its auth context from
/// `resolve_principal_tx`, which reads the principal-token HEADER and never the
/// request body, so no client can present one of these strings.
///
/// An internal tick has no bearer to scope. Labelling it `unscoped_bearer` and
/// denying it means a company that enables delegation enforcement silently
/// loses its scheduled wakes — a latent defect that became the default when
/// bead hsm-verified-local-identity-ledger-convergence-tbh.1 made
/// `enforce_delegation` fail closed.
pub(crate) const PLATFORM_INTERNAL_AUTH_MODES: &[&str] = &["daemon_scheduler_internal"];

async fn enforce_delegation_or_deny<'p>(
    mut tx: Transaction<'p, Postgres>,
    company_id: Uuid,
    actor: &str,
    scope: &str,
    governance: &Value,
    enforced: bool,
) -> Result<Transaction<'p, Postgres>, (StatusCode, Json<Value>)> {
    let unscoped = governance
        .get("delegation")
        .and_then(|d| d.get("mode"))
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    // governance_context_tx FLATTENS the auth map into the context, so the key
    // is "auth_mode" at the top level — not nested under "auth".
    let platform_internal = governance
        .get("auth_mode")
        .and_then(Value::as_str)
        .is_some_and(|mode| PLATFORM_INTERNAL_AUTH_MODES.contains(&mode));
    if !(enforced && unscoped) || platform_internal {
        return Ok(tx);
    }
    insert_governance_tx(
        &mut tx,
        company_id,
        actor,
        RECEIPT_WORK_PACKAGE_DENIED,
        "work_package_scope",
        scope,
        with_governance(
            json!({
                "reason": "delegation enforcement active and no delegation covers this actor/scope",
                "actor": actor,
                "scope": scope,
            }),
            governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.denial.commit", e))?;
    Err((
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "delegation required",
            "detail": format!("this company enforces scoped delegation; grant `{scope}` to this actor via the delegations endpoint"),
            "denial_receipt": RECEIPT_WORK_PACKAGE_DENIED,
        })),
    ))
}

fn validation_error(value: Value) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(value))
}

fn value_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn value_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in input.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "work-package".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

fn compact_json(value: &Value, max_chars: usize) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    if text.chars().count() > max_chars {
        text = text.chars().take(max_chars).collect::<String>();
        text.push_str("\n...trimmed...");
    }
    text
}

fn content_or_daemon_path(body: &DaemonPackageBody) -> Result<(String, String), String> {
    if let Some(content) = body
        .content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let source = body
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("inline-daemon")
            .to_string();
        return Ok((content.to_string(), source));
    }
    read_daemon_from_path(body.path.as_deref())
}

fn content_or_daemon_wake(body: &DaemonWakeBody) -> Result<(String, String), String> {
    let base = DaemonPackageBody {
        path: body.path.clone(),
        content: body.content.clone(),
        source: body.source.clone(),
        actor: body.actor.clone(),
    };
    content_or_daemon_path(&base)
}

async fn insert_governance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, $3, $4, $5, $6, 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.insert_governance", e))?;
    Ok(())
}

async fn insert_task_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    // task_events.seq is a NOT-NULL monotonic per-task sequence with no DB default;
    // the application must supply it (same contract as execution_log::append).
    let seq = super::execution_log::next_seq_tx(tx, task_id)
        .await
        .map_err(|e| db_err("work_package_api.next_seq", e))?;
    sqlx::query(
        r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
           VALUES ($1, $2, $3, $4, $5, $6)"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(event_type)
    .bind(actor)
    .bind(SqlxJson(payload))
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.insert_task_event", e))?;
    Ok(())
}

async fn insert_work_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    title: &str,
    specification: String,
    owner_persona: &str,
    priority: i32,
    capability_refs: Value,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let display_number = next_task_display_number_tx(tx, company_id)
        .await
        .map_err(|e| db_err("work_package_api.display_number", e))?;
    let task_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO tasks
           (company_id, title, specification, state, owner_persona, priority, display_number, capability_refs)
           VALUES ($1, $2, $3, 'open', $4, $5, $6, $7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(title)
    .bind(specification)
    .bind(owner_persona)
    .bind(priority)
    .bind(display_number)
    .bind(SqlxJson(capability_refs))
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.insert_task", e))?;
    Ok(task_id)
}

async fn upsert_daemon_routines_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    plan: &Value,
) -> Result<Vec<Value>, (StatusCode, Json<Value>)> {
    let daemon_id = value_str(plan, "daemon_id").unwrap_or("daemon");
    let source = value_str(plan, "source").unwrap_or("unknown");
    let contract = plan.get("contract").cloned().unwrap_or_else(|| json!({}));
    let schedule = contract
        .get("schedule")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let watch = contract.get("watch").cloned().unwrap_or_else(|| json!([]));
    let mut persisted = Vec::new();

    for (idx, routine) in value_array(plan, "routines").iter().enumerate() {
        let title = value_str(routine, "title").unwrap_or("Daemon routine");
        let slug = format!("daemon-{}-routine-{}", slugify(daemon_id), idx + 1);
        let coalesce_key = value_str(routine, "coalesce_key")
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("daemon:{company_id}:{daemon_id}:routine:{}", idx + 1));
        let actions = json!([
            {
                "type": "company_daemon_wake",
                "daemon_id": daemon_id,
                "source": source,
                "routine_index": idx + 1,
                "receipt": RECEIPT_DAEMON_WAKE,
            }
        ]);
        let row = sqlx::query(
            r#"INSERT INTO company_routines
               (company_id, slug, name, description, schedule, trigger_config, env, coalescing, actions, status)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'active')
               ON CONFLICT (company_id, slug)
               DO UPDATE SET name = EXCLUDED.name,
                             description = EXCLUDED.description,
                             schedule = EXCLUDED.schedule,
                             trigger_config = EXCLUDED.trigger_config,
                             env = EXCLUDED.env,
                             coalescing = EXCLUDED.coalescing,
                             actions = EXCLUDED.actions,
                             status = 'active',
                             updated_at = now()
               RETURNING id, slug, name"#,
        )
        .bind(company_id)
        .bind(&slug)
        .bind(title)
        .bind(format!("DaemonPack routine from {source}"))
        .bind(SqlxJson(json!({ "source": "daemon_pack", "entries": schedule })))
        .bind(SqlxJson(json!({ "source": "daemon_pack", "watch": watch, "daemon_id": daemon_id })))
        .bind(SqlxJson(json!({ "daemon_id": daemon_id, "source": source, "installed_by": actor })))
        .bind(SqlxJson(json!({ "key": coalesce_key })))
        .bind(SqlxJson(actions))
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| db_err("work_package_api.upsert_routine", e))?;

        persisted.push(json!({
            "id": row.get::<Uuid, _>("id"),
            "slug": row.get::<String, _>("slug"),
            "name": row.get::<String, _>("name"),
            "coalescing_key": coalesce_key,
        }));
    }

    Ok(persisted)
}

fn trigger_kind(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("schedule") {
        "schedule"
    } else {
        "manual"
    }
}

async fn replace_daemon_trigger_subscriptions_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    plan: &Value,
    content: &str,
) -> Result<Vec<Value>, (StatusCode, Json<Value>)> {
    let daemon_id = value_str(plan, "daemon_id").unwrap_or("daemon");
    sqlx::query(
        r#"DELETE FROM company_trigger_subscriptions
           WHERE company_id = $1
             AND connector_key = 'company_os_daemon'
             AND provider_key = 'authored_work_package'
             AND account_ref = $2
             AND action_type = 'company_daemon_wake'"#,
    )
    .bind(company_id)
    .bind(daemon_id)
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.delete_trigger_subscriptions", e))?;

    let mut persisted = Vec::new();
    for trigger in value_array(plan, "trigger_subscriptions") {
        let raw_kind = value_str(trigger, "trigger_kind").unwrap_or("manual");
        let mut filter_spec = json!({
            "daemon_id": daemon_id,
            "source": plan.get("source"),
            "trigger": trigger,
            "daemon_content": content,
        });
        if let Some(check) = trigger.get("check").filter(|check| !check.is_null()) {
            filter_spec["check"] = check.clone();
            super::operator_notice::validate_subscription_check_tx(
                &mut *tx,
                company_id,
                &filter_spec,
            )
            .await?;
        }
        let row = sqlx::query(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', $2, $3, $4, $5,
                       'company_daemon_wake', $6, 'active', $7)
               RETURNING id, event_type, trigger_kind, status"#,
        )
        .bind(company_id)
        .bind(daemon_id)
        .bind(value_str(trigger, "trigger").unwrap_or("manual"))
        .bind(trigger_kind(raw_kind))
        // `daemon_content` is the (already redacted) DAEMON.md this subscription
        // was installed from. The daemon scheduler needs it to rebuild the wake
        // receipt when a schedule-kind subscription comes due.
        .bind(SqlxJson(filter_spec))
        .bind(SqlxJson(json!({ "daemon_id": daemon_id, "source": plan.get("source"), "receipt": RECEIPT_DAEMON_WAKE })))
        .bind(actor)
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| db_err("work_package_api.insert_trigger_subscription", e))?;
        persisted.push(json!({
            "id": row.get::<Uuid, _>("id"),
            "event_type": row.get::<String, _>("event_type"),
            "trigger_kind": row.get::<String, _>("trigger_kind"),
            "status": row.get::<String, _>("status"),
        }));
    }
    if !persisted.is_empty() {
        // A schedule-kind subscription can be due the moment it commits, and
        // the scheduler is otherwise mid-interval. Queued until commit, so a
        // failed install wakes nobody. Failure is logged rather than
        // propagated: the interval already fires the daemon, so refusing the
        // install because the accelerator failed would be a worse outcome than
        // one late first run.
        if let Err(error) =
            super::work_wake::wake_in_tx(tx, super::work_wake::DAEMON_SCHEDULER).await
        {
            tracing::warn!(
                target: "hsm_daemon_scheduler",
                %company_id,
                "could not publish a scheduler wake for an installed daemon: {error}"
            );
        }
    }
    Ok(persisted)
}

async fn persist_daemon_install(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<DaemonPackageBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let actor = redact_text(&actor_or_default(body.actor.as_deref()));
    let (content, source) = content_or_daemon_path(&body).map_err(|e| bad_request(&e))?;
    let content = redact_text(&content);
    let source = redact_text(&source);
    let plan = daemon_install_plan(&content, &source, Some(&company_id.to_string()));
    if !plan.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Err(validation_error(plan));
    }
    let daemon_id = value_str(&plan, "daemon_id")
        .unwrap_or("daemon")
        .to_string();

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("work_package_api.install.begin", e))?;
    let (actor, _auth, governance, enforced) =
        work_package_mutation_guard_tx(&mut tx, company_id, &headers, &actor, SCOPE_DAEMON).await?;
    let mut tx =
        enforce_delegation_or_deny(tx, company_id, &actor, SCOPE_DAEMON, &governance, enforced)
            .await?;
    let routines = upsert_daemon_routines_tx(&mut tx, company_id, &actor, &plan).await?;
    let trigger_subscriptions =
        replace_daemon_trigger_subscriptions_tx(&mut tx, company_id, &actor, &plan, &content)
            .await?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_DAEMON_INSTALL,
        "daemon",
        &daemon_id,
        with_governance(
            json!({
                "plan": plan,
                "persisted": {
                    "routines": routines,
                    "trigger_subscriptions": trigger_subscriptions,
                }
            }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.install.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.daemon_install.v1",
        "daemon_id": daemon_id,
        "plan": plan,
        "persisted": {
            "routines": routines,
            "trigger_subscriptions": trigger_subscriptions,
            "governance_receipt": RECEIPT_DAEMON_INSTALL,
        },
        "governance": governance,
        "scheduler_boundary": "installed as routine/subscription rows; scheduler execution is still performed by the Company OS routine/trigger workers",
    })))
}

async fn first_daemon_routine_id(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    daemon_id: &str,
) -> Result<Option<Uuid>, (StatusCode, Json<Value>)> {
    let slug_prefix = format!("daemon-{}-routine-", slugify(daemon_id));
    let row = sqlx::query(
        r#"SELECT id FROM company_routines
           WHERE company_id = $1 AND slug LIKE $2 AND status = 'active'
           ORDER BY slug ASC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(format!("{slug_prefix}%"))
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.first_daemon_routine_id", e))?;
    Ok(row.map(|r| r.get::<Uuid, _>("id")))
}

/// An already-open routine run for a coalescing key, if one exists. The partial
/// unique index `uq_company_routine_runs_coalescing_open` guarantees at most one
/// such row, so its presence means the same wake (daemon + event + company) is
/// still in flight and this call is a duplicate/redelivery.
async fn open_routine_run_for_key(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    routine_id: Uuid,
    coalescing_key: &str,
) -> Result<Option<(Uuid, Option<Uuid>, String)>, (StatusCode, Json<Value>)> {
    let row = sqlx::query(
        r#"SELECT id, task_id, status FROM company_routine_runs
           WHERE company_id = $1 AND routine_id = $2 AND coalescing_key = $3
             AND status IN ('queued','running','waiting_approval')
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(routine_id)
    .bind(coalescing_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| db_err("work_package_api.open_routine_run_for_key", e))?;
    Ok(row.map(|r| {
        (
            r.get::<Uuid, _>("id"),
            r.get::<Option<Uuid>, _>("task_id"),
            r.get::<String, _>("status"),
        )
    }))
}

/// Everything a daemon wake persisted, for callers to build responses/logs from.
pub(crate) struct DaemonWakeOutcome {
    pub daemon_id: String,
    pub wake: Value,
    pub coalesced: bool,
    pub task_id: Option<Uuid>,
    pub routine_run: Option<Value>,
    pub governance: Value,
}

/// Core daemon-wake logic shared by the HTTP handler and the background
/// daemon scheduler. Runs inside the caller's transaction and does NOT commit
/// — the caller commits (the scheduler adds its `last_fired_at` watermark
/// update to the same transaction first). The caller is responsible for
/// resolving the acting principal; `auth` is the resolved auth context
/// (`Value::Null` for the transport-auth path).
///
/// Writes exactly one governance receipt (`RECEIPT_DAEMON_WAKE`) per call —
/// coalesced duplicates reuse the open run instead of creating a second
/// task/bead, and record a `RECEIPT_DAEMON_WAKE_COALESCED` task event.
pub(crate) async fn perform_daemon_wake_tx<'p>(
    tx: Transaction<'p, Postgres>,
    company_id: Uuid,
    actor: &str,
    auth: &Value,
    content: &str,
    source: &str,
    event: Value,
    create_bead: bool,
) -> Result<(Transaction<'p, Postgres>, DaemonWakeOutcome), (StatusCode, Json<Value>)> {
    // Data minimization: the caller-supplied event is redacted before it feeds
    // the wake receipt, the bead, and every persisted row derived from them.
    let event = redact_value(&event);
    let wake = daemon_wake_receipt(
        content,
        source,
        Some(&company_id.to_string()),
        event,
        create_bead,
    );
    if !wake.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Err(validation_error(wake));
    }
    let install_plan = daemon_install_plan(content, source, Some(&company_id.to_string()));
    let daemon_id = value_str(&wake, "daemon_id")
        .unwrap_or("daemon")
        .to_string();
    let bead = wake.get("bead").cloned().unwrap_or(Value::Null);

    let mut tx = tx;
    let governance =
        governance_context_tx(&mut tx, company_id, actor, SCOPE_DAEMON, auth_ref(auth))
            .await
            .map_err(|e| db_err("work_package_api.wake.governance", e))?;
    // This path is reached from the wake handler's downstream helper, which does
    // not carry the guard's flag, so it reads the policy itself — the same read
    // `enforce_delegation_or_deny` used to perform internally.
    let routine_delegation_enforced = delegation_enforced_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("work_package_api.enforcement_lookup", e))?;
    let mut tx = enforce_delegation_or_deny(
        tx,
        company_id,
        actor,
        SCOPE_DAEMON,
        &governance,
        routine_delegation_enforced,
    )
    .await?;
    let _ = upsert_daemon_routines_tx(&mut tx, company_id, actor, &install_plan).await?;
    let routine_id = first_daemon_routine_id(&mut tx, company_id, &daemon_id).await?;
    let coalescing_key = value_str(&wake, "wake_id").map(ToString::to_string);

    // Coalescing anchor: if a run for this exact wake is already open, this call is
    // a duplicate (e.g. a double click or an at-least-once webhook redelivery). We
    // reuse the canonical in-flight task instead of creating a second one — this is
    // what keeps agent spend and operator noise proportional to real events — while
    // still recording the occurrence as a `wake_coalesced` event for the audit trail.
    let mut existing_open = match (routine_id, coalescing_key.as_deref()) {
        (Some(rid), Some(key)) => open_routine_run_for_key(&mut tx, company_id, rid, key).await?,
        _ => None,
    };
    let mut claimed_run = None;
    if existing_open.is_none() {
        if let Some(routine_id) = routine_id {
            let inserted = sqlx::query(
                r#"INSERT INTO company_routine_runs
                   (company_id, routine_id, task_id, status, env_snapshot, coalescing_key, receipt)
                   VALUES ($1, $2, NULL, 'queued', $3, $4, $5)
                   ON CONFLICT (company_id, routine_id, coalescing_key)
                     WHERE coalescing_key IS NOT NULL
                       AND status IN ('queued','running','waiting_approval')
                   DO NOTHING
                   RETURNING id, status"#,
            )
            .bind(company_id)
            .bind(routine_id)
            .bind(SqlxJson(
                json!({ "daemon_id": daemon_id, "source": source }),
            ))
            .bind(coalescing_key.as_deref())
            .bind(SqlxJson(wake.clone()))
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| db_err("work_package_api.claim_routine_run", e))?;
            if let Some(row) = inserted {
                claimed_run = Some((row.get::<Uuid, _>("id"), row.get::<String, _>("status")));
            } else if let Some(key) = coalescing_key.as_deref() {
                // A concurrent transaction won the unique partial-index claim.
                // This statement runs after the conflict wait, so READ COMMITTED
                // sees the winner and its canonical task id.
                existing_open =
                    open_routine_run_for_key(&mut tx, company_id, routine_id, key).await?;
                if existing_open.is_none() {
                    return Err((
                        StatusCode::CONFLICT,
                        Json(
                            json!({ "error": "daemon wake claim conflicted but canonical run was unavailable" }),
                        ),
                    ));
                }
            }
        }
    }
    let coalesced = existing_open.is_some();

    let task_id = if let Some((_run_id, existing_task_id, _status)) = &existing_open {
        let existing_task_id = *existing_task_id;
        if let Some(existing_task_id) = existing_task_id {
            insert_task_event_tx(
                &mut tx,
                company_id,
                existing_task_id,
                RECEIPT_DAEMON_WAKE_COALESCED,
                actor,
                json!({
                    "wake_id": coalescing_key,
                    "daemon_id": daemon_id,
                    "source": source,
                    "reason": "duplicate wake suppressed; existing open run reused",
                    "receipt": wake.get("receipt"),
                }),
            )
            .await?;
        }
        // Keep the run pointing at the live canonical task (may be None if the first
        // wake ran with create_bead=false).
        existing_task_id
    } else if create_bead {
        let title = value_str(&bead, "title")
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("Daemon wake: {daemon_id}"));
        let spec = format!(
            "Daemon wake receipt created before external action.\n\n```json\n{}\n```",
            compact_json(&wake, 14_000)
        );
        let capability_refs = bead
            .get("capability_refs")
            .cloned()
            .unwrap_or_else(|| json!([{ "kind": "daemon", "ref": daemon_id }]));
        let id = insert_work_task_tx(
            &mut tx,
            company_id,
            &title,
            spec,
            "daemon",
            1,
            capability_refs,
        )
        .await?;
        insert_task_event_tx(
            &mut tx,
            company_id,
            id,
            RECEIPT_DAEMON_WAKE,
            actor,
            wake.clone(),
        )
        .await?;
        Some(id)
    } else {
        None
    };

    let routine_run_id = if let Some((run_id, _existing_task_id, status)) = &existing_open {
        Some(json!({ "id": run_id, "status": status }))
    } else if let Some((run_id, status)) = claimed_run {
        sqlx::query(
            r#"UPDATE company_routine_runs
               SET task_id=$2, receipt=$3
               WHERE id=$1"#,
        )
        .bind(run_id)
        .bind(task_id)
        .bind(SqlxJson(wake.clone()))
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("work_package_api.attach_routine_run_task", e))?;
        Some(json!({ "id": run_id, "status": status }))
    } else {
        None
    };

    insert_governance_tx(
        &mut tx,
        company_id,
        actor,
        RECEIPT_DAEMON_WAKE,
        "daemon",
        &daemon_id,
        with_governance(
            json!({ "wake": wake, "task_id": task_id, "routine_run": routine_run_id, "coalesced": coalesced }),
            &governance,
        ),
    )
    .await?;

    Ok((
        tx,
        DaemonWakeOutcome {
            daemon_id,
            wake,
            coalesced,
            task_id,
            routine_run: routine_run_id,
            governance,
        },
    ))
}

async fn persist_daemon_wake(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<DaemonWakeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let actor = redact_text(&actor_or_default(body.actor.as_deref()));
    let (content, source) = content_or_daemon_wake(&body).map_err(|e| bad_request(&e))?;
    let content = redact_text(&content);
    let source = redact_text(&source);
    let event = body
        .event
        .clone()
        .unwrap_or_else(|| json!({ "kind": "manual" }));

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("work_package_api.wake.begin", e))?;
    // Governance and the enforcement flag are rebuilt downstream in this route's
    // own path (`open_routine_run_for_key`), so the guard's copies are not
    // threaded through it yet — follow-up on tbh.1.2.5.4. The guard still owns
    // the lock, the principal resolution and the revalidation the gate checks.
    let (actor, auth, _guard_governance, _enforced) =
        work_package_mutation_guard_tx(&mut tx, company_id, &headers, &actor, SCOPE_DAEMON).await?;
    let (tx, outcome) = perform_daemon_wake_tx(
        tx,
        company_id,
        &actor,
        &auth,
        &content,
        &source,
        event,
        body.create_bead,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.wake.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.daemon_wake.v1",
        "daemon_id": outcome.daemon_id,
        "wake": outcome.wake,
        "coalesced": outcome.coalesced,
        "governance": outcome.governance,
        "persisted": {
            "task_id": outcome.task_id,
            "routine_run": outcome.routine_run,
            "governance_receipt": RECEIPT_DAEMON_WAKE,
            "wake_event": if outcome.coalesced { RECEIPT_DAEMON_WAKE_COALESCED } else { RECEIPT_DAEMON_WAKE },
        },
        "idempotency": if outcome.coalesced {
            "duplicate wake coalesced onto the open run; no new task/bead created"
        } else {
            "fresh wake; task/bead created and run queued"
        },
    })))
}

async fn persist_workflow_trigger(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<WorkflowTriggerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let actor = redact_text(&actor_or_default(body.actor.as_deref()));
    let event = redact_text(body.event.trim());
    if event.is_empty() {
        return Err(bad_request("event required"));
    }
    let redacted_root = body.root.as_deref().map(redact_text);
    let root = workflow_root_from_param(redacted_root.as_deref()).map_err(|e| bad_request(&e))?;
    // Data minimization: redact the caller-supplied payload before it feeds
    // the trigger receipt, the created tasks, and the governance ledger.
    let payload = redact_value(&body.payload.clone().unwrap_or_else(|| json!({})));
    let trigger = workflow_trigger_path(&root, &event, payload);
    if !trigger.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Err(validation_error(trigger));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("work_package_api.workflow.begin", e))?;
    let (actor, _auth, governance, enforced) =
        work_package_mutation_guard_tx(&mut tx, company_id, &headers, &actor, SCOPE_WORKFLOW)
            .await?;
    let mut tx = enforce_delegation_or_deny(
        tx,
        company_id,
        &actor,
        SCOPE_WORKFLOW,
        &governance,
        enforced,
    )
    .await?;
    let mut task_ids = Vec::new();
    let mut task_ids_by_bead = HashMap::new();
    let mut persisted_beads = Vec::new();
    if body.create_tasks {
        for bead in value_array(&trigger, "beads") {
            let bead_id = value_str(bead, "bead_id")
                .ok_or_else(|| bad_request("compiled workflow bead_id missing"))?;
            if task_ids_by_bead.contains_key(bead_id) {
                return Err(bad_request(&format!(
                    "compiled workflow contains duplicate bead_id `{bead_id}`"
                )));
            }
            let title = value_str(bead, "title")
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("Workflow bead: {event}"));
            let spec = format!(
                "Workflow trigger `{event}` matched this Beads DAG node.\n\n```json\n{}\n```",
                compact_json(&json!({ "trigger": trigger, "bead": bead }), 14_000)
            );
            let mut capability_refs = bead.get("capability_refs").cloned().unwrap_or_else(|| {
                json!([
                    { "kind": "workflow_event", "ref": event },
                    { "kind": "receipt", "ref": RECEIPT_WORKFLOW_TRIGGER }
                ])
            });
            if let (Some(refs), Some(compiled_state)) =
                (capability_refs.as_array_mut(), value_str(bead, "state"))
            {
                refs.push(json!({
                    "kind": "workflow_bead_state",
                    "ref": compiled_state,
                }));
            }
            let task_id = insert_work_task_tx(
                &mut tx,
                company_id,
                &title,
                spec,
                value_str(bead, "agent").unwrap_or("workflow"),
                0,
                capability_refs,
            )
            .await?;
            insert_task_event_tx(
                &mut tx,
                company_id,
                task_id,
                RECEIPT_WORKFLOW_TRIGGER,
                &actor,
                json!({ "event": event, "bead": bead, "run_id": trigger.get("run_id") }),
            )
            .await?;
            task_ids_by_bead.insert(bead_id.to_string(), task_id);
            persisted_beads.push(json!({
                "bead_id": bead_id,
                "task_id": task_id,
                "compiled_state": value_str(bead, "state").unwrap_or("ready"),
            }));
            task_ids.push(task_id);
        }

        // Materialize the compiler's DAG only after every bead has a task id.
        // Tasks remain `open`; the shared frontier dependency gate is what
        // makes a compiled `blocked` bead become runnable when its parents
        // finish, without a separate state-reconciliation loop.
        for bead in value_array(&trigger, "beads") {
            let bead_id = value_str(bead, "bead_id")
                .ok_or_else(|| bad_request("compiled workflow bead_id missing"))?;
            let task_id = *task_ids_by_bead
                .get(bead_id)
                .ok_or_else(|| bad_request("compiled workflow task mapping missing"))?;
            for dependency in value_array(bead, "depends_on") {
                let dependency_id = dependency.as_str().map(str::trim).unwrap_or("");
                let depends_on_task_id = *task_ids_by_bead.get(dependency_id).ok_or_else(|| {
                    bad_request(&format!(
                        "compiled workflow bead `{bead_id}` depends on unknown bead `{dependency_id}`"
                    ))
                })?;
                sqlx::query(
                    r#"INSERT INTO task_dependencies
                       (company_id, task_id, depends_on_task_id, created_by)
                       VALUES ($1, $2, $3, $4)
                       ON CONFLICT (task_id, depends_on_task_id) DO NOTHING"#,
                )
                .bind(company_id)
                .bind(task_id)
                .bind(depends_on_task_id)
                .bind(&actor)
                .execute(&mut *tx)
                .await
                .map_err(|e| db_err("work_package_api.workflow.insert_dependency", e))?;
            }
        }
    }
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_WORKFLOW_TRIGGER,
        "workflow",
        value_str(&trigger, "run_id").unwrap_or(&event),
        with_governance(
            json!({ "trigger": trigger, "task_ids": task_ids, "beads": persisted_beads }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.workflow.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.workflow_trigger.v1",
        "trigger": trigger,
        "persisted": {
            "task_ids": task_ids,
            "beads": persisted_beads,
            "governance_receipt": RECEIPT_WORKFLOW_TRIGGER,
        },
        "governance": governance,
        "executor_boundary": "workflow steps are materialized as tasks; agents still execute those tasks through normal Company OS worker lanes",
    })))
}

async fn persist_context_branch(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ContextBranchBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let actor = redact_text(&actor_or_default(body.actor.as_deref()));
    for (field, value) in [
        ("source_kind", body.source_kind.as_str()),
        ("source_id", body.source_id.as_str()),
        ("selection", body.selection.as_str()),
        ("question", body.question.as_str()),
        ("lens", body.lens.as_str()),
    ] {
        if value.trim().is_empty() {
            return Err(bad_request(&format!("{field} required")));
        }
    }
    let source_kind = redact_text(body.source_kind.trim());
    let source_id = redact_text(body.source_id.trim());
    let selection = redact_text(body.selection.trim());
    let question = redact_text(body.question.trim());
    let lens = redact_text(body.lens.trim());
    let branch = context_canvas_branch(
        &source_kind,
        &source_id,
        &selection,
        &question,
        &lens,
        body.create_bead,
    );
    let branch_id = branch
        .get("branch")
        .and_then(|b| value_str(b, "id"))
        .unwrap_or("context-branch")
        .to_string();

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("work_package_api.context.begin", e))?;
    let (actor, _auth, governance, enforced) =
        work_package_mutation_guard_tx(&mut tx, company_id, &headers, &actor, SCOPE_CONTEXT)
            .await?;
    let mut tx =
        enforce_delegation_or_deny(tx, company_id, &actor, SCOPE_CONTEXT, &governance, enforced)
            .await?;
    let task_id = if body.create_bead {
        let bead = branch.get("bead").cloned().unwrap_or(Value::Null);
        let title = value_str(&bead, "title")
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("Context branch: {lens}"));
        let spec = format!(
            "Context Canvas branch saved from `{}` `{}`.\n\n```json\n{}\n```",
            source_kind,
            source_id,
            compact_json(&branch, 14_000)
        );
        let capability_refs = bead.get("capability_refs").cloned().unwrap_or_else(|| {
            json!([
                { "kind": "context_source", "ref": format!("{source_kind}:{source_id}") },
                { "kind": "receipt", "ref": RECEIPT_CONTEXT_BRANCH }
            ])
        });
        let id = insert_work_task_tx(
            &mut tx,
            company_id,
            &title,
            spec,
            "context-canvas",
            0,
            capability_refs,
        )
        .await?;
        insert_task_event_tx(
            &mut tx,
            company_id,
            id,
            RECEIPT_CONTEXT_BRANCH,
            &actor,
            branch.clone(),
        )
        .await?;
        Some(id)
    } else {
        None
    };
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_CONTEXT_BRANCH,
        "context_branch",
        &branch_id,
        with_governance(json!({ "branch": branch, "task_id": task_id }), &governance),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.context.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.context_branch.v1",
        "branch": branch,
        "persisted": {
            "task_id": task_id,
            "governance_receipt": RECEIPT_CONTEXT_BRANCH,
        },
        "governance": governance,
        "answer_boundary": "branch and optional task are persisted; answer generation still happens through AgentChat/tool-call model",
    })))
}

/// Persist a HALO trace report so repeated traces accumulate into an auditable
/// ledger the promotion gate can act on. Writes a governance receipt on every
/// call and an optional task when the operator wants follow-up work tracked.
async fn persist_halo_report(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<HaloReportBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if body.trace.is_null() {
        return Err(bad_request("trace required"));
    }
    let actor = redact_text(&actor_or_default(body.actor.as_deref()));
    let goal = body
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let redacted_goal = goal.map(redact_text);
    let goal = redacted_goal.as_deref();
    // Keep the caller trace only as a redacted diagnostic fallback. Promotion
    // evidence is derived from the durable trace store below, never from this
    // caller-controlled JSON.
    let caller_trace = redact_value(&body.trace);
    let requested_model_id = body
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(redact_text)
        .unwrap_or_else(model_id_hint);
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("work_package_api.halo.begin", e))?;
    // Governance and the enforcement flag are rebuilt downstream in this route's
    // own path (`open_routine_run_for_key`), so the guard's copies are not
    // threaded through it yet — follow-up on tbh.1.2.5.4. The guard still owns
    // the lock, the principal resolution and the revalidation the gate checks.
    let (actor, auth, _guard_governance, enforced) =
        work_package_mutation_guard_tx(&mut tx, company_id, &headers, &actor, SCOPE_HALO).await?;
    let linked_trace = if let Some(trace_id) = body.trace_id {
        sqlx::query_as::<_, (Value, Option<String>)>(
            r#"SELECT jsonb_build_object(
                    'trace_id', t.id,
                    'run_id', t.run_id,
                    'task_id', t.task_id,
                    'actor', t.actor,
                    'outcome', t.outcome,
                    'failure_class', t.failure_class,
                    'context_snapshot', t.context_snapshot,
                    'total_turns', t.total_turns,
                    'total_tool_calls', t.total_tool_calls,
                    'steps', COALESCE((
                        SELECT jsonb_agg(jsonb_build_object(
                            'turn', s.turn,
                            'step_kind', s.step_kind,
                            'tool_name', s.tool_name,
                            'input', s.input,
                            'output', s.output,
                            'latency_ms', s.latency_ms
                        ) ORDER BY s.turn, s.created_at, s.id)
                        FROM agent_run_trace_steps s WHERE s.trace_id=t.id
                    ), '[]'::jsonb)
                ), COALESCE(ar.meta->>'model_id', ar.meta->>'model')
               FROM agent_run_traces t
               LEFT JOIN agent_runs ar ON ar.id=t.run_id AND ar.company_id=t.company_id
               WHERE t.id=$1 AND t.company_id=$2
                 AND t.outcome <> 'settlement_pending'"#,
        )
        .bind(trace_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| db_err("work_package_api.halo.trace", e))?
    } else {
        None
    };
    let evidence_eligible = !auth.is_null() && linked_trace.is_some();
    if evidence_eligible {
        let trace_id = body.trace_id.expect("eligible evidence has a trace id");
        let already_used: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM governance_events
                 WHERE company_id=$1 AND action=$2 AND origin='system'
                   AND payload->>'evidence_eligible'='true'
                   AND payload->>'trace_id'=$3
               )"#,
        )
        .bind(company_id)
        .bind(RECEIPT_HALO_REPORT)
        .bind(trace_id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("work_package_api.halo.replay", e))?;
        if already_used {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"trace already used as HALO promotion evidence"})),
            ));
        }
    }
    let (trace, model_id) = match linked_trace {
        Some((trace, trusted_model)) if evidence_eligible => {
            (trace, trusted_model.unwrap_or_else(model_id_hint))
        }
        _ => (caller_trace, requested_model_id),
    };
    let report = halo_trace_report(trace, goal);
    let report_id = value_str(&report, "report_id")
        .unwrap_or("halo-report")
        .to_string();
    let diagnosis_count = report
        .get("diagnoses")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(1);
    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_HALO, auth_ref(&auth))
            .await
            .map_err(|e| db_err("work_package_api.halo.governance", e))?;
    let mut tx =
        enforce_delegation_or_deny(tx, company_id, &actor, SCOPE_HALO, &governance, enforced)
            .await?;
    let task_id = if body.create_task {
        let title = format!("Halo trace report: {}", goal.unwrap_or(&report_id));
        let spec = format!(
            "HALO trace report persisted for harness improvement review.\n\n```json\n{}\n```",
            compact_json(&report, 14_000)
        );
        let capability_refs = json!([
            { "kind": "receipt", "ref": RECEIPT_HALO_REPORT },
            { "kind": "halo_report", "ref": report_id }
        ]);
        let id = insert_work_task_tx(
            &mut tx,
            company_id,
            &title,
            spec,
            "harness",
            0,
            capability_refs,
        )
        .await?;
        insert_task_event_tx(
            &mut tx,
            company_id,
            id,
            RECEIPT_HALO_REPORT,
            &actor,
            report.clone(),
        )
        .await?;
        Some(id)
    } else {
        None
    };
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_HALO_REPORT,
        "halo_report",
        &report_id,
        with_governance(
            json!({
                "report": report,
                "task_id": task_id,
                "diagnosis_count": diagnosis_count,
                "model_id": model_id,
                "trace_id": body.trace_id,
                "evidence_eligible": evidence_eligible,
            }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.halo.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.halo_report.v1",
        "report": report,
        "model_id": model_id,
        "trace_id": body.trace_id,
        "evidence_eligible": evidence_eligible,
        "persisted": {
            "task_id": task_id,
            "governance_receipt": RECEIPT_HALO_REPORT,
        },
        "governance": governance,
        "promotion_boundary": "reports accumulate as governance receipts; promotion still requires a reviewed diff plus repeated passing traces",
    })))
}

/// Mechanical evaluation of the HALO promotion gate over the accumulated
/// receipt ledger: ready only after `required_clean_streak` consecutive
/// zero-diagnosis reports (newest first, optionally scoped to one goal).
/// Evidence-only — a reviewed prompt/skill/tool diff is still a human step.
async fn halo_promotion_gate(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<HaloPromotionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let goal = q.goal.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let required = q.required_clean_streak.unwrap_or(2).clamp(1, 10);

    let rows = sqlx::query(
        r#"SELECT payload, created_at::text AS created_at
           FROM governance_events
           WHERE company_id = $1 AND action = $2
             AND origin = 'system'
             AND payload->>'evidence_eligible' = 'true'
             AND payload->'governance'->>'auth_mode' = 'principal_token'
             AND EXISTS (
                 SELECT 1 FROM agent_run_traces t
                 WHERE t.company_id=$1
                   AND t.id::text=payload->>'trace_id'
                   AND t.outcome <> 'settlement_pending'
             )
             AND ($3::text IS NULL OR payload->'report'->>'goal' = $3)
           ORDER BY created_at DESC
           LIMIT 50"#,
    )
    .bind(company_id)
    .bind(RECEIPT_HALO_REPORT)
    .bind(goal)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("work_package_api.halo_promotion", e))?;

    let mut reports = Vec::new();
    let mut trailing_clean_streak: i64 = 0;
    let mut streak_open = true;
    let mut gate_model: Option<String> = None;
    for row in &rows {
        let payload = row.get::<SqlxJson<Value>, _>("payload").0;
        let diagnosis_count = payload
            .get("diagnosis_count")
            .and_then(Value::as_i64)
            .or_else(|| {
                payload
                    .get("report")
                    .and_then(|r| r.get("diagnoses"))
                    .and_then(Value::as_array)
                    .map(|d| d.len() as i64)
            })
            // Missing/malformed diagnosis evidence is never clean.
            .unwrap_or(1);
        let model_id = payload
            .get("model_id")
            .and_then(Value::as_str)
            .or_else(|| {
                payload
                    .get("governance")
                    .and_then(|g| g.get("model_id"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("unknown")
            .to_string();
        // Drift control: the gate is scoped to the model of the newest report.
        // A model change breaks the streak — clean traces from a previous model
        // are not evidence that the current model behaves.
        if gate_model.is_none() {
            gate_model = Some(model_id.clone());
        }
        if streak_open {
            let same_model = gate_model.as_deref() == Some(model_id.as_str());
            if diagnosis_count == 0 && same_model {
                trailing_clean_streak += 1;
            } else {
                streak_open = false;
            }
        }
        if reports.len() < 10 {
            reports.push(json!({
                "report_id": payload
                    .get("report")
                    .and_then(|r| r.get("report_id"))
                    .cloned()
                    .unwrap_or(Value::Null),
                "diagnosis_count": diagnosis_count,
                "model_id": model_id,
                "created_at": row.get::<String, _>("created_at"),
            }));
        }
    }
    let total_reports = rows.len() as i64;
    let promotion_ready = trailing_clean_streak >= required;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.halo_promotion.v1",
        "goal": goal,
        "gate_model_id": gate_model,
        "total_reports": total_reports,
        "trailing_clean_streak": trailing_clean_streak,
        "required_clean_streak": required,
        "promotion_ready": promotion_ready,
        "recent_reports": reports,
        "promotion_boundary": "gate is evidence-only and model-scoped: repeated clean traces on the current model are necessary, but a reviewed prompt/skill/tool diff is still required before durable promotion",
    })))
}

/// Grant a scoped, expiring delegation: grantor authorizes grantee for one
/// work-package action scope. The grant itself is a governed action — it
/// writes its own receipt with the grantor's verified identity.
async fn create_delegation(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DelegationBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let grantor = body.grantor.trim();
    let grantee = body.grantee.trim();
    let scope = body.action_scope.trim();
    if grantor.is_empty() || grantee.is_empty() {
        return Err(bad_request("grantor and grantee required"));
    }
    if !known_scopes().contains(&scope) {
        return Err(bad_request(&format!(
            "unknown action scope `{scope}`; known scopes: {}",
            known_scopes().join(", ")
        )));
    }
    if scope == SCOPE_ANY {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"global platform authority cannot be issued through a tenant delegation API"
            })),
        ));
    }
    let human_grantee = grantee.starts_with("human-membership:");
    if human_grantee
        && (scope != super::work_package_governance::SCOPE_TOOLS
            || body.parent_delegation_id.is_some()
            || body.redelegable)
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"human membership delegations are limited to a non-redelegable root company_os:tools grant"
            })),
        ));
    }
    let expires_hours = body
        .expires_in_hours
        .map(|h| h.clamp(1, 24 * 90))
        .ok_or_else(|| bad_request("expires_in_hours is required for delegations"))?;
    let actor = actor_or_default(body.actor.as_deref().or(Some(grantor)));

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.delegation.begin", e))?;
    // Validate the middleware's tenant binding before taking any advisory
    // lock.  A mismatched admission must not serialize or otherwise touch a
    // different tenant's authority lane.
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    super::http_api::revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_POLICY)
        .await?;
    for (kind, principal) in [("grantor", grantor), ("grantee", grantee)] {
        if !principal_is_active_tx(&mut tx, company_id, principal)
            .await
            .map_err(|e| db_err("work_package_api.delegation.principal", e))?
        {
            return Err(bad_request(&format!(
                "delegation {kind} must resolve to an active company principal"
            )));
        }
    }
    // Granting is exempt from delegation enforcement, but once any principal
    // token exists it requires authenticated grantor authority. Before that,
    // the shared transport bearer is an explicit root bootstrap authority.
    let active_admin_tokens = usable_admin_token_count_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("work_package_api.delegation.tokens", e))?;
    let (actor, auth) = if active_admin_tokens > 0 {
        // Admin resolver: 401s without a token header — the claimed-actor
        // fallback must never reach authority administration post-bootstrap.
        resolve_admin_principal(&mut tx, company_id, &headers, &actor).await?
    } else {
        (actor, json!({"auth_mode":"root_transport_bootstrap"}))
    };
    if !auth.is_null() && actor != grantor {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "authenticated principal must match delegation grantor" })),
        ));
    }
    // Two ways to hold granting authority, and exactly one applies per request.
    //
    // A root grant still requires owner/admin rank — unchanged. A carve-out instead
    // requires *holding the parent grant*, which is what makes a middle manager able to
    // delegate at all. Checking rank for a carve-out would defeat the whole point;
    // skipping the holder check would let anyone carve from anyone's grant. The
    // remaining invariants (scope equality, lifetime, subtree containment, the
    // redelegable flag, the depth cap) are asserted by the row trigger, so they hold
    // even for a writer that never comes through this handler.
    match body.parent_delegation_id {
        None => {
            let grantor_admin: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
            )
            .bind(company_id)
            .bind(&actor)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("work_package_api.delegation.authority", e))?;
            if !grantor_admin {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(
                        json!({"error":"only an active owner/admin may grant delegation authority"}),
                    ),
                ));
            }
            // A root grant creates authority from nothing: member-reserved.
            let grantor_owner =
                super::agent_oversight::is_active_human_owner_tx(&mut tx, company_id, &actor)
                    .await
                    .map_err(|e| db_err("work_package_api.delegation.owner", e))?;
            if !grantor_owner {
                let refusal = super::agent_oversight::owner_required("granting a root delegation");
                drop(tx);
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    &actor,
                    "delegation_grant_refused",
                    "delegation",
                    format!("{grantee}:{scope}"),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
                return Err(refusal);
            }
        }
        Some(parent_id) => {
            let holds_parent: bool = sqlx::query_scalar(
                r#"SELECT EXISTS(
                     SELECT 1 FROM company_delegations d
                      JOIN company_agents a
                        ON a.company_id = d.company_id AND a.id = d.grantee_id
                     WHERE d.id = $1
                       AND d.company_id = $2
                       AND d.grantee_kind = 'company_agent'
                       AND a.name = $3
                       AND a.status = 'active'
                   )"#,
            )
            .bind(parent_id)
            .bind(company_id)
            .bind(&actor)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("work_package_api.delegation.subauthority", e))?;
            if !holds_parent {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "only the holder of a delegation may carve a sub-delegation out of it",
                        "parent_delegation_id": parent_id,
                    })),
                ));
            }
        }
    }
    sqlx::query("SELECT company_delegation_expire_sweep($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("work_package_api.delegation.expire", e))?;
    let (grantor_kind, grantor_id) = principal_identity_ref_tx(&mut tx, company_id, grantor)
        .await
        .map_err(|e| db_err("work_package_api.delegation.grantor_ref", e))?
        .ok_or_else(|| bad_request("grantor must have an immutable registry identity"))?;
    let (grantee_kind, grantee_id) = principal_identity_ref_tx(&mut tx, company_id, grantee)
        .await
        .map_err(|e| db_err("work_package_api.delegation.grantee_ref", e))?
        .ok_or_else(|| bad_request("grantee must have an immutable registry identity"))?;
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_delegations WHERE company_id=$1 AND grantee_kind=$2 AND grantee_id=$3 AND action_scope=$4 AND status='active' AND expires_at>now())",
    )
    .bind(company_id).bind(grantee_kind).bind(grantee_id).bind(scope)
    .fetch_one(&mut *tx).await.map_err(|e| db_err("work_package_api.delegation.duplicate", e))?;
    if duplicate {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"an active delegation already covers this grantee and scope"})),
        ));
    }
    let governance = governance_context_tx(&mut tx, company_id, &actor, scope, auth_ref(&auth))
        .await
        .map_err(|e| db_err("work_package_api.delegation.governance", e))?;
    let metadata = SqlxJson(json!({ "created_by": actor }));
    let row = if let Some(caller_hash) = caller_token_hash(&headers) {
        sqlx::query(
            "SELECT id, expires_at FROM company_delegation_grant_authenticated($1,$2,$3,$4,$5::bigint,$6,$7,$8,$9,$10,$11,$12,$13)",
        )
        .bind(company_id)
        .bind(grantor)
        .bind(grantee)
        .bind(scope)
        .bind(expires_hours)
        .bind(metadata)
        .bind(grantor_kind)
        .bind(grantor_id)
        .bind(grantee_kind)
        .bind(grantee_id)
        .bind(body.parent_delegation_id)
        .bind(body.redelegable)
        .bind(caller_hash)
        .fetch_one(&mut *tx)
        .await
    } else {
        // Tokenless grants are limited to the pre-credential bootstrap path;
        // the database wrapper rejects them once any active token exists.
        sqlx::query(
            "SELECT id, expires_at FROM company_delegation_grant($1,$2,$3,$4,$5::bigint,$6,$7,$8,$9,$10,$11,$12)",
        )
        .bind(company_id)
        .bind(grantor)
        .bind(grantee)
        .bind(scope)
        .bind(expires_hours)
        .bind(metadata)
        .bind(grantor_kind)
        .bind(grantor_id)
        .bind(grantee_kind)
        .bind(grantee_id)
        .bind(body.parent_delegation_id)
        .bind(body.redelegable)
        .fetch_one(&mut *tx)
        .await
    }
    .map_err(|e| db_err("work_package_api.delegation.insert", e))?;
    let delegation_id = row.get::<Uuid, _>("id");
    let expires_at = row.get::<Option<String>, _>("expires_at");
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_DELEGATION_GRANT,
        "delegation",
        &delegation_id.to_string(),
        with_governance(
            json!({
                "grantor": grantor,
                "grantee": grantee,
                "action_scope": scope,
                "expires_at": expires_at,
                // On the receipt because these are the two facts that decide how far
                // this authority reaches: where it came from, and whether it spreads.
                "parent_delegation_id": body.parent_delegation_id,
                "redelegable": body.redelegable,
            }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.delegation.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.delegation.v1",
        "delegation": {
            "id": delegation_id,
            "grantor": grantor,
            "grantee": grantee,
            "action_scope": scope,
            "expires_at": expires_at,
            "status": "active",
            "parent_delegation_id": body.parent_delegation_id,
            "redelegable": body.redelegable,
        },
        "persisted": { "governance_receipt": RECEIPT_DELEGATION_GRANT },
        "governance": governance,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrincipalTokenBody {
    principal: String,
    #[serde(default)]
    #[serde(alias = "expires_in_hours")]
    expires_in_hours: Option<i64>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkPackagePolicyPatch {
    // Accept both camelCase (rename_all) and snake_case so the console client and
    // any snake_case caller resolve to the same field instead of silently
    // deserializing to None and tripping the "at least one field" guard.
    #[serde(default, alias = "enforce_delegation")]
    enforce_delegation: Option<bool>,
    #[serde(default, alias = "require_principal_token")]
    require_principal_token: Option<bool>,
    #[serde(default)]
    actor: Option<String>,
}

/// Optional body for lifecycle administration (revoke/rotate). Carries only the
/// claimed admin identity; the resource ids come from the path.
#[derive(Debug, Default, Deserialize)]
struct LifecycleActorBody {
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct LifecycleListQuery {
    #[serde(default)]
    cursor: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DelegationExpiryWarningWindowPatch {
    threshold_seconds: i64,
    enabled: bool,
    #[serde(default)]
    actor: Option<String>,
}

async fn policy_payload(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let delegation = policy_setting_named_tx(
        tx,
        company_id,
        "enforce_delegation",
        "HSM_WORK_PACKAGE_ENFORCE_DELEGATION",
        true,
    )
    .await
    .map_err(|e| db_err("work_package_api.policy.delegation", e))?;
    let principal = policy_setting_named_tx(
        tx,
        company_id,
        "require_principal_token",
        "HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN",
        true,
    )
    .await
    .map_err(|e| db_err("work_package_api.policy.principal", e))?;
    Ok(json!({
        "enforce_delegation": delegation,
        "require_principal_token": principal,
    }))
}

async fn get_work_package_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.policy.begin", e))?;
    Ok(Json(
        json!({"ok":true,"policy":policy_payload(&mut tx, company_id).await?}),
    ))
}

async fn patch_work_package_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<WorkPackagePolicyPatch>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if body.enforce_delegation.is_none() && body.require_principal_token.is_none() {
        return Err(bad_request("at least one policy field required"));
    }
    let claimed = actor_or_default(body.actor.as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.policy.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let has_token = headers.get(PRINCIPAL_TOKEN_HEADER).is_some();
    let active_tokens: i64 = sqlx::query_scalar(r#"SELECT count(*) FROM company_principal_tokens t WHERE t.company_id=$1 AND t.status='active' AND (t.expires_at IS NULL OR t.expires_at>now()) AND ((t.principal_kind='company_agent' AND EXISTS (SELECT 1 FROM company_agents a WHERE a.company_id=$1 AND a.id=t.principal_id AND a.status='active')) OR (t.principal_kind='agent_binding' AND EXISTS (SELECT 1 FROM agent_bindings b WHERE b.company_id=$1 AND b.id=t.principal_id AND b.status='active')))"#)
        .bind(company_id).fetch_one(&mut *tx).await.map_err(|e| db_err("work_package_api.policy.tokens", e))?;
    let bootstrap_enable =
        !has_token && active_tokens == 0 && body.require_principal_token == Some(true);
    if !has_token && !bootstrap_enable {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"principal token required for policy changes"})),
        ));
    }
    let (actor, auth) =
        work_package_admin_principal_tx(&mut tx, company_id, &headers, &claimed).await?;
    // Resolve the admin's registry id rather than just asserting the boolean:
    // the definer routine re-checks owner/admin standing itself, so the
    // identity has to travel with the request.
    let actor_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL")
        .bind(company_id).bind(&actor).fetch_optional(&mut *tx).await.map_err(|e| db_err("work_package_api.policy.admin", e))?;
    let Some(actor_id) = actor_id else {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"active owner/admin principal required for policy changes"})),
        ));
    };
    sqlx::query("SELECT company_work_package_policy_set($1,$2,$3,$4)")
        .bind(company_id)
        .bind(actor_id)
        .bind(body.enforce_delegation)
        .bind(body.require_principal_token)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("work_package_api.policy.update", e))?;
    let policy = policy_payload(&mut tx, company_id).await?;
    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth_ref(&auth))
            .await
            .map_err(|e| db_err("work_package_api.policy.governance", e))?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_POLICY_CHANGE,
        "company",
        &company_id.to_string(),
        with_governance(json!({"policy":policy}), &governance),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.policy.commit", e))?;
    Ok(Json(
        json!({"ok":true,"policy":policy,"persisted":{"governance_receipt":RECEIPT_POLICY_CHANGE},"governance":governance}),
    ))
}

/// Issue a per-principal authentication token. The plaintext token is returned
/// exactly once; only its SHA-256 hash is stored. Issuance is itself a
/// governed action — the receipt records who minted authority for whom (never
/// the token itself).
async fn issue_principal_token(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PrincipalTokenBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let allow_owner_recovery = std::env::var("HSM_COMPANY_OS_ALLOW_OWNER_RECOVERY")
        .ok()
        .as_deref()
        == Some("1");
    issue_principal_token_with_owner_recovery(
        State(st),
        Path(company_id),
        headers,
        Json(body),
        allow_owner_recovery,
    )
    .await
}

async fn issue_principal_token_with_owner_recovery(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PrincipalTokenBody>,
    allow_owner_recovery: bool,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let principal = body.principal.trim();
    if principal.is_empty() {
        return Err(bad_request("principal required"));
    }
    let expires_hours = body.expires_in_hours.map(|h| h.clamp(1, 24 * 90));
    let actor = actor_or_default(body.actor.as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.principal_token.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let active_admin_count = usable_admin_token_count_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("work_package_api.principal.bootstrap", e))?;

    // Legacy/imported companies can predate atomic Company Passport authority
    // bootstrap and therefore contain neither an owner row nor any usable
    // principal credential. Keep recovery on the existing root-transport-only
    // issuance route, and make it exact: tokenless owner self-issuance only,
    // only while no usable admin credential exists. The shared bootstrap helper
    // takes the tenant lock again, rejects any live token, seeds the owner,
    // explicit tenant scopes, show-once credential, and receipt atomically.
    if active_admin_count == 0
        && caller_token_hash(&headers).is_none()
        && principal == "owner"
        && actor == "owner"
    {
        let recovery = bootstrap_owner_principal_in_tx(&mut tx, company_id, true)
            .await
            .map_err(|e| db_err("work_package_api.principal_token.owner_recovery", e))?;
        if recovery["seeded"] == true {
            // Genuine owner-less recovery is the only tokenless tenant-authority
            // mint in this route, so it requires an explicit operator opt-in.
            // The seed (and its governance receipt) rolls back with the
            // transaction when the flag is absent. A company that already has
            // an owner/admin falls through to the normal first-token bootstrap
            // below and is not gated here.
            if recovery["owner_seeded"] == true && !allow_owner_recovery {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "owner recovery for a company with no owner/admin requires \
                                  HSM_COMPANY_OS_ALLOW_OWNER_RECOVERY=1"
                    })),
                ));
            }
            let recovered_token = recovery["principal_token"].as_str().ok_or_else(|| {
                db_err(
                    "work_package_api.principal_token.owner_recovery.token",
                    sqlx::Error::RowNotFound,
                )
            })?;
            let token_id = recovery["token_id"].as_str().ok_or_else(|| {
                db_err(
                    "work_package_api.principal_token.owner_recovery.id",
                    sqlx::Error::RowNotFound,
                )
            })?;
            let expires_at = recovery["expires_at"].clone();
            tx.commit()
                .await
                .map_err(|e| db_err("work_package_api.principal_token.owner_recovery.commit", e))?;
            return Ok(Json(json!({
                "ok": true,
                "schema": "hsm.company_os.work_package_api.principal_token.v1",
                "token": recovered_token,
                "token_id": token_id,
                "principal": "owner",
                "expires_at": expires_at,
                "usage": format!("send as `{PRINCIPAL_TOKEN_HEADER}` header; the token is shown once and only its hash is stored"),
                "persisted": { "governance_receipt": RECEIPT_PRINCIPAL_TOKEN },
            })));
        }
    }

    if !principal_is_active_tx(&mut tx, company_id, principal)
        .await
        .map_err(|e| db_err("work_package_api.principal.active", e))?
    {
        return Err(bad_request(
            "principal must resolve to an active company agent or binding",
        ));
    }
    let (issuer, issuer_auth) =
        work_package_admin_principal_tx(&mut tx, company_id, &headers, &actor).await?;
    let issuer_admin: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)")
        .bind(company_id).bind(&issuer).fetch_one(&mut *tx).await.map_err(|e| db_err("work_package_api.principal.admin", e))?;
    if !issuer_admin || (active_admin_count == 0 && issuer != principal) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"first-token bootstrap must be self-issued by an active owner/admin; later issuance requires an authenticated owner/admin"}),
            ),
        ));
    }
    // A credential that acts as an owner carries owner authority, so minting
    // one for someone else's owner principal is member-reserved.
    if issuer != principal
        && super::agent_oversight::is_active_human_owner_tx(&mut tx, company_id, principal)
            .await
            .map_err(|e| db_err("work_package_api.principal.owner_target", e))?
        && !super::agent_oversight::is_active_human_owner_tx(&mut tx, company_id, &issuer)
            .await
            .map_err(|e| db_err("work_package_api.principal.owner_issuer", e))?
    {
        let refusal =
            super::agent_oversight::owner_required("issuing a credential for an owner principal");
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &issuer,
            "principal_token_issue_refused",
            "principal_token",
            principal.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let governance = governance_context_tx(&mut tx, company_id, &issuer, "*", Some(&issuer_auth))
        .await
        .map_err(|e| db_err("work_package_api.principal_token.governance", e))?;
    let (principal_kind, principal_id) = principal_identity_ref_tx(&mut tx, company_id, principal)
        .await
        .map_err(|e| db_err("work_package_api.principal.identity_ref", e))?
        .ok_or_else(|| {
            bad_request("principal must resolve to an active immutable registry identity")
        })?;
    let token = mint_principal_token();
    let token_hash = hash_principal_token(&token);
    let row = if let Some(caller_hash) = caller_token_hash(&headers) {
        sqlx::query(
            "SELECT id, expires_at FROM company_principal_token_issue_authenticated($1,$2,$3,$4::bigint,$5,$6,$7,$8)",
        )
        .bind(company_id)
        .bind(principal)
        .bind(&token_hash)
        .bind(expires_hours)
        .bind(&issuer)
        .bind(principal_kind)
        .bind(principal_id)
        .bind(caller_hash)
        .fetch_one(&mut *tx)
        .await
    } else {
        // The only tokenless path is the first-owner recovery bootstrap.  The
        // database wrapper rejects this call once any active credential exists.
        sqlx::query(
            "SELECT id, expires_at FROM company_principal_token_issue($1,$2,$3,$4::bigint,$5,$6,$7)",
        )
        .bind(company_id)
        .bind(principal)
        .bind(&token_hash)
        .bind(expires_hours)
        .bind(&issuer)
        .bind(principal_kind)
        .bind(principal_id)
        .fetch_one(&mut *tx)
        .await
    }
    .map_err(|e| db_err("work_package_api.principal_token.insert", e))?;
    let token_id = row.get::<Uuid, _>("id");
    let expires_at = row.get::<Option<String>, _>("expires_at");
    insert_governance_tx(
        &mut tx,
        company_id,
        &issuer,
        RECEIPT_PRINCIPAL_TOKEN,
        "principal_token",
        &token_id.to_string(),
        with_governance(
            json!({
                "principal": principal,
                "token_id": token_id,
                "expires_at": expires_at,
            }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.principal_token.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.principal_token.v1",
        "token": token,
        "token_id": token_id,
        "principal": principal,
        "expires_at": expires_at,
        "usage": format!("send as `{PRINCIPAL_TOKEN_HEADER}` header; the token is shown once and only its hash is stored"),
        "persisted": { "governance_receipt": RECEIPT_PRINCIPAL_TOKEN },
    })))
}

/// Governance auto-bootstrap for a freshly created company: seed an active
/// `owner` agent and self-issue its first principal token so the fail-closed
/// governance flow never dead-ends on empty seed data. Mirrors the manual
/// first-token bootstrap in `issue_principal_token` — same receipt shape, same
/// hash-only storage — and the plaintext token appears exactly once, in the
/// company-creation response. Skips (returning `seeded: false`) when the
/// company already has an owner/admin or an active token, so re-imports and
/// onboarding replays cannot mint surprise authority.
#[cfg(test)]
pub(crate) async fn bootstrap_owner_principal(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    mint_token: bool,
) -> Result<Value, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let result = bootstrap_owner_principal_in_tx(&mut tx, company_id, mint_token).await?;
    tx.commit().await?;
    Ok(result)
}

/// Transaction-scoped form used by company-creation lanes. Keeping the company
/// row and its first verifiable identity in one transaction prevents a failed
/// authority bootstrap from committing an identity-less tenant.
pub(crate) async fn bootstrap_owner_principal_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    mint_token: bool,
) -> Result<Value, sqlx::Error> {
    const OWNER: &str = "owner";
    // This helper is used by several company-creation/import transactions.
    // Bind the signed context here as a defense-in-depth guarantee as well as
    // at each insertion boundary: the authority triggers must never depend on
    // a caller-writable GUC or a superuser-only bypass.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;

    let has_owner: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND role='owner')",
    )
    .bind(company_id)
    .bind(OWNER)
    .fetch_one(&mut **tx)
    .await?;
    let active_tokens: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_principal_tokens t WHERE t.company_id=$1 AND t.status='active' AND (t.expires_at IS NULL OR t.expires_at>now()) AND ((t.principal_kind='company_agent' AND EXISTS (SELECT 1 FROM company_agents a WHERE a.company_id=$1 AND a.id=t.principal_id AND a.status='active')) OR (t.principal_kind='agent_binding' AND EXISTS (SELECT 1 FROM agent_bindings b WHERE b.company_id=$1 AND b.id=t.principal_id AND b.status='active')))"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    if active_tokens > 0 {
        return Ok(
            json!({ "seeded": false, "owner_seeded": false, "reason": "company already has an active principal token" }),
        );
    }

    if !has_owner {
        // SECURITY DEFINER (hsm-7pr8 slice 4): privileged roles cannot be
        // written directly by the runtime role.
        sqlx::query("SELECT company_agent_seed_owner($1,$2)")
            .bind(company_id)
            .bind(OWNER)
            .execute(&mut **tx)
            .await?;
    }
    let owner_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND role='owner'",
    ).bind(company_id).bind(OWNER).fetch_one(&mut **tx).await?;

    // Callers that cannot surface a show-once token (batch imports) seed only
    // the owner agent: minting a token nobody can read would block the manual
    // self-issue bootstrap (it refuses while an active token exists).
    if !mint_token {
        return Ok(json!({
            "seeded": !has_owner,
            "owner_seeded": !has_owner,
            "owner_principal": OWNER,
            "principal_token": Value::Null,
            "note": "owner agent ensured; mint the first token via the Governance panel",
        }));
    }

    // A newly issued owner credential must be usable under the normal
    // fail-closed local policy without acquiring authority over global
    // control-plane objects. Seed every explicit tenant scope; `*` is reserved
    // for the separately configured platform principal and is never
    // self-grantable through company bootstrap or tenant delegation APIs.
    sqlx::query("SELECT company_work_package_policy_bootstrap($1,$2)")
        .bind(company_id)
        .bind(owner_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT company_delegation_expire_sweep($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    let tenant_scopes = known_scopes()
        .iter()
        .copied()
        .filter(|scope| *scope != SCOPE_ANY)
        .collect::<Vec<_>>();
    sqlx::query("SELECT company_delegation_bootstrap_seed($1,$2,$3,$4::text[],$5)")
        .bind(company_id)
        .bind(OWNER)
        .bind(owner_id)
        .bind(&tenant_scopes)
        .bind(SqlxJson(
            json!({ "created_by": "company_creation_bootstrap" }),
        ))
        .execute(&mut **tx)
        .await?;

    let token = mint_principal_token();
    let auth = json!({ "auth_mode": "root_transport_bootstrap" });
    let governance =
        governance_context_tx(tx, company_id, OWNER, SCOPE_POLICY, Some(&auth)).await?;
    let row = sqlx::query(
        "SELECT id, expires_at FROM company_principal_token_issue($1,$2,$3,720::bigint,$2,'company_agent',$4)",
    )
    .bind(company_id)
    .bind(OWNER)
    .bind(hash_principal_token(&token))
    .bind(owner_id)
    .fetch_one(&mut **tx)
    .await?;
    let token_id = row.get::<Uuid, _>("id");
    let expires_at = row.get::<Option<String>, _>("expires_at");
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, $3, $4, $5, $6, 'system')"#,
    )
    .bind(company_id)
    .bind(OWNER)
    .bind(RECEIPT_PRINCIPAL_TOKEN)
    .bind("principal_token")
    .bind(token_id.to_string())
    .bind(SqlxJson(with_governance(
        json!({
            "principal": OWNER,
            "token_id": token_id,
            "expires_at": expires_at,
            "seeded_by": "company_creation_bootstrap",
        }),
        &governance,
    )))
    .execute(&mut **tx)
    .await?;

    Ok(json!({
        "seeded": true,
        "owner_seeded": !has_owner,
        "owner_principal": OWNER,
        "principal_token": token,
        "token_id": token_id,
        "expires_at": expires_at,
        "note": format!("shown once — send as `{PRINCIPAL_TOKEN_HEADER}` header; only the hash is stored"),
    }))
}

/// List principal tokens (metadata only — hashes are never returned).
async fn list_principal_tokens(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<LifecycleListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.principal_token.list.begin", e))?;
    let limit = q.limit.unwrap_or(100).clamp(1, 200);
    let rows = sqlx::query(
        r#"SELECT id, principal, status, created_by,
                  expires_at::text AS expires_at,
                  last_used_at::text AS last_used_at,
                  created_at::text AS created_at, revoked_at::text AS revoked_at,
                  revoked_by, revocation_reason, rotated_from
           FROM company_principal_tokens t
           WHERE company_id = $1 AND ($2::uuid IS NULL OR (t.created_at,t.id) <
             (SELECT c.created_at,c.id FROM company_principal_tokens c WHERE c.company_id=$1 AND c.id=$2))
           ORDER BY created_at DESC, id DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(q.cursor)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.principal_token.list", e))?;
    let tokens: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "principal": row.get::<String, _>("principal"),
                "status": row.get::<String, _>("status"),
                "created_by": row.get::<String, _>("created_by"),
                "expires_at": row.get::<Option<String>, _>("expires_at"),
                "last_used_at": row.get::<Option<String>, _>("last_used_at"),
                "created_at": row.get::<String, _>("created_at"),
                "revoked_at": row.get::<Option<String>, _>("revoked_at"),
                "revoked_by": row.get::<Option<String>, _>("revoked_by"),
                "revocation_reason": row.get::<Option<String>, _>("revocation_reason"),
                "rotated_from": row.get::<Option<Uuid>, _>("rotated_from"),
            })
        })
        .collect();
    let next_cursor = (tokens.len() as i64 == limit)
        .then(|| tokens.last().and_then(|v| v["id"].as_str()))
        .flatten();
    let usable_admin_token_count: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_principal_tokens t
           JOIN company_agents a ON a.company_id=t.company_id AND a.id=t.principal_id
           WHERE t.company_id=$1 AND t.status='active'
             AND (t.expires_at IS NULL OR t.expires_at>now())
             AND t.principal_kind='company_agent' AND a.status='active'
             AND lower(a.role) IN ('owner','admin')"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.principal_token.admin_count", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.principal_token.list.commit", e))?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.principal_token_list.v1",
        "tokens": tokens,
        "next_cursor": next_cursor,
        "usable_admin_token_count": usable_admin_token_count,
    })))
}

/// Enrol a public key so a principal can sign the events attributed to them
/// (bead `hsm-collab-layer-trustworthy-core-eoqe.3`, tier 1).
///
/// This is what lets a **human** produce an attributable approval. Before it,
/// a HITL record was a row the server wrote, so it was only ever as trustworthy
/// as the server; a signature the server cannot produce is what changes that.
///
/// Only the public half is ever sent. Private key custody is the holder's:
/// `hsm_hygiene generate-verifier-key` writes one and refuses to place it
/// inside the agent-writable home, which is what keeps it out of reach of the
/// agents' own file tools.
///
/// Owner/admin gated on purpose. Enrolling a key mints the ability to author
/// events as `principal`, so a self-service route would let anyone holding any
/// token manufacture an identity. `created_by` records who enrolled it.
#[derive(Deserialize)]
struct SigningKeyBody {
    principal: String,
    /// `company_agent` | `human` | `service`.
    principal_kind: String,
    public_key_base64: String,
    #[serde(default)]
    expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    rotated_from: Option<Uuid>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Deserialize)]
struct SigningKeyRevokeBody {
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    /// Repudiates the key's PAST signatures too, so it is for suspected
    /// exfiltration — not for ordinary rotation.
    #[serde(default)]
    compromised: Option<bool>,
}

async fn register_signing_key_route(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<SigningKeyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let principal = body.principal.trim();
    if principal.is_empty() {
        return Err(bad_request("principal is required"));
    }
    if !matches!(
        body.principal_kind.as_str(),
        "company_agent" | "human" | "service"
    ) {
        return Err(bad_request(
            "principal_kind must be company_agent, human, or service",
        ));
    }
    let claimed = actor_or_default(body.actor.as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.signing_key.begin", e))?;
    let (actor, auth) = signing_key_admin_guard_tx(&mut tx, company_id, &headers, &claimed).await?;

    // Resolve the identity the key will be bound to, so attribution points at a
    // registry row rather than at a free-text label. Humans need not exist in
    // company_agents, so a missing identity is not an error for them.
    let principal_id: Option<Uuid> = if body.principal_kind == "company_agent" {
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
        )
        .bind(company_id)
        .bind(principal)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| db_err("work_package_api.signing_key.identity", e))?;
        if found.is_none() {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({"error":"no active company agent with that name"})),
            ));
        }
        found
    } else {
        None
    };

    let (id, key_id) = super::event_signatures::register_signing_key_tx(
        &mut tx,
        company_id,
        principal,
        &body.principal_kind,
        principal_id,
        body.public_key_base64.trim(),
        &actor,
        body.expires_at,
        body.rotated_from,
    )
    .await
    .map_err(|e| match e {
        super::event_signatures::SignatureError::Malformed(what) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("unusable key material: {what}") })),
        ),
        super::event_signatures::SignatureError::Db(db) => {
            if db
                .as_database_error()
                .is_some_and(|d| d.is_unique_violation())
            {
                (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "signing key rejected: already registered" })),
                )
            } else {
                db_err("work_package_api.signing_key.register", db)
            }
        }
        other => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": other.to_string() })),
        ),
    })?;

    let governance = governance_context_tx(
        &mut tx,
        company_id,
        &actor,
        SCOPE_SIGNING_KEYS,
        auth_ref(&auth),
    )
    .await
    .map_err(|e| db_err("work_package_api.signing_key.governance", e))?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_SIGNING_KEY_REGISTER,
        "signing_key",
        &key_id,
        // The public key is deliberately in the receipt: it is public, and an
        // auditor needs it to reproduce what was enrolled for whom.
        with_governance(
            json!({
                "principal": principal,
                "principal_kind": body.principal_kind,
                "public_key_base64": body.public_key_base64.trim(),
                "expires_at": body.expires_at,
                "rotated_from": body.rotated_from,
            }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.signing_key.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "id": id,
        "key_id": key_id,
        "principal": principal,
        "principal_kind": body.principal_kind,
        "governance": governance,
    })))
}

async fn revoke_signing_key_route(
    State(st): State<ConsoleState>,
    Path((company_id, key_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    body: Option<Json<SigningKeyRevokeBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let body = body.map(|Json(b)| b);
    let claimed = actor_or_default(body.as_ref().and_then(|b| b.actor.as_deref()));
    let compromised = body.as_ref().and_then(|b| b.compromised).unwrap_or(false);
    let reason = body
        .as_ref()
        .and_then(|b| b.reason.as_deref())
        .unwrap_or("operator revocation");

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.signing_key_revoke.begin", e))?;
    let (actor, auth) = signing_key_admin_guard_tx(&mut tx, company_id, &headers, &claimed).await?;

    let revoked = super::event_signatures::revoke_signing_key_tx(
        &mut tx,
        company_id,
        &key_id,
        &actor,
        reason,
        compromised,
    )
    .await
    .map_err(|e| db_err("work_package_api.signing_key_revoke.update", sqlx_of(e)))?;
    if !revoked {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"signing key not found or already revoked"})),
        ));
    }

    let governance = governance_context_tx(
        &mut tx,
        company_id,
        &actor,
        SCOPE_SIGNING_KEYS,
        auth_ref(&auth),
    )
    .await
    .map_err(|e| db_err("work_package_api.signing_key_revoke.governance", e))?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_SIGNING_KEY_REVOKE,
        "signing_key",
        &key_id,
        with_governance(
            json!({ "reason": redact_text(reason), "compromised": compromised }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.signing_key_revoke.commit", e))?;

    Ok(Json(json!({
        "ok": true,
        "key_id": key_id,
        "compromised": compromised,
        "governance": governance,
    })))
}

/// `db_err` wants a `sqlx::Error`; signature errors that reach here are always
/// the database variant because the key-id lookup is the only fallible step.
fn sqlx_of(e: super::event_signatures::SignatureError) -> sqlx::Error {
    match e {
        super::event_signatures::SignatureError::Db(db) => db,
        other => sqlx::Error::Protocol(other.to_string()),
    }
}

async fn revoke_principal_token(
    State(st): State<ConsoleState>,
    Path((company_id, token_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Option<Json<LifecycleActorBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claimed = actor_or_default(body.and_then(|Json(b)| b.actor).as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.token_revoke.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let row = sqlx::query(
        r#"SELECT COALESCE(
                    CASE token.principal_kind
                        WHEN 'company_agent' THEN agent.name
                        WHEN 'agent_binding' THEN binding.label
                    END,
                    token.principal
                ) AS principal
             FROM company_principal_tokens token
             LEFT JOIN company_agents agent
               ON agent.company_id=token.company_id AND agent.id=token.principal_id
              AND agent.status='active' AND token.principal_kind='company_agent'
             LEFT JOIN agent_bindings binding
               ON binding.company_id=token.company_id AND binding.id=token.principal_id
              AND binding.status='active' AND token.principal_kind='agent_binding'
            WHERE token.company_id=$1 AND token.id=$2"#,
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.token_revoke.lookup", e))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"principal token not found"})),
        )
    })?;
    let principal = row.get::<String, _>("principal");
    let (actor, auth) =
        work_package_lifecycle_guard_tx(&mut tx, company_id, &headers, &claimed, &principal)
            .await?;
    let caller_hash = caller_token_hash(&headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"an authenticated principal token is required for authority lifecycle mutation"})),
        )
    })?;
    let changed: i64 =
        sqlx::query_scalar("SELECT company_principal_token_revoke_authenticated($1,$2,$3,NULL,$4)")
            .bind(company_id)
            .bind(token_id)
            .bind(&actor)
            .bind(caller_hash)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("work_package_api.token_revoke.update", e))?;
    if changed == 0 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"principal token is not active"})),
        ));
    }
    let governance = governance_context_tx(
        &mut tx,
        company_id,
        &actor,
        // Match the scope actually enforced by lock_mutation_authority_tx
        // above (SCOPE_POLICY): a scope outside known_scopes() can never have
        // a real delegation, which permanently degenerates this field.
        SCOPE_POLICY,
        auth_ref(&auth),
    )
    .await
    .map_err(|e| db_err("work_package_api.token_revoke.governance", e))?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_PRINCIPAL_TOKEN_REVOKE,
        "principal_token",
        &token_id.to_string(),
        with_governance(
            json!({"token_id":token_id,"principal":principal,"status":"revoked"}),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.token_revoke.commit", e))?;
    Ok(Json(
        json!({"ok":true,"token_id":token_id,"status":"revoked","persisted":{"governance_receipt":RECEIPT_PRINCIPAL_TOKEN_REVOKE}}),
    ))
}

async fn rotate_principal_token(
    State(st): State<ConsoleState>,
    Path((company_id, token_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Option<Json<LifecycleActorBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claimed = actor_or_default(body.and_then(|Json(b)| b.actor).as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.token_rotate.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    // Locks the row so a concurrent rotate or revoke cannot interleave, and
    // drives the 404. The rotated token's identity columns are no longer read
    // here: `company_principal_token_rotate` re-reads them itself.
    // SECURITY DEFINER: FOR UPDATE needs UPDATE privilege, revoked from the
    // runtime role by hsm-7pr8 slice 2.
    let principal = sqlx::query_scalar::<_, Option<String>>(
        "SELECT company_principal_token_lock_for_rotation($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.token_rotate.lookup", e))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active principal token not found"})),
        )
    })?;
    let (actor, auth) =
        work_package_lifecycle_guard_tx(&mut tx, company_id, &headers, &claimed, &principal)
            .await?;
    let token = mint_principal_token();
    let authenticated_token_id = auth
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let rotated_authenticated_token = authenticated_token_id == Some(token_id);
    // The routine derives the new token's principal, kind, identity and expiry
    // from the rotated row itself, so rotation cannot be redirected to a
    // different principal even by a caller that holds only EXECUTE.
    let caller_hash = caller_token_hash(&headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"an authenticated principal token is required for authority lifecycle mutation"})),
        )
    })?;
    let new_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_principal_token_rotate_authenticated($1,$2,$3,$4,$5)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(hash_principal_token(&token))
    .bind(&actor)
    .bind(caller_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.token_rotate.insert", e))?;
    let governance = governance_context_tx(
        &mut tx,
        company_id,
        &actor,
        // Match the scope actually enforced by lock_mutation_authority_tx
        // above (SCOPE_POLICY): a scope outside known_scopes() can never have
        // a real delegation, which permanently degenerates this field.
        SCOPE_POLICY,
        auth_ref(&auth),
    )
    .await
    .map_err(|e| db_err("work_package_api.token_rotate.governance", e))?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_PRINCIPAL_TOKEN_ROTATE,
        "principal_token",
        &new_id.to_string(),
        with_governance(
            json!({"old_token_id":token_id,"token_id":new_id,"principal":principal}),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.token_rotate.commit", e))?;
    Ok(Json(
        json!({"ok":true,"token":token,"token_id":new_id,"rotated_from":token_id,"principal":principal,"rotated_authenticated_token":rotated_authenticated_token,"authenticated_token_id":authenticated_token_id,"persisted":{"governance_receipt":RECEIPT_PRINCIPAL_TOKEN_ROTATE}}),
    ))
}

async fn revoke_delegation(
    State(st): State<ConsoleState>,
    Path((company_id, delegation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Option<Json<LifecycleActorBody>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claimed = actor_or_default(body.and_then(|Json(b)| b.actor).as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.delegation_revoke.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let row = sqlx::query(
        r#"SELECT COALESCE(
                    CASE delegation.grantor_kind
                        WHEN 'company_agent' THEN agent.name
                        WHEN 'agent_binding' THEN binding.label
                    END,
                    delegation.grantor
                ) AS grantor,
                delegation.grantee,
                delegation.action_scope
             FROM company_delegations delegation
             LEFT JOIN company_agents agent
               ON agent.company_id=delegation.company_id AND agent.id=delegation.grantor_id
              AND agent.status='active' AND delegation.grantor_kind='company_agent'
             LEFT JOIN agent_bindings binding
               ON binding.company_id=delegation.company_id AND binding.id=delegation.grantor_id
              AND binding.status='active' AND delegation.grantor_kind='agent_binding'
            WHERE delegation.company_id=$1 AND delegation.id=$2"#,
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.delegation_revoke.lookup", e))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"delegation not found"})),
        )
    })?;
    let grantor = row.get::<String, _>("grantor");
    let grantee = row.get::<String, _>("grantee");
    let scope = row.get::<String, _>("action_scope");
    let (actor, auth) =
        work_package_lifecycle_guard_tx(&mut tx, company_id, &headers, &claimed, &grantor).await?;
    let caller_hash = caller_token_hash(&headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"an authenticated principal token is required for authority lifecycle mutation"})),
        )
    })?;
    let changed: i64 =
        sqlx::query_scalar("SELECT company_delegation_revoke_authenticated($1,$2,$3,NULL,$4)")
            .bind(company_id)
            .bind(delegation_id)
            .bind(&actor)
            .bind(caller_hash)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("work_package_api.delegation_revoke.update", e))?;
    if changed == 0 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"delegation is not active"})),
        ));
    }
    let governance = governance_context_tx(&mut tx, company_id, &actor, &scope, auth_ref(&auth))
        .await
        .map_err(|e| db_err("work_package_api.delegation_revoke.governance", e))?;
    insert_governance_tx(&mut tx, company_id, &actor, RECEIPT_DELEGATION_REVOKE, "delegation", &delegation_id.to_string(), with_governance(json!({"delegation_id":delegation_id,"grantor":grantor,"grantee":grantee,"action_scope":scope,"status":"revoked"}), &governance)).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.delegation_revoke.commit", e))?;
    Ok(Json(
        json!({"ok":true,"delegation_id":delegation_id,"status":"revoked","persisted":{"governance_receipt":RECEIPT_DELEGATION_REVOKE}}),
    ))
}

/// List full delegation lifecycle history. `effective` distinguishes grants
/// usable now without hiding revoked or expired authority from operators.
/// Like `company_active_delegation`, it never counts a model-backed grantor
/// as owner/admin (review finding AG-3), and it honours a human root only
/// through `company_human_cli_delegation_root_is_live` or
/// `company_human_desktop_delegation_root_is_live`.
async fn list_delegations(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<LifecycleListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.delegation.list.begin", e))?;
    let limit = q.limit.unwrap_or(100).clamp(1, 200);
    let rows = sqlx::query(
        r#"SELECT id, grantor, grantee, action_scope, status,
                  (status='active' AND expires_at > now()
                   AND ((grantor_kind='company_agent' AND EXISTS (SELECT 1 FROM company_agents ga WHERE ga.id=d.grantor_id AND ga.company_id=d.company_id AND ga.status='active' AND lower(ga.role) IN ('owner','admin') AND ga.adapter_type IS NULL))
                     OR company_human_cli_delegation_root_is_live(d.company_id, d.id)
                     OR company_human_desktop_delegation_root_is_live(d.company_id, d.id))
                  AND ((grantee_kind='company_agent' AND EXISTS (SELECT 1 FROM company_agents ge WHERE ge.id=d.grantee_id AND ge.company_id=d.company_id AND ge.status='active'))
                     OR (grantee_kind='agent_binding' AND EXISTS (SELECT 1 FROM agent_bindings gb WHERE gb.id=d.grantee_id AND gb.company_id=d.company_id AND gb.status='active'))
                     OR (grantee_kind='human_membership' AND EXISTS (
                          SELECT 1 FROM company_human_memberships gm
                          JOIN human_identities gh ON gh.id=gm.human_identity_id AND gh.status='active'
                          JOIN company_device_authorizations ga ON ga.company_id=gm.company_id
                            AND ga.membership_id=gm.id AND ga.status='active'
                            AND (ga.expires_at IS NULL OR ga.expires_at>clock_timestamp())
                          JOIN human_devices gd ON gd.id=ga.device_id
                            AND gd.human_identity_id=gm.human_identity_id AND gd.status='active'
                          WHERE gm.id=d.grantee_id AND gm.company_id=d.company_id
                            AND gm.status='active' AND gm.role IN ('owner','admin','member'))))) AS effective,
                  expires_at::text AS expires_at, created_at::text AS created_at,
                  revoked_at::text AS revoked_at, revoked_by, revocation_reason
           FROM company_delegations d
           WHERE company_id = $1 AND ($2::uuid IS NULL OR (d.created_at,d.id) <
             (SELECT c.created_at,c.id FROM company_delegations c WHERE c.company_id=$1 AND c.id=$2))
           ORDER BY created_at DESC, id DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(q.cursor)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.delegation.list", e))?;
    let delegations: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "grantor": row.get::<String, _>("grantor"),
                "grantee": row.get::<String, _>("grantee"),
                "action_scope": row.get::<String, _>("action_scope"),
                "status": row.get::<String, _>("status"),
                "expires_at": row.get::<Option<String>, _>("expires_at"),
                "created_at": row.get::<String, _>("created_at"),
                "revoked_at": row.get::<Option<String>, _>("revoked_at"),
                "revoked_by": row.get::<Option<String>, _>("revoked_by"),
                "revocation_reason": row.get::<Option<String>, _>("revocation_reason"),
                "effective": row.get::<bool, _>("effective"),
            })
        })
        .collect();
    let next_cursor = (delegations.len() as i64 == limit)
        .then(|| delegations.last().and_then(|v| v["id"].as_str()))
        .flatten();
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.delegation.list.commit", e))?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.delegation_list.v1",
        "delegations": delegations,
        "next_cursor": next_cursor,
    })))
}

/// List immutable, tenant-scoped warnings emitted by the supervised expiry
/// sweep. Operators act on the delegation ledger; alerts and their receipts
/// remain append-only evidence.
async fn list_delegation_expiry_alerts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<LifecycleListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.delegation_expiry_alerts.begin", e))?;
    let limit = q.limit.unwrap_or(100).clamp(1, 200);
    let rows = sqlx::query(
        r#"SELECT alerts.id, alerts.delegation_id, alerts.grantor, alerts.grantee, alerts.action_scope,
                  grantor_kind, grantor_id, grantee_kind, grantee_id,
                  alerts.expires_at::text AS expires_at, alerts.threshold_seconds,
                  alerts.remaining_seconds, alerts.as_of::text AS as_of,
                  alerts.created_at::text AS created_at,
                  EXISTS (
                      SELECT 1
                        FROM company_active_delegation($1, alerts.grantee, alerts.action_scope, false) active
                       WHERE active.id = alerts.delegation_id
                  ) AS actionable
             FROM company_delegation_expiry_alerts alerts
            WHERE alerts.company_id = $1
              AND ($2::uuid IS NULL OR (alerts.created_at,alerts.id) <
                   (SELECT created_at,id FROM company_delegation_expiry_alerts
                     WHERE company_id=$1 AND id=$2))
            ORDER BY alerts.created_at DESC, alerts.id DESC
            LIMIT $3"#,
    )
    .bind(company_id)
    .bind(q.cursor)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.delegation_expiry_alerts.list", e))?;
    let alerts: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "delegation_id": row.get::<Uuid, _>("delegation_id"),
                "grantor": row.get::<String, _>("grantor"),
                "grantee": row.get::<String, _>("grantee"),
                "action_scope": row.get::<String, _>("action_scope"),
                "grantor_kind": row.get::<String, _>("grantor_kind"),
                "grantor_id": row.get::<Uuid, _>("grantor_id"),
                "grantee_kind": row.get::<String, _>("grantee_kind"),
                "grantee_id": row.get::<Uuid, _>("grantee_id"),
                "expires_at": row.get::<String, _>("expires_at"),
                "threshold_seconds": row.get::<i64, _>("threshold_seconds"),
                "remaining_seconds": row.get::<i64, _>("remaining_seconds"),
                "as_of": row.get::<String, _>("as_of"),
                "created_at": row.get::<String, _>("created_at"),
                "actionable": row.get::<bool, _>("actionable"),
            })
        })
        .collect();
    let next_cursor = (alerts.len() as i64 == limit)
        .then(|| alerts.last().and_then(|v| v["id"].as_str()))
        .flatten();
    tx.commit()
        .await
        .map_err(|e| db_err("work_package_api.delegation_expiry_alerts.commit", e))?;
    Ok(Json(
        json!({"ok": true, "schema": "hsm.company_os.work_package_api.delegation_expiry_alert_list.v1", "alerts": alerts, "next_cursor": next_cursor}),
    ))
}

/// Read the tenant's configured delegation-expiry warning windows.  The
/// default 24-hour window is materialized by the supervised sweep, so an
/// empty result before the first tick is still a valid conservative state.
async fn list_delegation_expiry_warning_windows(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| {
            db_err(
                "work_package_api.delegation_expiry_warning_windows.begin",
                e,
            )
        })?;
    let rows = sqlx::query(
        "SELECT threshold_seconds, created_at::text AS created_at FROM company_delegation_expiry_warning_windows WHERE company_id=$1 ORDER BY threshold_seconds",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.delegation_expiry_warning_windows.list", e))?;
    let windows: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "threshold_seconds": row.get::<i64, _>("threshold_seconds"),
                "created_at": row.get::<String, _>("created_at"),
            })
        })
        .collect();
    tx.commit().await.map_err(|e| {
        db_err(
            "work_package_api.delegation_expiry_warning_windows.commit",
            e,
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.delegation_expiry_warning_window_list.v1",
        "windows": windows,
        "default_threshold_seconds": 86400,
    })))
}

/// Owner/admin-only configuration for one company-scoped warning threshold.
/// The database definer routine repeats the identity and cardinality checks;
/// this handler adds the authenticated governance receipt and tenant lock.
async fn patch_delegation_expiry_warning_window(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<DelegationExpiryWarningWindowPatch>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claimed = actor_or_default(body.actor.as_deref());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("work_package_api.delegation_expiry_warning_window.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let (actor, auth) =
        work_package_admin_principal_tx(&mut tx, company_id, &headers, &claimed).await?;
    let actor_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.delegation_expiry_warning_window.admin", e))?;
    sqlx::query("SELECT company_delegation_expiry_warning_window_set($1,$2,$3,$4)")
        .bind(company_id)
        .bind(actor_id)
        .bind(body.threshold_seconds)
        .bind(body.enabled)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            db_err(
                "work_package_api.delegation_expiry_warning_window.update",
                e,
            )
        })?;
    let rows = sqlx::query(
        "SELECT threshold_seconds FROM company_delegation_expiry_warning_windows WHERE company_id=$1 ORDER BY threshold_seconds",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("work_package_api.delegation_expiry_warning_window.readback", e))?;
    let windows: Vec<i64> = rows
        .iter()
        .map(|row| row.get("threshold_seconds"))
        .collect();
    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth_ref(&auth))
            .await
            .map_err(|e| {
                db_err(
                    "work_package_api.delegation_expiry_warning_window.governance",
                    e,
                )
            })?;
    insert_governance_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_DELEGATION_EXPIRY_WARNING_WINDOW_CHANGE,
        "company_delegation_expiry_warning_window",
        &format!("{}:{}", company_id, body.threshold_seconds),
        with_governance(
            json!({
                "threshold_seconds": body.threshold_seconds,
                "enabled": body.enabled,
                "configured_windows": windows,
            }),
            &governance,
        ),
    )
    .await?;
    tx.commit().await.map_err(|e| {
        db_err(
            "work_package_api.delegation_expiry_warning_window.commit",
            e,
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.work_package_api.delegation_expiry_warning_window.v1",
        "threshold_seconds": body.threshold_seconds,
        "enabled": body.enabled,
        "windows": windows,
        "persisted": {"governance_receipt": RECEIPT_DELEGATION_EXPIRY_WARNING_WINDOW_CHANGE},
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/work-packages/daemon/install",
            post(persist_daemon_install),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/daemon/wake",
            post(persist_daemon_wake),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/workflow/trigger",
            post(persist_workflow_trigger),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/halo/report",
            post(persist_halo_report),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/halo/promotion",
            get(halo_promotion_gate),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/delegations",
            post(create_delegation).get(list_delegations),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/delegation-expiry-alerts",
            get(list_delegation_expiry_alerts),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/delegation-expiry-warning-windows",
            get(list_delegation_expiry_warning_windows)
                .patch(patch_delegation_expiry_warning_window),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/delegations/:delegation_id/revoke",
            post(revoke_delegation),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/principal-tokens",
            post(issue_principal_token).get(list_principal_tokens),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/principal-tokens/:token_id/revoke",
            post(revoke_principal_token),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/signing-keys",
            post(register_signing_key_route),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/signing-keys/:key_id/revoke",
            post(revoke_signing_key_route),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/principal-tokens/:token_id/rotate",
            post(rotate_principal_token),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/policy",
            get(get_work_package_policy).patch(patch_work_package_policy),
        )
        .route(
            "/api/company/companies/:company_id/context-canvas/branches",
            post(persist_context_branch),
        )
}

#[cfg(test)]
async fn seed_halo_test_auth(pool: &sqlx::PgPool, company_id: Uuid) -> HeaderMap {
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'halo-agent','research','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed HALO principal");
    let token = "hsmp_halo-evidence-token";
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'halo-agent',$2,'test','company_agent',$3)")
        .bind(company_id)
        .bind(hash_principal_token(token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed HALO token");
    // tbh.1 fail-closed default: the reporter needs the halo scope delegated.
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed HALO grantor");
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'delegation-root','halo-agent',$2,now()+interval '1 hour',
                   'company_agent',$3,'company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(super::work_package_governance::SCOPE_HALO)
    .bind(grantor_id)
    .bind(principal_id)
    .execute(pool)
    .await
    .expect("seed HALO delegation");
    let mut headers = HeaderMap::new();
    headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().expect("test header"));
    headers
}

#[cfg(test)]
async fn seed_halo_test_trace(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    marker: &str,
    model: &str,
) -> Uuid {
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,status,finished_at,meta) VALUES($1,'success',now(),$2) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(json!({"model_id":model})))
    .fetch_one(pool)
    .await
    .expect("seed HALO run");
    let trace_id = sqlx::query_scalar(
        "INSERT INTO agent_run_traces(company_id,run_id,actor,prompt_hash,outcome,total_tool_calls) VALUES($1,$2,'halo-agent',$3,'success',1) RETURNING id",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(format!("halo-{marker}"))
    .fetch_one(pool)
    .await
    .expect("seed durable HALO trace");
    sqlx::query("INSERT INTO agent_run_trace_steps(trace_id,turn,step_kind,tool_name,output) VALUES($1,1,'tool_end','company_web_search',$2)")
        .bind(trace_id)
        .bind(SqlxJson(json!({"ok":true})))
        .execute(pool)
        .await
        .expect("seed durable HALO trace step");
    trace_id
}

#[cfg(test)]
async fn seed_halo_test_failing_trace(pool: &sqlx::PgPool, company_id: Uuid, marker: &str) -> Uuid {
    let trace_id = seed_halo_test_trace(pool, company_id, marker, "test-model").await;
    sqlx::query("UPDATE agent_run_trace_steps SET output=$2 WHERE trace_id=$1")
        .bind(trace_id)
        .bind(SqlxJson(json!({"ok":false,"error":"timeout"})))
        .execute(pool)
        .await
        .expect("mark HALO trace failed");
    trace_id
}

#[cfg(test)]
mod model_backed_authority_tests {
    //! Review finding AG-3, remaining gaps: a model-backed agent (adapter_type
    //! set) holds no owner/admin authority in the delegation ledger or in the
    //! SECURITY DEFINER routines that re-check an actor's standing by id. Each
    //! refusal is paired with the same call succeeding once the adapter is
    //! cleared, so the adapter is the only reason for the refusal.
    use super::super::work_package_governance::SCOPE_TASKS;
    use super::*;

    struct Seeded {
        company_id: Uuid,
        model_admin: Uuid,
        worker: Uuid,
    }

    async fn seed(pool: &sqlx::PgPool, slug: &str) -> Seeded {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let model_admin: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'model-admin','admin','active','claude_code') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed model-backed admin");
        let worker: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker-a','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed worker");
        Seeded {
            company_id,
            model_admin,
            worker,
        }
    }

    async fn clear_adapter(pool: &sqlx::PgPool, agent_id: Uuid) {
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(agent_id)
            .execute(pool)
            .await
            .expect("clear adapter");
    }

    fn sql_state(result: &Result<(), sqlx::Error>) -> Option<String> {
        result
            .as_ref()
            .err()
            .and_then(|error| error.as_database_error())
            .and_then(|error| error.code().map(|code| code.to_string()))
    }

    /// `company_active_delegation`, the expiry sweep, and the delegation list's
    /// `effective` flag must agree: a chain rooted in a model-backed admin is
    /// not effective, and the same chain is once the root is human-backed.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_delegation_rooted_in_a_model_backed_admin_is_not_effective(pool: sqlx::PgPool) {
        let seeded = seed(&pool, "ag3-delegation-root").await;
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'model-admin','worker-a',$2,now()+interval '1 hour',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(seeded.company_id)
        .bind(SCOPE_TASKS)
        .bind(seeded.model_admin)
        .bind(seeded.worker)
        .execute(&pool)
        .await
        .expect("seed delegation rooted in the model-backed admin");
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

        async fn observe(
            pool: &sqlx::PgPool,
            state: &ConsoleState,
            company_id: Uuid,
        ) -> (Value, i64, Value) {
            let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
                .await
                .expect("tenant transaction");
            let governance =
                governance_context_tx(&mut tx, company_id, "worker-a", SCOPE_TASKS, None)
                    .await
                    .expect("governance projection");
            let alerts: i64 =
                sqlx::query_scalar("SELECT company_delegation_expiry_alert_sweep($1)")
                    .bind(company_id)
                    .fetch_one(&mut *tx)
                    .await
                    .expect("expiry sweep");
            tx.rollback().await.expect("discard sweep side effects");
            let listed = list_delegations(
                State(state.clone()),
                Path(company_id),
                Query(LifecycleListQuery::default()),
            )
            .await
            .expect("list delegations")
            .0;
            (
                governance["delegation"].clone(),
                alerts,
                listed["delegations"][0].clone(),
            )
        }

        let (delegation, alerts, listed) = observe(&pool, &state, seeded.company_id).await;
        assert_eq!(
            delegation["mode"], "unscoped_bearer",
            "company_active_delegation must not honour a model-backed root grantor: {delegation}"
        );
        assert_eq!(
            alerts, 0,
            "the expiry sweep alerts only on effective chains"
        );
        assert_eq!(
            listed["effective"],
            json!(false),
            "the delegation list must agree with company_active_delegation: {listed}"
        );

        clear_adapter(&pool, seeded.model_admin).await;
        let (delegation, alerts, listed) = observe(&pool, &state, seeded.company_id).await;
        assert_eq!(delegation["mode"], "delegated", "{delegation}");
        assert_eq!(delegation["grantor"], "model-admin");
        assert!(alerts >= 1, "a human-rooted chain inside the window alerts");
        assert_eq!(listed["effective"], json!(true), "{listed}");
    }

    /// The definer routines that re-check the acting principal by id refuse a
    /// model-backed admin with SQLSTATE 42501, and accept the same call once the
    /// admin is human-backed.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn definer_routines_refuse_a_model_backed_actor(pool: sqlx::PgPool) {
        let seeded = seed(&pool, "ag3-definer-routines").await;

        async fn attempts(
            pool: &sqlx::PgPool,
            seeded: &Seeded,
        ) -> Vec<(&'static str, Result<(), sqlx::Error>)> {
            let grant = sqlx::query(
                "SELECT * FROM company_delegation_grant($1,'model-admin','worker-a','company_os:memory',1,'{}'::jsonb,'company_agent',$2,'company_agent',$3)",
            )
            .bind(seeded.company_id)
            .bind(seeded.model_admin)
            .bind(seeded.worker)
            .execute(pool)
            .await
            .map(drop);
            let policy = sqlx::query("SELECT company_work_package_policy_set($1,$2,true,NULL)")
                .bind(seeded.company_id)
                .bind(seeded.model_admin)
                .execute(pool)
                .await
                .map(drop);
            let warning_window =
                sqlx::query("SELECT company_delegation_expiry_warning_window_set($1,$2,3600,true)")
                    .bind(seeded.company_id)
                    .bind(seeded.model_admin)
                    .execute(pool)
                    .await
                    .map(drop);
            // Granting owner/admin is member-reserved; this seed has no human
            // owner, so the human-backed admin's positive control is the
            // succession case: installing a human owner.
            let role = sqlx::query("SELECT company_agent_role_set($1,$2,$3,'owner')")
                .bind(seeded.company_id)
                .bind(seeded.model_admin)
                .bind(seeded.worker)
                .execute(pool)
                .await
                .map(drop);
            vec![
                ("company_delegation_grant", grant),
                ("company_work_package_policy_set", policy),
                (
                    "company_delegation_expiry_warning_window_set",
                    warning_window,
                ),
                ("company_agent_role_set", role),
            ]
        }

        for (routine, result) in attempts(&pool, &seeded).await {
            assert_eq!(
                sql_state(&result).as_deref(),
                Some("42501"),
                "{routine} must refuse a model-backed admin, got {result:?}"
            );
        }

        clear_adapter(&pool, seeded.model_admin).await;
        for (routine, result) in attempts(&pool, &seeded).await {
            assert!(
                result.is_ok(),
                "{routine} must accept the same admin once human-backed, got {result:?}"
            );
        }
        let promoted: String = sqlx::query_scalar("SELECT role FROM company_agents WHERE id=$1")
            .bind(seeded.worker)
            .fetch_one(&pool)
            .await
            .expect("read promoted role");
        assert_eq!(promoted, "owner");
    }
}

#[cfg(test)]
mod governance_controls_tests {
    //! Proves the governance bridge: receipts carry verified identity and
    //! delegation status, user-supplied payloads are redacted before they
    //! reach the ledger, and the promotion gate is model-scoped.
    use super::*;

    fn admission(
        company_id: Uuid,
        actor: &str,
    ) -> Extension<super::super::http_api::VerifiedMutationAdmission> {
        Extension(super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: actor.to_string(),
            platform_authority: false,
        })
    }

    const GOV_DAEMON: &str = r#"---
id: gov-check
purpose: Prove governance context lands on wake receipts.
watch:
  - A governance test event arrives.
routines:
  - Record the wake without duplicate beads.
deny:
  - Do not act without a receipt.
---
# Governance Check
"#;

    fn wake_body(actor: &str, event: Value) -> DaemonWakeBody {
        DaemonWakeBody {
            path: None,
            content: Some(GOV_DAEMON.to_string()),
            source: Some("unit-test".to_string()),
            actor: Some(actor.to_string()),
            event: Some(event),
            create_bead: true,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn policy_and_lifecycle_controls_are_audited_and_company_scoped(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('lifecycle-a', 'Lifecycle A') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let other_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('lifecycle-b', 'Lifecycle B') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner-a', 'owner'), ($1, 'worker-a', 'worker'), ($2, 'owner-b', 'owner')")
            .bind(company_id).bind(other_id).execute(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-lifecycle"),
            Some(pool.clone()),
        );

        let policy = patch_work_package_policy(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(WorkPackagePolicyPatch {
                enforce_delegation: Some(true),
                require_principal_token: Some(true),
                actor: Some("owner-a".into()),
            }),
        )
        .await
        .expect("bootstrap policy patch")
        .0;
        assert_eq!(
            policy["policy"]["require_principal_token"]["effective"],
            true
        );
        assert_eq!(
            policy["policy"]["require_principal_token"]["source"],
            "company_metadata"
        );

        let denied = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(wake_body("worker-a", json!({"kind":"manual"}))),
        )
        .await
        .expect_err("principal policy rejects shared bearer mutation");
        assert_eq!(denied.0, StatusCode::UNAUTHORIZED);

        let missing = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "ghost".into(),
                expires_in_hours: Some(1),
                actor: Some("owner-a".into()),
            }),
        )
        .await
        .expect_err("unknown principal rejected");
        assert_eq!(missing.0, StatusCode::BAD_REQUEST);

        let issued = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner-a".into(),
                expires_in_hours: Some(1),
                actor: Some("owner-a".into()),
            }),
        )
        .await
        .expect("bootstrap owner token")
        .0;
        let token_id = Uuid::parse_str(issued["token_id"].as_str().unwrap()).unwrap();
        let immutable_identity_bound: bool = sqlx::query_scalar(
            "SELECT principal_kind='company_agent' AND principal_id IS NOT NULL FROM company_principal_tokens WHERE id=$1",
        )
        .bind(token_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            immutable_identity_bound,
            "new tokens bind immutable registry identity"
        );
        let token = issued["token"].as_str().unwrap();
        let mut auth = HeaderMap::new();
        auth.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());

        let wildcard = create_delegation(
            State(state.clone()),
            Path(company_id),
            auth.clone(),
            admission(company_id, "owner-a"),
            Json(DelegationBody {
                grantor: "owner-a".into(),
                grantee: "owner-a".into(),
                action_scope: SCOPE_ANY.into(),
                expires_in_hours: Some(1),
                actor: None,
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("tenant owners cannot self-issue global platform authority");
        assert_eq!(wildcard.0, StatusCode::FORBIDDEN);

        let disable_without_principal = patch_work_package_policy(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(WorkPackagePolicyPatch {
                enforce_delegation: Some(false),
                require_principal_token: Some(false),
                actor: Some("owner-a".into()),
            }),
        )
        .await
        .expect_err("shared bearer cannot impersonate owner to disable controls");
        assert_eq!(disable_without_principal.0, StatusCode::UNAUTHORIZED);

        let unauthenticated_issue = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "worker-a".into(),
                expires_in_hours: Some(1),
                actor: Some("owner-a".into()),
            }),
        )
        .await
        .expect_err("token issuance requires authenticated owner after bootstrap");
        assert_eq!(unauthenticated_issue.0, StatusCode::UNAUTHORIZED);

        let spoof = create_delegation(
            State(state.clone()),
            Path(company_id),
            auth.clone(),
            admission(company_id, "owner-a"),
            Json(DelegationBody {
                grantor: "owner-b".into(),
                grantee: "worker-a".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: None,
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("cross-company grantor is not an active company principal");
        assert_eq!(spoof.0, StatusCode::BAD_REQUEST);

        let unknown_grantee = create_delegation(
            State(state.clone()),
            Path(company_id),
            auth.clone(),
            admission(company_id, "owner-a"),
            Json(DelegationBody {
                grantor: "owner-a".into(),
                grantee: "ghost".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: None,
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("delegation principals must be active registry identities");
        assert_eq!(unknown_grantee.0, StatusCode::BAD_REQUEST);

        let grant = create_delegation(
            State(state.clone()),
            Path(company_id),
            auth.clone(),
            admission(company_id, "owner-a"),
            Json(DelegationBody {
                grantor: "owner-a".into(),
                grantee: "worker-a".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: None,
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect("authenticated grant")
        .0;
        let delegation_id = Uuid::parse_str(grant["delegation"]["id"].as_str().unwrap()).unwrap();
        let _ = revoke_delegation(
            State(state.clone()),
            Path((company_id, delegation_id)),
            auth.clone(),
            None,
        )
        .await
        .expect("revoke delegation");
        let history = list_delegations(
            State(state.clone()),
            Path(company_id),
            Query(LifecycleListQuery::default()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(history["delegations"][0]["status"], "revoked");

        let rotated = rotate_principal_token(
            State(state.clone()),
            Path((company_id, token_id)),
            auth.clone(),
            None,
        )
        .await
        .expect("rotate token")
        .0;
        assert!(rotated["token"].as_str().unwrap().starts_with("hsmp_"));
        assert_eq!(rotated["rotated_authenticated_token"], json!(true));
        let lifecycle_audited: bool = sqlx::query_scalar(
            "SELECT revoked_at IS NOT NULL AND revoked_by='owner-a' AND revocation_reason='rotated' FROM company_principal_tokens WHERE id=$1",
        )
        .bind(token_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(lifecycle_audited);
        let old = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            auth,
            Json(wake_body("owner-a", json!({"kind":"manual"}))),
        )
        .await
        .expect_err("rotated token revoked");
        assert_eq!(old.0, StatusCode::UNAUTHORIZED);

        sqlx::query(
            "UPDATE company_agents SET status='inactive' WHERE company_id=$1 AND name='owner-a'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut rotated_auth = HeaderMap::new();
        rotated_auth.insert(
            PRINCIPAL_TOKEN_HEADER,
            rotated["token"].as_str().unwrap().parse().unwrap(),
        );
        let deactivated = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            rotated_auth,
            Json(wake_body("owner-a", json!({"kind":"manual"}))),
        )
        .await
        .expect_err("deactivated principal token is invalid immediately");
        assert_eq!(deactivated.0, StatusCode::UNAUTHORIZED);

        let cross = revoke_principal_token(
            State(state),
            Path((other_id, token_id)),
            HeaderMap::new(),
            None,
        )
        .await
        .expect_err("cross-company revoke denied");
        assert_eq!(cross.0, StatusCode::NOT_FOUND);
    }

    /// Member-reserved: an admin cannot create root authority or mint a
    /// credential that acts as an owner; the owner can.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn root_grants_and_owner_credentials_are_member_reserved(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('member-reserved', 'Member Reserved') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'founder', 'owner'), ($1, 'ops', 'admin'), ($1, 'worker', 'worker')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-member-reserved"),
            Some(pool.clone()),
        );
        let token_for = |principal: &'static str, auth: HeaderMap, actor: &'static str| {
            issue_principal_token(
                State(state.clone()),
                Path(company_id),
                auth,
                Json(PrincipalTokenBody {
                    principal: principal.into(),
                    expires_in_hours: Some(1),
                    actor: Some(actor.into()),
                }),
            )
        };
        let auth = |token: &Value| {
            let mut headers = HeaderMap::new();
            headers.insert(
                PRINCIPAL_TOKEN_HEADER,
                token["token"].as_str().unwrap().parse().unwrap(),
            );
            headers
        };
        let owner = token_for("founder", HeaderMap::new(), "founder")
            .await
            .expect("owner bootstrap token")
            .0;
        let ops = token_for("ops", auth(&owner), "founder")
            .await
            .expect("owner issues the admin a token")
            .0;
        let refusals = |action: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, String>(
                    "SELECT payload->>'reason' FROM governance_events WHERE company_id=$1 AND action=$2",
                )
                .bind(company_id)
                .bind(action)
                .fetch_all(&pool)
                .await
                .unwrap()
            }
        };

        let forged_owner = token_for("founder", auth(&ops), "ops")
            .await
            .expect_err("an admin cannot mint a credential that acts as the owner");
        assert_eq!(forged_owner.0, StatusCode::FORBIDDEN);
        assert_eq!(
            refusals("principal_token_issue_refused").await,
            vec![super::super::agent_oversight::REASON_OWNER_REQUIRED]
        );
        let _ = token_for("worker", auth(&ops), "ops")
            .await
            .expect("an admin still issues ordinary principal tokens");

        let grant = |auth: HeaderMap, grantor: &'static str| {
            create_delegation(
                State(state.clone()),
                Path(company_id),
                auth,
                admission(company_id, grantor),
                Json(DelegationBody {
                    grantor: grantor.into(),
                    grantee: "worker".into(),
                    action_scope: SCOPE_DAEMON.into(),
                    expires_in_hours: Some(1),
                    actor: Some(grantor.into()),
                    parent_delegation_id: None,
                    redelegable: false,
                }),
            )
        };
        let admin_grant = grant(auth(&ops), "ops")
            .await
            .expect_err("a root grant by an admin is member-reserved");
        assert_eq!(admin_grant.0, StatusCode::FORBIDDEN);
        assert_eq!(
            refusals("delegation_grant_refused").await,
            vec![super::super::agent_oversight::REASON_OWNER_REQUIRED]
        );
        let _ = grant(auth(&owner), "founder")
            .await
            .expect("the owner grants root authority");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn owner_admin_can_manage_other_principals_lifecycle(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('lifecycle-admin', 'Lifecycle Admin') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner-admin', 'owner'), ($1, 'worker-managed', 'worker')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-lifecycle-admin"),
            Some(pool.clone()),
        );

        let owner = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner-admin".into(),
                expires_in_hours: Some(1),
                actor: Some("owner-admin".into()),
            }),
        )
        .await
        .expect("owner bootstrap token")
        .0;
        let mut owner_auth = HeaderMap::new();
        owner_auth.insert(
            PRINCIPAL_TOKEN_HEADER,
            owner["token"].as_str().unwrap().parse().unwrap(),
        );
        let worker = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            owner_auth.clone(),
            Json(PrincipalTokenBody {
                principal: "worker-managed".into(),
                expires_in_hours: Some(1),
                actor: Some("owner-admin".into()),
            }),
        )
        .await
        .expect("owner issues worker token")
        .0;
        let worker_token_id = Uuid::parse_str(worker["token_id"].as_str().unwrap()).unwrap();

        let rotated = rotate_principal_token(
            State(state.clone()),
            Path((company_id, worker_token_id)),
            owner_auth.clone(),
            None,
        )
        .await
        .expect("owner rotates worker token")
        .0;
        assert_eq!(rotated["principal"], json!("worker-managed"));

        let grant = create_delegation(
            State(state.clone()),
            Path(company_id),
            owner_auth.clone(),
            admission(company_id, "owner-admin"),
            Json(DelegationBody {
                grantor: "owner-admin".into(),
                grantee: "worker-managed".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: Some("owner-admin".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect("owner grant")
        .0;
        let delegation_id = Uuid::parse_str(grant["delegation"]["id"].as_str().unwrap()).unwrap();
        let _ = revoke_delegation(
            State(state),
            Path((company_id, delegation_id)),
            owner_auth,
            None,
        )
        .await
        .expect("owner revokes managed delegation");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn context_canvas_redacts_secret_shaped_text_fields_before_analysis_and_persistence(
        pool: sqlx::PgPool,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('context-redaction', 'Context Redaction') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let governed = governed_test_headers(
            &pool,
            company_id,
            "operator",
            &[crate::company_os::work_package_governance::SCOPE_CONTEXT],
        )
        .await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-context-redaction"),
            Some(pool.clone()),
        );
        let secret = "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
        let _ = persist_context_branch(
            State(state),
            Path(company_id),
            governed.clone(),
            Json(ContextBranchBody {
                source_kind: "task".into(),
                source_id: "task-1".into(),
                selection: secret.into(),
                question: format!("inspect {secret}"),
                lens: "security".into(),
                actor: Some("operator".into()),
                create_bead: false,
            }),
        )
        .await
        .expect("context branch persists");

        let payload = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(RECEIPT_CONTEXT_BRANCH)
        .fetch_one(&pool)
        .await
        .unwrap()
        .0;
        let serialized = payload.to_string();
        assert!(
            !serialized.contains(secret),
            "secret must not reach receipt payload"
        );
        assert!(serialized.contains("[redacted]"));
    }

    async fn latest_wake_payload(pool: &sqlx::PgPool, company_id: Uuid) -> Value {
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT payload FROM governance_events
             WHERE company_id = $1 AND action = $2
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(RECEIPT_DAEMON_WAKE)
        .fetch_one(pool)
        .await
        .expect("wake receipt exists")
        .0
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn receipts_stamp_identity_delegation_and_redaction(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('gov-test', 'Gov Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner'), ($1, 'research-analyst', 'research')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed agent");
        // Token only — THIS test exercises the real create_delegation grant.
        let governed = governed_test_headers(&pool, company_id, "research-analyst", &[]).await;
        let owner_headers = governed_test_headers(&pool, company_id, "owner", &[]).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-gov-test"),
            Some(pool.clone()),
        );

        // Grant a scoped delegation to the registered agent.
        let grant = create_delegation(
            State(state.clone()),
            Path(company_id),
            owner_headers,
            admission(company_id, "owner"),
            Json(DelegationBody {
                grantor: "owner".to_string(),
                grantee: "research-analyst".to_string(),
                action_scope: SCOPE_DAEMON.to_string(),
                expires_in_hours: Some(1),
                actor: Some("owner".to_string()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect("delegation grant succeeds")
        .0;
        assert_eq!(grant["delegation"]["status"], json!("active"));

        // Wake as the delegated, registered agent — with a secret in the event.
        let _ = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(wake_body(
                "research-analyst",
                json!({ "kind": "manual", "api_key": "sk-or-v1-secretsecretsecret" }),
            )),
        )
        .await
        .expect("delegated wake succeeds");
        let payload = latest_wake_payload(&pool, company_id).await;
        let gov = &payload["governance"];
        assert_eq!(gov["identity"]["actor_kind"], json!("registered_agent"));
        assert_eq!(gov["delegation"]["mode"], json!("delegated"));
        assert_eq!(gov["on_behalf_of"], json!("owner"));
        assert_eq!(payload["on_behalf_of"], json!("owner"));
        assert_eq!(gov["scope"], json!(SCOPE_DAEMON));
        assert!(gov["auth_mode"].is_string());
        // Data minimization: the secret never reached the ledger.
        assert_eq!(
            payload["wake"]["bead"]["evidence"]["event"]["api_key"],
            json!("[redacted]"),
        );

        // tbh.1 fail-closed: an authenticated principal claiming a DIFFERENT
        // actor is refused outright — "labeled, not blocked" was the removed
        // posture, and a stranger claim must not acquire a wake receipt.
        let refused = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(wake_body(
                "stranger",
                json!({ "kind": "manual", "who": "stranger" }),
            )),
        )
        .await
        .expect_err("mismatched actor claim is refused");
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        let payload = latest_wake_payload(&pool, company_id).await;
        assert_eq!(
            payload["governance"]["identity"]["actor"],
            json!("research-analyst"),
            "latest wake receipt still belongs to the authenticated principal"
        );
    }

    fn model_body(goal: &str, model: &str, trace_id: Uuid) -> HaloReportBody {
        HaloReportBody {
            trace: json!({"steps": [{"tool": "company_web_search", "ok": true}]}),
            trace_id: Some(trace_id),
            goal: Some(goal.to_string()),
            actor: Some("halo-agent".to_string()),
            create_task: false,
            model_id: Some(model.to_string()),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn halo_promotion_gate_is_model_scoped(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('gov-gate-test', 'Gov Gate Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-gov-gate-test"),
            Some(pool.clone()),
        );
        let headers = seed_halo_test_auth(&pool, company_id).await;
        let gate = |state: ConsoleState| async move {
            halo_promotion_gate(
                State(state),
                Path(company_id),
                Query(HaloPromotionQuery {
                    goal: Some("drift".to_string()),
                    required_clean_streak: None,
                }),
            )
            .await
            .expect("gate evaluates")
            .0
        };

        // Clean on model A, then clean on model B: the A report must not count
        // toward B's streak — a model change resets the evidence.
        let _ = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(model_body(
                "drift",
                "model-a",
                seed_halo_test_trace(&pool, company_id, "model-a", "model-a").await,
            )),
        )
        .await
        .expect("model-a report persists");
        let _ = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(model_body(
                "drift",
                "model-b",
                seed_halo_test_trace(&pool, company_id, "model-b-1", "model-b").await,
            )),
        )
        .await
        .expect("model-b report persists");
        let g = gate(state.clone()).await;
        assert_eq!(g["gate_model_id"], json!("model-b"));
        assert_eq!(g["trailing_clean_streak"], json!(1));
        assert_eq!(g["promotion_ready"], json!(false));

        // Second consecutive clean on the current model: gate opens.
        let _ = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            headers,
            Json(model_body(
                "drift",
                "model-b",
                seed_halo_test_trace(&pool, company_id, "model-b-2", "model-b").await,
            )),
        )
        .await
        .expect("second model-b report persists");
        let g = gate(state.clone()).await;
        assert_eq!(g["trailing_clean_streak"], json!(2));
        assert_eq!(g["promotion_ready"], json!(true));
    }

    /// The platform-internal delegation exemption must not be reachable from
    /// an HTTP caller.
    ///
    /// `PLATFORM_INTERNAL_AUTH_MODES` lets the scheduler's own timer fire a
    /// wake without a delegation. That is only sound because every HTTP entry
    /// point builds its auth context from `resolve_principal_tx`, which reads
    /// the principal-token HEADER — a request body can never set `auth_mode`.
    /// This pins the consequence: a tokened principal WITHOUT a delegation is
    /// still refused, so the exemption did not widen into a bypass.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn platform_internal_exemption_does_not_reach_http_callers(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('wake-exemption', 'Wake Exemption') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let agent_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'waker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // A live principal token, deliberately WITHOUT any delegation.
        let token = "hsmp_wake_exemption_probe";
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'waker',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-wake-exemption"),
            Some(pool.clone()),
        );

        // The body carries an auth_mode that matches the internal allowlist
        // verbatim. It must be ignored: auth is header-derived.
        let refused = persist_daemon_wake(
            State(state),
            Path(company_id),
            headers,
            Json(wake_body(
                "waker",
                json!({ "kind": "manual", "auth_mode": "daemon_scheduler_internal" }),
            )),
        )
        .await
        .expect_err("an undelegated HTTP caller must not inherit the platform exemption");
        assert_eq!(refused.0, StatusCode::FORBIDDEN);

        let denials: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2",
        )
        .bind(company_id)
        .bind(RECEIPT_WORK_PACKAGE_DENIED)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(denials, 1, "the refusal must leave a denial receipt");
        let denial_payload: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(RECEIPT_WORK_PACKAGE_DENIED)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(denial_payload.0.get("on_behalf_of").is_none());
        assert!(denial_payload.0["governance"].get("on_behalf_of").is_none());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn principal_token_authenticates_the_actor(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('token-test', 'Token Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner'), ($1, 'research-analyst', 'research')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed agent");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-token-test"),
            Some(pool.clone()),
        );

        let owner = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".to_string(),
                expires_in_hours: Some(1),
                actor: Some("owner".to_string()),
            }),
        )
        .await
        .expect("owner bootstrap token")
        .0;
        let mut owner_headers = HeaderMap::new();
        owner_headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            owner["token"].as_str().unwrap().parse().unwrap(),
        );
        let issued = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            owner_headers.clone(),
            Json(PrincipalTokenBody {
                principal: "research-analyst".to_string(),
                expires_in_hours: Some(1),
                actor: Some("owner".to_string()),
            }),
        )
        .await
        .expect("owner issues research token")
        .0;
        let token = issued["token"]
            .as_str()
            .expect("token returned once")
            .to_string();
        assert!(token.starts_with("hsmp_"));

        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());

        // tbh.1 fail-closed default: grant the daemon scope through the real
        // delegations endpoint, exercising bootstrap -> issue -> delegate -> act.
        let _ = create_delegation(
            State(state.clone()),
            Path(company_id),
            owner_headers.clone(),
            admission(company_id, "owner"),
            Json(DelegationBody {
                grantor: "owner".to_string(),
                grantee: "research-analyst".to_string(),
                action_scope: "work_packages:daemon".to_string(),
                expires_in_hours: Some(1),
                actor: Some("owner".to_string()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect("owner delegates daemon scope");

        // Valid token binds the effective actor to the authenticated principal.
        let ok = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(wake_body("operator", json!({ "kind": "manual", "n": 1 }))),
        )
        .await
        .expect("authenticated wake succeeds")
        .0;
        assert_eq!(ok["governance"]["auth_mode"], json!("principal_token"));
        assert_eq!(
            ok["governance"]["authenticated_principal"],
            json!("research-analyst")
        );
        assert_eq!(
            ok["governance"]["identity"]["actor_kind"],
            json!("registered_agent")
        );

        // A claimed actor contradicting the token is an impersonation attempt.
        let err = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(wake_body("impostor", json!({ "kind": "manual", "n": 2 }))),
        )
        .await
        .expect_err("impersonation rejected");
        assert_eq!(err.0, StatusCode::FORBIDDEN);

        // An unknown token is an authentication failure, not a labeled pass.
        let mut bad = HeaderMap::new();
        bad.insert(
            PRINCIPAL_TOKEN_HEADER,
            "hsmp_00deadbeef00deadbeef".parse().unwrap(),
        );
        let err = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            bad,
            Json(wake_body("operator", json!({ "kind": "manual", "n": 3 }))),
        )
        .await
        .expect_err("invalid token rejected");
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn owner_recovery_requires_explicit_opt_in(pool: sqlx::PgPool) {
        // A legacy/imported company with no owner/admin row and no usable
        // credential: tokenless owner self-issuance must refuse without the
        // opt-in flag, and succeed with it.
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('ownerless-recovery', 'Ownerless') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-owner-recovery"),
            Some(pool.clone()),
        );
        let body = || PrincipalTokenBody {
            principal: "owner".into(),
            expires_in_hours: Some(1),
            actor: Some("owner".into()),
        };

        let refused = issue_principal_token_with_owner_recovery(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(body()),
            false,
        )
        .await
        .expect_err("owner recovery is refused without the opt-in flag");
        assert_eq!(refused.0, StatusCode::FORBIDDEN);

        let recovered = issue_principal_token_with_owner_recovery(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(body()),
            true,
        )
        .await
        .expect("owner recovery succeeds with the opt-in flag")
        .0;

        assert_eq!(recovered["principal"], json!("owner"));
        assert!(recovered["token"].as_str().unwrap().starts_with("hsmp_"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn enforcement_denies_unscoped_and_admits_delegated(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('enforce-test', 'Enforce Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner'), ($1, 'operator', 'worker')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed owner");
        sqlx::query(
            r#"UPDATE companies
               SET metadata = metadata || '{"work_package_policy":{"enforce_delegation":"true"}}'::jsonb
               WHERE id = $1"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("enable enforcement");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-enforce-test"),
            Some(pool.clone()),
        );

        let owner = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .expect("owner bootstrap token")
        .0;
        let mut owner_headers = HeaderMap::new();
        owner_headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            owner["token"].as_str().unwrap().parse().unwrap(),
        );
        let operator = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            owner_headers.clone(),
            Json(PrincipalTokenBody {
                principal: "operator".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .expect("operator token")
        .0;
        let mut operator_headers = HeaderMap::new();
        operator_headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            operator["token"].as_str().unwrap().parse().unwrap(),
        );

        // Use daemon install here rather than wake: install consumes the exact
        // enforcement flag returned by `work_package_mutation_guard_tx`, while
        // wake deliberately re-reads policy in its downstream helper. This is
        // the functional proof that the guard result reaches a direct consumer.
        let daemon = DaemonPackageBody {
            path: None,
            content: Some(GOV_DAEMON.to_string()),
            source: Some("delegation-enforcement-test".to_string()),
            actor: Some("operator".to_string()),
        };
        let err = persist_daemon_install(
            State(state.clone()),
            Path(company_id),
            operator_headers.clone(),
            Json(daemon),
        )
        .await
        .expect_err("unscoped install denied under enforcement");
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        let denials: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id = $1 AND action = $2",
        )
        .bind(company_id)
        .bind(RECEIPT_WORK_PACKAGE_DENIED)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(denials, 1, "denied attempts land in the ledger");

        // Granting stays available (bootstrap path), then the action is admitted.
        let _ = create_delegation(
            State(state.clone()),
            Path(company_id),
            owner_headers,
            admission(company_id, "owner"),
            Json(DelegationBody {
                grantor: "owner".to_string(),
                grantee: "operator".to_string(),
                action_scope: SCOPE_DAEMON.to_string(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect("grant succeeds under enforcement");
        let ok = persist_daemon_install(
            State(state.clone()),
            Path(company_id),
            operator_headers,
            Json(DaemonPackageBody {
                path: None,
                content: Some(GOV_DAEMON.to_string()),
                source: Some("delegation-enforcement-test".to_string()),
                actor: Some("operator".to_string()),
            }),
        )
        .await
        .expect("delegated install admitted")
        .0;
        assert_eq!(ok["governance"]["delegation"]["mode"], json!("delegated"));
    }
}

#[cfg(test)]
/// tbh.1 fail-closed default: a governed caller is an active agent holding a
/// live principal token plus scoped delegations. Seeds exactly that and
/// returns the token headers. Grantor is a dedicated `delegation-root` owner.
pub(crate) async fn governed_test_headers(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    principal: &str,
    scopes: &[&str],
) -> HeaderMap {
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
    )
    .bind(company_id)
    .bind(principal)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsmp_test_{}", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'delegation-root','company_agent',$4)",
    )
    .bind(company_id)
    .bind(principal)
    .bind(super::work_package_governance::hash_principal_token(&token))
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    for scope in scopes {
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(scope)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
    }
    let mut headers = HeaderMap::new();
    headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
    headers
}

#[cfg(test)]
mod halo_persist_tests {
    //! Proves the HALO persistence contract: every report leaves a governance
    //! receipt (so repeated traces accumulate for the promotion gate), and a
    //! task is only created when explicitly requested.
    use super::*;

    fn halo_body(create_task: bool) -> HaloReportBody {
        HaloReportBody {
            trace: json!({"steps": [
                {"tool": "company_web_search", "result": "error: timeout"},
                {"tool": "company_web_search"},
                {"tool": "company_web_search"},
            ]}),
            trace_id: None,
            goal: Some("halo persist test".to_string()),
            actor: Some("test".to_string()),
            create_task,
            model_id: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn halo_report_persists_receipt_and_optional_task(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('halo-test', 'Halo Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let governed = governed_test_headers(
            &pool,
            company_id,
            "test",
            &[crate::company_os::work_package_governance::SCOPE_HALO],
        )
        .await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-halo-test"),
            Some(pool.clone()),
        );

        // Receipt-only by default: no task, one governance receipt.
        let r1 = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(halo_body(false)),
        )
        .await
        .expect("receipt-only report succeeds");
        assert_eq!(r1.0["persisted"]["task_id"], Value::Null);
        assert!(
            !r1.0["report"]["diagnoses"].as_array().unwrap().is_empty(),
            "failing/redundant trace should fire diagnoses"
        );

        // Opt-in task: second call creates the follow-up task + task event.
        let r2 = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(halo_body(true)),
        )
        .await
        .expect("task-creating report succeeds");
        assert!(r2.0["persisted"]["task_id"].is_string());

        let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tasks, 1, "task only when requested");

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id = $1 AND action = $2",
        )
        .bind(company_id)
        .bind(RECEIPT_HALO_REPORT)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 2, "every report accumulates a governance receipt");
        let promotion = gate(&state, company_id, "halo persist test").await;
        assert_eq!(promotion["total_reports"], json!(0));
        assert_eq!(promotion["promotion_ready"], json!(false));
    }

    fn clean_body(goal: &str, trace_id: Uuid) -> HaloReportBody {
        HaloReportBody {
            trace: json!({"steps": [{"tool": "company_web_search", "ok": true}]}),
            trace_id: Some(trace_id),
            goal: Some(goal.to_string()),
            actor: Some("halo-agent".to_string()),
            create_task: false,
            model_id: None,
        }
    }

    async fn gate(state: &ConsoleState, company_id: Uuid, goal: &str) -> Value {
        halo_promotion_gate(
            State(state.clone()),
            Path(company_id),
            Query(HaloPromotionQuery {
                goal: Some(goal.to_string()),
                required_clean_streak: None,
            }),
        )
        .await
        .expect("gate evaluates")
        .0
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn halo_promotion_gate_requires_trailing_clean_streak(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('halo-gate-test', 'Halo Gate Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-halo-gate-test"),
            Some(pool.clone()),
        );
        let headers = seed_halo_test_auth(&pool, company_id).await;

        // A failing report alone: ledger exists but the gate stays closed.
        let mut failing = halo_body(false);
        failing.goal = Some("promo".to_string());
        failing.actor = Some("halo-agent".to_string());
        failing.trace_id = Some(seed_halo_test_failing_trace(&pool, company_id, "failing").await);
        let _ = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(failing),
        )
        .await
        .expect("failing report persists");
        let g1 = gate(&state, company_id, "promo").await;
        assert_eq!(g1["promotion_ready"], json!(false));
        assert_eq!(g1["trailing_clean_streak"], json!(0));
        assert_eq!(g1["total_reports"], json!(1));

        // One clean report: streak 1 < required 2 — still closed.
        let _ = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(clean_body(
                "promo",
                seed_halo_test_trace(&pool, company_id, "clean-1", "test-model").await,
            )),
        )
        .await
        .expect("clean report persists");
        let g2 = gate(&state, company_id, "promo").await;
        assert_eq!(g2["promotion_ready"], json!(false));
        assert_eq!(g2["trailing_clean_streak"], json!(1));

        // Second consecutive clean report: gate opens.
        let _ = persist_halo_report(
            State(state.clone()),
            Path(company_id),
            headers,
            Json(clean_body(
                "promo",
                seed_halo_test_trace(&pool, company_id, "clean-2", "test-model").await,
            )),
        )
        .await
        .expect("second clean report persists");
        let g3 = gate(&state, company_id, "promo").await;
        assert_eq!(g3["promotion_ready"], json!(true));
        assert_eq!(g3["trailing_clean_streak"], json!(2));
        assert_eq!(g3["total_reports"], json!(3));

        // Goal scoping: an unrelated goal sees no ledger at all.
        let other = gate(&state, company_id, "other-goal").await;
        assert_eq!(other["total_reports"], json!(0));
        assert_eq!(other["promotion_ready"], json!(false));
    }
}

#[cfg(test)]
mod human_delegation_tests {
    use super::super::work_package_governance;
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn owner_can_grant_expiring_tools_scope_to_device_authorized_member(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('human-agentchat-delegation','Human AgentChat') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed owner");
        let human_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name) VALUES('Desktop member') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed approved human membership");
        let membership_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,'member','company_agent',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(human_id)
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .expect("seed approved membership");
        let device_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) SELECT human_identity_id,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2 FROM company_human_memberships WHERE id=$1 RETURNING id",
        )
        .bind(membership_id)
        .bind("a".repeat(64))
        .fetch_one(&pool)
        .await
        .expect("seed active device");
        sqlx::query(
            "INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,'company_agent',$4,'owner_approval')",
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device_id)
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect("authorize device");

        let token = format!("hsmp_human_delegation_owner_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'owner','company_agent',$3)",
        )
        .bind(company_id)
        .bind(work_package_governance::hash_principal_token(&token))
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect("seed owner token");
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().expect("token header"));
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-human-delegation"),
            Some(pool.clone()),
        );
        let member_principal = format!("human-membership:{membership_id}");

        let granted = create_delegation(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".into(),
                platform_authority: false,
            }),
            Json(DelegationBody {
                grantor: "owner".into(),
                grantee: member_principal.clone(),
                action_scope: work_package_governance::SCOPE_TOOLS.into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect("owner-approved human tools delegation")
        .0;
        assert_eq!(granted["delegation"]["grantee"], member_principal);
        assert_eq!(granted["delegation"]["action_scope"], "company_os:tools");
        assert!(granted["delegation"]["expires_at"].as_str().is_some());

        let broader_scope = create_delegation(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".into(),
                platform_authority: false,
            }),
            Json(DelegationBody {
                grantor: "owner".into(),
                grantee: member_principal.clone(),
                action_scope: work_package_governance::SCOPE_TASKS.into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("human membership grants cannot widen beyond AgentChat tools");
        assert_eq!(broader_scope.0, StatusCode::FORBIDDEN);

        let history = list_delegations(
            State(state.clone()),
            Path(company_id),
            Query(LifecycleListQuery::default()),
        )
        .await
        .expect("delegation is visible in lifecycle history")
        .0;
        assert_eq!(history["delegations"][0]["effective"], true);

        sqlx::query("UPDATE company_device_authorizations SET status='revoked',revoked_at=clock_timestamp() WHERE membership_id=$1")
            .bind(membership_id)
            .execute(&pool)
            .await
            .expect("revoke device authorization");
        let history = list_delegations(
            State(state),
            Path(company_id),
            Query(LifecycleListQuery::default()),
        )
        .await
        .expect("revoked device delegation remains auditable")
        .0;
        assert_eq!(history["delegations"][0]["effective"], false);
    }
}

#[cfg(test)]
mod wake_idempotency_tests {
    //! Proves the hybrid daemon-wake invariant against a real Postgres:
    //! a duplicate wake (same daemon + event + company, run still open) creates
    //! no second task/bead, records a `daemon_wake_coalesced` event, and coalesces
    //! onto the single open run — while every physical wake still leaves a
    //! governance receipt. Gated on a reachable DB via `#[sqlx::test]`
    //! (`DATABASE_URL` must be set; the macro provisions an isolated migrated DB).
    use super::*;

    const TEST_DAEMON: &str = r#"---
id: wake-idem
purpose: Prove daemon wake stays idempotent under coalescing.
watch:
  - A duplicate wake arrives for the same event.
routines:
  - Reconcile without creating duplicate beads.
deny:
  - Do not take external action before a receipt.
---
# Wake Idempotency
Only create one unit of work per open coalescing key.
"#;

    fn wake_body() -> DaemonWakeBody {
        DaemonWakeBody {
            path: None,
            content: Some(TEST_DAEMON.to_string()),
            source: Some("unit-test".to_string()),
            actor: Some("test".to_string()),
            event: Some(json!({ "kind": "manual", "source": "unit-test" })),
            create_bead: true,
        }
    }

    async fn scalar(pool: &sqlx::PgPool, sql: &str, company_id: Uuid, arg: Option<&str>) -> i64 {
        let mut q = sqlx::query_scalar::<_, i64>(sql).bind(company_id);
        if let Some(a) = arg {
            q = q.bind(a);
        }
        q.fetch_one(pool).await.unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn daemon_wake_is_idempotent_under_coalescing(pool: sqlx::PgPool) {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_test_writer()
            .try_init();
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('wake-idem-test', 'Wake Idempotency Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let governed = governed_test_headers(&pool, company_id, "test", &[SCOPE_DAEMON]).await;

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-wake-test"),
            Some(pool.clone()),
        );

        let r1 = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(wake_body()),
        )
        .await
        .expect("first wake succeeds");
        assert_eq!(r1.0["coalesced"], json!(false), "first wake is fresh");

        let r2 = persist_daemon_wake(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(wake_body()),
        )
        .await
        .expect("second wake succeeds");
        assert_eq!(
            r2.0["coalesced"],
            json!(true),
            "identical second wake coalesces"
        );

        // task-once: the duplicate wake must not manufacture a second task/bead.
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM tasks WHERE company_id = $1",
                company_id,
                None
            )
            .await,
            1,
            "exactly one task for repeated identical wakes"
        );

        // audit: one authored event + one coalesced event (occurrence is recorded, not dropped).
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM task_events WHERE company_id = $1 AND event_type = $2",
                company_id,
                Some(RECEIPT_DAEMON_WAKE),
            )
            .await,
            1,
        );
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM task_events WHERE company_id = $1 AND event_type = $2",
                company_id,
                Some(RECEIPT_DAEMON_WAKE_COALESCED),
            )
            .await,
            1,
            "the duplicate wake leaves a coalesced event, not silence"
        );

        // run coalesced, not duplicated.
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM company_routine_runs WHERE company_id = $1",
                company_id,
                None,
            )
            .await,
            1,
            "run coalesced onto the single open run"
        );

        // governance: one receipt per physical wake — the ledger sees both.
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM governance_events WHERE company_id = $1 AND action = $2",
                company_id,
                Some(RECEIPT_DAEMON_WAKE),
            )
            .await,
            2,
            "both wakes leave a governance receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_duplicate_wakes_claim_run_before_creating_task(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('wake-concurrent-claim', 'Wake Concurrent Claim') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let governed = governed_test_headers(&pool, company_id, "test", &[SCOPE_DAEMON]).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-wake-concurrent-test"),
            Some(pool.clone()),
        );
        let body = || DaemonWakeBody {
            path: None,
            content: Some(TEST_DAEMON.to_string()),
            source: Some("concurrent-test".to_string()),
            actor: Some("test".to_string()),
            event: Some(json!({ "kind": "manual", "event_id": "same-delivery" })),
            create_bead: true,
        };

        let (left, right) = tokio::join!(
            persist_daemon_wake(
                State(state.clone()),
                Path(company_id),
                governed.clone(),
                Json(body()),
            ),
            persist_daemon_wake(
                State(state),
                Path(company_id),
                governed.clone(),
                Json(body()),
            )
        );
        let left = left.expect("left wake").0;
        let right = right.expect("right wake").0;
        assert_ne!(left["coalesced"], right["coalesced"]);

        let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("task count");
        assert_eq!(tasks, 1, "the losing wake must not create an orphan task");
        let runs: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_routine_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("run count");
        assert_eq!(runs, 1);
    }
}

#[cfg(test)]
mod workflow_dag_persistence_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn workflow_trigger_persists_compiled_dependency_edges(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('workflow-dag-persistence', 'Workflow DAG Persistence') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let governed = governed_test_headers(
            &pool,
            company_id,
            "test",
            &[crate::company_os::work_package_governance::SCOPE_WORKFLOW],
        )
        .await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-dag-test"),
            Some(pool.clone()),
        );

        let response = persist_workflow_trigger(
            State(state),
            Path(company_id),
            governed.clone(),
            Json(WorkflowTriggerBody {
                root: Some("company-workflows".to_string()),
                event: "CustomerTicket".to_string(),
                payload: Some(json!({ "ticket_id": "T-1" })),
                actor: Some("test".to_string()),
                create_tasks: true,
            }),
        )
        .await
        .expect("workflow trigger persists");

        assert_eq!(
            response.0["persisted"]["task_ids"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let edge: (String, String) = sqlx::query_as(
            r#"SELECT child.title, parent.title
               FROM task_dependencies d
               JOIN tasks child ON child.id = d.task_id
               JOIN tasks parent ON parent.id = d.depends_on_task_id
               WHERE d.company_id = $1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("compiled after-edge persisted");
        assert_eq!(edge.0, "Review evidence and create proof bead");
        assert_eq!(edge.1, "Triage customer feedback into verified work");
        let (ledger_state, capability_refs): (String, SqlxJson<Value>) = sqlx::query_as(
            "SELECT state, capability_refs FROM tasks WHERE company_id=$1 AND title='Review evidence and create proof bead'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("review bead state");
        assert_eq!(
            ledger_state, "open",
            "dependency edges, not a stale blocked flag, control the live frontier"
        );
        assert!(capability_refs
            .0
            .as_array()
            .unwrap()
            .iter()
            .any(|item| { item["kind"] == "workflow_bead_state" && item["ref"] == "blocked" }));
    }
}

#[cfg(test)]
mod governance_bootstrap_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn legacy_company_can_recover_first_owner_and_token_atomically(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('legacy-owner-recovery', 'Legacy Owner Recovery') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed legacy company without authority");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-legacy-owner-recovery"),
            Some(pool.clone()),
        );

        let issued = issue_principal_token_with_owner_recovery(
            State(state),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".into(),
                expires_in_hours: Some(24 * 30),
                actor: Some("owner".into()),
            }),
            true,
        )
        .await
        .expect("tokenless recovery seeds the first owner credential")
        .0;

        assert_eq!(issued["principal"], json!("owner"));
        assert!(issued["token"]
            .as_str()
            .is_some_and(|token| token.starts_with("hsmp_")));
        let authority: (bool, i64) = sqlx::query_as(
            r#"SELECT
                 EXISTS(SELECT 1 FROM company_agents
                        WHERE company_id=$1 AND name='owner' AND role='owner' AND status='active'),
                 (SELECT count(*) FROM company_principal_tokens
                        WHERE company_id=$1 AND principal='owner' AND status='active'
                          AND expires_at>clock_timestamp())"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("recovered authority");
        assert_eq!(authority, (true, 1));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_creation_bootstrap_seeds_owner_and_show_once_token(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('bootstrap-owner', 'Bootstrap Owner') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");

        let out = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap");
        assert_eq!(out["seeded"], json!(true));
        assert_eq!(out["owner_principal"], json!("owner"));
        let token = out["principal_token"]
            .as_str()
            .expect("plaintext token shown once in the creation response");
        assert!(!token.is_empty());

        let owner_active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name='owner' AND status='active' AND role='owner')",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner agent row");
        assert!(
            owner_active,
            "an active owner agent must exist after bootstrap"
        );
        let active_tokens: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND status='active'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("token count");
        assert_eq!(active_tokens, 1);
        let (stored_hash, receipt_payload): (String, String) = sqlx::query_as(
            r#"SELECT t.token_hash, g.payload::text
               FROM company_principal_tokens t
               JOIN governance_events g ON g.company_id=t.company_id
                 AND g.action=$2 AND g.subject_id=t.id::text
               WHERE t.company_id=$1"#,
        )
        .bind(company_id)
        .bind(RECEIPT_PRINCIPAL_TOKEN)
        .fetch_one(&pool)
        .await
        .expect("hash-only credential storage");
        assert_eq!(stored_hash, hash_principal_token(token));
        assert_ne!(stored_hash, token);
        assert!(
            !receipt_payload.contains(token),
            "receipt leaked plaintext token"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2",
        )
        .bind(company_id)
        .bind(RECEIPT_PRINCIPAL_TOKEN)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert_eq!(
            receipts, 1,
            "issuance must leave the same receipt as the manual path"
        );
        let policy_and_delegation: (bool, bool, bool, i64) = sqlx::query_as(
            r#"SELECT
                 COALESCE((metadata->'work_package_policy'->>'require_principal_token')::boolean, false),
                 COALESCE((metadata->'work_package_policy'->>'enforce_delegation')::boolean, false),
                 NOT EXISTS(SELECT 1 FROM company_delegations d
                        WHERE d.company_id=companies.id AND d.grantee='owner'
                          AND d.action_scope='*' AND d.status='active'
                          AND d.expires_at>clock_timestamp()),
                 (SELECT count(*) FROM company_delegations d
                        WHERE d.company_id=companies.id AND d.grantee='owner'
                          AND d.action_scope<>'*' AND d.status='active'
                          AND d.expires_at>clock_timestamp())
               FROM companies WHERE id=$1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("bootstrap policy and delegation");
        assert_eq!(
            policy_and_delegation,
            (true, true, true, (known_scopes().len() - 1) as i64)
        );

        // The minted token must authenticate through the real verify path.
        let mut tx = pool.begin().await.expect("tx");
        let verified = super::super::work_package_governance::verify_principal_token_tx(
            &mut tx, company_id, token,
        )
        .await
        .expect("verify");
        assert_eq!(verified.map(|(_, p)| p).as_deref(), Some("owner"));

        // Replays (bundle re-imports, onboarding retries) must not mint surprise authority.
        let again = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("second call");
        assert_eq!(again["seeded"], json!(false));
        let still_one: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND status='active'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("token count");
        assert_eq!(still_one, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_identity_bootstrap_rolls_back_the_new_company(pool: sqlx::PgPool) {
        let slug = "bootstrap-atomic-failure";
        let mut tx = pool.begin().await.expect("creation transaction");
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ($1, 'Atomic Failure') RETURNING id",
        )
        .bind(slug)
        .fetch_one(&mut *tx)
        .await
        .expect("provisional company");

        // Occupy the unique owner name with an inactive row. The bootstrap
        // must try to create the required active owner and fail, exactly as a
        // malformed legacy/imported roster would during company creation.
        sqlx::query(
            "INSERT INTO company_agents (company_id,name,role,title,status) VALUES ($1,'owner','owner','broken owner','terminated')",
        )
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("conflicting inactive owner");
        bootstrap_owner_principal_in_tx(&mut tx, company_id, true)
            .await
            .expect_err("identity bootstrap must fail on the conflicting owner");
        tx.rollback().await.expect("rollback aborted creation");

        let company_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE slug=$1)")
                .bind(slug)
                .fetch_one(&pool)
                .await
                .expect("company rollback check");
        assert!(!company_exists, "no identity-less company may survive");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_bootstrap_mints_exactly_one_owner_credential(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('bootstrap-concurrent', 'Bootstrap Concurrent') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let (left, right) = tokio::join!(
            bootstrap_owner_principal(&pool, company_id, true),
            bootstrap_owner_principal(&pool, company_id, true),
        );
        let left = left.expect("left bootstrap");
        let right = right.expect("right bootstrap");
        let seeded = [left["seeded"].as_bool(), right["seeded"].as_bool()]
            .into_iter()
            .filter(|value| *value == Some(true))
            .count();
        assert_eq!(seeded, 1, "exactly one concurrent caller mints authority");
        let counts: (i64, i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                 (SELECT count(*) FROM company_agents WHERE company_id=$1 AND name='owner' AND status='active'),
                 (SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND status='active'),
                 (SELECT count(*) FROM company_delegations WHERE company_id=$1 AND action_scope='*' AND status='active'),
                 (SELECT count(*) FROM company_delegations WHERE company_id=$1 AND action_scope<>'*' AND status='active')"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("authority counts");
        assert_eq!(counts, (1, 1, 0, (known_scopes().len() - 1) as i64));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn batch_import_bootstrap_seeds_owner_without_blocking_manual_mint(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('bootstrap-batch', 'Bootstrap Batch') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");

        let out = bootstrap_owner_principal(&pool, company_id, false)
            .await
            .expect("bootstrap without token");
        assert_eq!(out["principal_token"], Value::Null);

        let owner_active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name='owner' AND status='active' AND role='owner')",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner agent row");
        assert!(owner_active);
        // No token minted: the manual first-token self-issue bootstrap stays available.
        let active_tokens: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND status='active'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("token count");
        assert_eq!(active_tokens, 0);
    }
}

#[cfg(test)]
mod authority_hardening_tests {
    use super::*;

    fn admission(
        company_id: Uuid,
        actor: &str,
    ) -> Extension<super::super::http_api::VerifiedMutationAdmission> {
        Extension(super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: actor.to_string(),
            platform_authority: false,
        })
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_role_cannot_write_company_delegations_directly(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('delegation-narrowing', 'Delegation Narrowing') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let bootstrap = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap owner");
        // 20260810240000 bound authority writes to the credential that
        // authenticated the caller: the raw `company_delegation_grant` is
        // revoked from `hsm_company_runtime`, which may now only reach it via
        // the `_authenticated` wrapper carrying this token's hash.
        let owner_token = bootstrap["principal_token"]
            .as_str()
            .expect("bootstrap mints a show-once owner token")
            .to_owned();
        let owner_token_hash = hash_principal_token(&owner_token);
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner id");
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'plain-worker','research','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed worker");

        let mut conn = pool.acquire().await.expect("conn");
        sqlx::query("SET ROLE hsm_company_runtime")
            .execute(&mut *conn)
            .await
            .expect("assume runtime role");

        for (label, sql) in [
            (
                "insert",
                "INSERT INTO company_delegations
                   (company_id,grantor,grantee,action_scope,expires_at,
                    grantor_kind,grantor_id,grantee_kind,grantee_id)
                 VALUES ($1,'owner','owner','work_packages:daemon',now()+interval '1 hour',
                         'company_agent',$2,'company_agent',$2)",
            ),
            (
                "update",
                "UPDATE company_delegations SET status='revoked' WHERE company_id=$1 AND grantee_id=$2",
            ),
            (
                "delete",
                "DELETE FROM company_delegations WHERE company_id=$1 AND grantee_id=$2",
            ),
        ] {
            let err = sqlx::query(sql)
                .bind(company_id)
                .bind(owner_id)
                .execute(&mut *conn)
                .await
                .expect_err(label);
            let code = err
                .as_database_error()
                .and_then(|d| d.code().map(|c| c.to_string()));
            assert_eq!(
                code.as_deref(),
                Some("42501"),
                "direct {label} must be denied for hsm_company_runtime, got: {err}"
            );
        }

        let granted_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_delegation_grant_authenticated($1,'owner','plain-worker','work_packages:daemon',1,'{}'::jsonb,'company_agent',$2,'company_agent',$3,NULL,false,$4)",
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .bind(&owner_token_hash)
        .fetch_one(&mut *conn)
        .await
        .expect("authenticated definer grant with owner grantor succeeds");

        let err = sqlx::query(
            "SELECT id FROM company_delegation_grant($1,'plain-worker','plain-worker','work_packages:halo',1,'{}'::jsonb,'company_agent',$2,'company_agent',$2)",
        )
        .bind(company_id)
        .bind(worker_id)
        .fetch_one(&mut *conn)
        .await
        .expect_err("non-admin grantor must be refused in SQL");
        let code = err
            .as_database_error()
            .and_then(|d| d.code().map(|c| c.to_string()));
        assert_eq!(
            code.as_deref(),
            Some("42501"),
            "grantor invariant is enforced by the database, got: {err}"
        );

        let changed: i64 =
            // Same authenticated-caller binding as the grant above: the raw
            // `company_delegation_revoke` is revoked from `hsm_company_runtime`.
            sqlx::query_scalar(
                "SELECT company_delegation_revoke_authenticated($1,$2,'owner',NULL,$3)",
            )
                .bind(company_id)
                .bind(granted_id)
                .bind(&owner_token_hash)
                .fetch_one(&mut *conn)
                .await
                .expect("authenticated definer revoke succeeds");
        assert_eq!(changed, 1);

        sqlx::query("RESET ROLE")
            .execute(&mut *conn)
            .await
            .expect("reset role");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_role_cannot_disable_delegation_enforcement_directly(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('policy-narrowing', 'Policy Narrowing') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap owner");
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner id");
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'plain-worker','research','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed worker");

        let mut conn = pool.acquire().await.expect("conn");
        sqlx::query("SET ROLE hsm_company_runtime")
            .execute(&mut *conn)
            .await
            .expect("assume runtime role");

        // The tbh.1 opt-out path: switching enforce_delegation off tenant-wide
        // by writing metadata directly must no longer be reachable.
        let err = sqlx::query(
            "UPDATE companies SET metadata=jsonb_set(COALESCE(metadata,'{}'::jsonb),'{work_package_policy,enforce_delegation}','false'::jsonb,true) WHERE id=$1",
        )
        .bind(company_id)
        .execute(&mut *conn)
        .await
        .expect_err("direct metadata write must be denied");
        let code = err
            .as_database_error()
            .and_then(|d| d.code().map(|c| c.to_string()));
        assert_eq!(code.as_deref(), Some("42501"), "got: {err}");

        // Ordinary columns stay writable — the narrowing is column-level.
        sqlx::query("UPDATE companies SET context_markdown='ok' WHERE id=$1")
            .bind(company_id)
            .execute(&mut *conn)
            .await
            .expect("non-authority columns remain writable");

        // A non-admin principal cannot reach the policy through the routine.
        let err = sqlx::query("SELECT company_work_package_policy_set($1,$2,false,NULL)")
            .bind(company_id)
            .bind(worker_id)
            .execute(&mut *conn)
            .await
            .expect_err("non-admin must be refused");
        let code = err
            .as_database_error()
            .and_then(|d| d.code().map(|c| c.to_string()));
        assert_eq!(code.as_deref(), Some("42501"), "got: {err}");

        // An owner still can.
        sqlx::query("SELECT company_work_package_policy_set($1,$2,false,NULL)")
            .bind(company_id)
            .bind(owner_id)
            .execute(&mut *conn)
            .await
            .expect("owner may change policy");
        let enforced: Option<bool> = sqlx::query_scalar(
            "SELECT (metadata->'work_package_policy'->>'enforce_delegation')::boolean FROM companies WHERE id=$1",
        )
        .bind(company_id)
        .fetch_one(&mut *conn)
        .await
        .expect("read policy");
        assert_eq!(enforced, Some(false), "owner's policy change applied");

        sqlx::query("RESET ROLE")
            .execute(&mut *conn)
            .await
            .expect("reset role");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_role_cannot_write_company_principal_tokens_directly(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('token-narrowing', 'Token Narrowing') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let bootstrap = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap owner");
        // 20260810240000 binds authority writes to the authenticating
        // credential: the raw `company_principal_token_rotate` is revoked from
        // `hsm_company_runtime`, which reaches it only via the `_authenticated`
        // wrapper carrying this token's hash.
        let owner_token_hash = hash_principal_token(
            bootstrap["principal_token"]
                .as_str()
                .expect("bootstrap mints a show-once owner token"),
        );
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner id");
        let retired_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'retired-agent','research','inactive') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed retired agent");

        let mut conn = pool.acquire().await.expect("conn");
        sqlx::query("SET ROLE hsm_company_runtime")
            .execute(&mut *conn)
            .await
            .expect("assume runtime role");

        for (label, sql) in [
            (
                "insert",
                "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
                 VALUES ($1,'owner','beef00',  'forged','company_agent',$2)",
            ),
            (
                "update",
                "UPDATE company_principal_tokens SET principal='attacker' WHERE company_id=$1 AND principal_id=$2",
            ),
            (
                "delete",
                "DELETE FROM company_principal_tokens WHERE company_id=$1 AND principal_id=$2",
            ),
        ] {
            let err = sqlx::query(sql)
                .bind(company_id)
                .bind(owner_id)
                .execute(&mut *conn)
                .await
                .expect_err(label);
            let code = err
                .as_database_error()
                .and_then(|d| d.code().map(|c| c.to_string()));
            assert_eq!(
                code.as_deref(),
                Some("42501"),
                "direct {label} must be denied for hsm_company_runtime, got: {err}"
            );
        }

        // Issuing for an inactive identity is refused by the database, not
        // only by the handler that used to be the sole check.
        let err = sqlx::query(
            "SELECT id FROM company_principal_token_issue($1,'retired-agent','deadbeef',1::bigint,'owner','company_agent',$2)",
        )
        .bind(company_id)
        .bind(retired_id)
        .fetch_one(&mut *conn)
        .await
        .expect_err("inactive principal must be refused");
        let code = err
            .as_database_error()
            .and_then(|d| d.code().map(|c| c.to_string()));
        assert_eq!(code.as_deref(), Some("42501"), "got: {err}");

        let issued: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_principal_token_issue($1,'owner','feed0001',1::bigint,'owner','company_agent',$2)",
        )
        .bind(company_id)
        .bind(owner_id)
        .fetch_one(&mut *conn)
        .await
        .expect("issue for the active owner succeeds");

        // Rotation keeps the rotated token's identity: the caller supplies only
        // the new hash, so it cannot mint a token that authenticates as someone
        // else.
        let rotated: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_principal_token_rotate_authenticated($1,$2,'feed0002','owner',$3)",
        )
        .bind(company_id)
        .bind(issued)
        .bind(&owner_token_hash)
        .fetch_one(&mut *conn)
        .await
        .expect("authenticated rotate succeeds");
        // `hsm_company_runtime` holds no SELECT on `company_principal_tokens`
        // (and the table is under a company-isolation RLS policy), so this
        // read-back must not run on the role-scoped connection -- the row is
        // invisible there, which surfaces as RowNotFound rather than a denial.
        let (rotated_principal, rotated_identity, rotated_from): (String, Option<Uuid>, Option<Uuid>) =
            sqlx::query_as("SELECT principal, principal_id, rotated_from FROM company_principal_tokens WHERE id=$1")
                .bind(rotated)
                .fetch_one(&pool)
                .await
                .expect("read rotated token");
        assert_eq!(rotated_principal, "owner");
        assert_eq!(rotated_identity, Some(owner_id));
        assert_eq!(rotated_from, Some(issued));

        let changed: i64 = sqlx::query_scalar(
            "SELECT company_principal_token_revoke_authenticated($1,$2,'owner',NULL,$3)",
        )
        .bind(company_id)
        .bind(rotated)
        .bind(&owner_token_hash)
        .fetch_one(&mut *conn)
        .await
        .expect("authenticated revoke succeeds");
        assert_eq!(changed, 1);

        sqlx::query("RESET ROLE")
            .execute(&mut *conn)
            .await
            .expect("reset role");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn lifecycle_admin_rejects_claimed_actor_once_tokens_exist(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('authority-hardening', 'Authority Hardening') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let out = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .expect("bootstrap");
        let token = out["principal_token"].as_str().expect("token").to_string();

        // No token header + claimed owner: must be refused outright, even with
        // the work-action `principal_token_required` toggle off (default).
        let mut tx = pool.begin().await.expect("tx");
        let denied =
            resolve_admin_principal_tx(&mut tx, company_id, &HeaderMap::new(), "owner", "operator")
                .await;
        let (status, _) = denied.expect_err("claimed actor must not administer authority");
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        drop(tx);

        // The real token still authenticates.
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            axum::http::HeaderValue::from_str(&token).expect("header"),
        );
        let mut tx = pool.begin().await.expect("tx");
        let (actor, auth) =
            resolve_admin_principal_tx(&mut tx, company_id, &headers, "owner", "operator")
                .await
                .expect("token authenticates");
        assert_eq!(actor, "owner");
        assert!(
            auth.is_some(),
            "authenticated resolution carries auth context"
        );
        drop(tx);

        // Pre-token bootstrap fallback is preserved for a fresh company.
        let fresh_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('authority-fresh', 'Authority Fresh') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed fresh company");
        let mut tx = pool.begin().await.expect("tx");
        let (actor, auth) =
            resolve_admin_principal_tx(&mut tx, fresh_id, &HeaderMap::new(), "owner", "operator")
                .await
                .expect("bootstrap fallback while no tokens exist");
        assert_eq!(actor, "owner");
        assert_eq!(
            auth.as_ref().and_then(|v| v["auth_mode"].as_str()),
            Some("root_transport_recovery")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn forged_external_receipts_do_not_advance_the_halo_gate(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('halo-gate-forgery', 'Halo Gate Forgery') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let clean_payload = json!({
            "report": { "goal": "g", "diagnoses": [], "report_id": "r" },
            "model_id": "test-model",
        });
        // Two caller-shaped clean reports, marked external — the forgery lane.
        for _ in 0..2 {
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id, actor, action, subject_type, subject_id, payload, origin)
                   VALUES ($1, 'attacker', $2, 'halo', 'forged', $3, 'external')"#,
            )
            .bind(company_id)
            .bind(RECEIPT_HALO_REPORT)
            .bind(SqlxJson(clean_payload.clone()))
            .execute(&pool)
            .await
            .expect("insert forged event");
        }

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-halo-gate-forgery-test"),
            Some(pool.clone()),
        );
        let Json(resp) = halo_promotion_gate(
            State(state.clone()),
            Path(company_id),
            Query(HaloPromotionQuery {
                goal: None,
                required_clean_streak: Some(1),
            }),
        )
        .await
        .expect("gate evaluates");
        assert_eq!(
            resp["promotion_ready"],
            json!(false),
            "external rows must never satisfy the promotion gate"
        );
        assert_eq!(resp["trailing_clean_streak"], json!(0));

        // Origin alone is insufficient: even a forged system-shaped row is
        // ineligible without principal-authenticated provenance and a linked
        // durable trace artifact.
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, origin)
               VALUES ($1, 'halo-runner', $2, 'halo', 'real', $3, 'system')"#,
        )
        .bind(company_id)
        .bind(RECEIPT_HALO_REPORT)
        .bind(SqlxJson(clean_payload))
        .execute(&pool)
        .await
        .expect("insert system event");
        let Json(resp) = halo_promotion_gate(
            State(state),
            Path(company_id),
            Query(HaloPromotionQuery {
                goal: None,
                required_clean_streak: Some(1),
            }),
        )
        .await
        .expect("gate evaluates");
        assert_eq!(resp["promotion_ready"], json!(false));
        assert_eq!(resp["trailing_clean_streak"], json!(0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn worker_cannot_grant_delegation_authority(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('delegation-authority', 'Delegation Authority') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner'), ($1, 'worker', 'worker')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new("/tmp/hsm-delegation-authority".into(), Some(pool));
        let owner = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        let mut owner_headers = HeaderMap::new();
        owner_headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            owner["token"].as_str().unwrap().parse().unwrap(),
        );
        let worker = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            owner_headers,
            Json(PrincipalTokenBody {
                principal: "worker".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        let mut worker_headers = HeaderMap::new();
        worker_headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            worker["token"].as_str().unwrap().parse().unwrap(),
        );

        let denied = create_delegation(
            State(state),
            Path(company_id),
            worker_headers,
            admission(company_id, "worker"),
            Json(DelegationBody {
                grantor: "worker".into(),
                grantee: "worker".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: Some("worker".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("workers must not mint their own authority");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn delegation_enforcement_requires_authenticated_principal(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name, metadata) VALUES ('delegation-authn', 'Delegation Authn', '{\"work_package_policy\":{\"enforce_delegation\":true}}') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'worker', 'worker')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new("/tmp/hsm-delegation-authn".into(), Some(pool));
        let denied = persist_daemon_wake(
            State(state),
            Path(company_id),
            HeaderMap::new(),
            Json(DaemonWakeBody {
                path: None,
                content: Some(
                    "---\nname: authn\nschedule: '* * * * *'\nagent: worker\n---\nRun authn test"
                        .into(),
                ),
                source: None,
                actor: Some("worker".into()),
                event: Some(json!({"kind":"manual"})),
                create_bead: false,
            }),
        )
        .await
        .expect_err("delegation enforcement without actor authentication is meaningless");
        assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn inactive_principal_tokens_do_not_block_authority_recovery(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('token-recovery', 'Token Recovery') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_agents (company_id, name, role, status) VALUES ($1, 'former-owner', 'owner', 'inactive'), ($1, 'new-owner', 'owner', 'active')")
            .bind(company_id).execute(&pool).await.unwrap();
        let former_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='former-owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_principal_tokens (company_id, principal, token_hash, expires_at, created_by, principal_kind, principal_id) VALUES ($1, 'former-owner', $2, now()+interval '1 hour', 'former-owner', 'company_agent', $3)")
            .bind(company_id).bind(hash_principal_token("hsmp_dead-recovery-token")).bind(former_id).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        let (actor, auth) = resolve_admin_principal_tx(
            &mut tx,
            company_id,
            &HeaderMap::new(),
            "new-owner",
            "operator",
        )
        .await
        .expect("unusable credentials must not deadlock recovery");
        assert_eq!(actor, "new-owner");
        assert_eq!(
            auth.as_ref().and_then(|v| v["auth_mode"].as_str()),
            Some("root_transport_recovery")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_worker_token_does_not_deadlock_owner_credential_recovery(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('worker-token-recovery', 'Worker Token Recovery') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner'),($1,'worker','worker')")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='worker'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,expires_at,created_by,principal_kind,principal_id) VALUES ($1,'owner',$2,now()-interval '1 minute','owner','company_agent',$3),($1,'worker',$4,now()+interval '1 hour','owner','company_agent',$5)")
            .bind(company_id)
            .bind(hash_principal_token("hsmp_expired-owner"))
            .bind(owner_id)
            .bind(hash_principal_token("hsmp_live-worker"))
            .bind(worker_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new("/tmp/hsm-worker-token-recovery".into(), Some(pool));
        let issued = issue_principal_token(
            State(state),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .expect("root transport can recover an owner credential when only worker tokens remain");
        assert!(issued.0["token"].as_str().is_some());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn non_admin_named_operator_cannot_bootstrap_delegation(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('operator-sentinel', 'Operator Sentinel') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let operator_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'operator','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // The point of this test is *authority*, not authentication: a caller
        // merely named "operator" must be refused 403 rather than 401. Without a
        // credential the route now rejects at the authentication boundary and
        // the sentinel-name check is never reached, so mint the operator a real
        // token and present it.
        let operator_token = "hsmp_operator_sentinel_probe_token";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
             VALUES($1,'operator',$2,'owner','company_agent',$3,now()+interval '1 hour')",
        )
        .bind(company_id)
        .bind(hash_principal_token(operator_token))
        .bind(operator_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut operator_headers = HeaderMap::new();
        operator_headers.insert(PRINCIPAL_TOKEN_HEADER, operator_token.parse().unwrap());
        let state = ConsoleState::new("/tmp/hsm-operator-sentinel".into(), Some(pool));
        let denied = create_delegation(
            State(state),
            Path(company_id),
            operator_headers,
            admission(company_id, "operator"),
            Json(DelegationBody {
                grantor: "operator".into(),
                grantee: "operator".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: Some("operator".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("a sentinel name must not confer administrator authority");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bootstrap_ensures_named_owner_when_a_different_admin_exists(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('bootstrap-admin-only', 'Bootstrap Admin Only') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'boss', 'admin')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let out = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .unwrap();
        let owner_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name='owner' AND status='active' AND role='owner')")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert!(owner_exists);
        let mut tx = pool.begin().await.unwrap();
        let verified = super::super::work_package_governance::verify_principal_token_tx(
            &mut tx,
            company_id,
            out["principal_token"].as_str().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(verified.map(|(_, p)| p).as_deref(), Some("owner"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_token_cannot_be_rotated(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('expired-rotation', 'Expired Rotation') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new("/tmp/hsm-expired-rotation".into(), Some(pool.clone()));
        let valid = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let expired_id: Uuid = sqlx::query_scalar("INSERT INTO company_principal_tokens (company_id, principal, token_hash, expires_at, created_by, principal_kind, principal_id) VALUES ($1, 'owner', $2, now()-interval '1 minute', 'owner', 'company_agent', $3) RETURNING id")
            .bind(company_id).bind(hash_principal_token("hsmp_expired-rotation-token")).bind(owner_id).fetch_one(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            valid["token"].as_str().unwrap().parse().unwrap(),
        );
        let denied =
            rotate_principal_token(State(state), Path((company_id, expired_id)), headers, None)
                .await
                .expect_err("rotation must not revive expired authority");
        assert!(matches!(
            denied.0,
            StatusCode::NOT_FOUND | StatusCode::CONFLICT
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn inactive_grantor_invalidates_delegation(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('grantor-validity', 'Grantor Validity') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner'), ($1, 'worker', 'worker')")
            .bind(company_id).execute(&pool).await.unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='worker'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_delegations (company_id, grantor, grantee, action_scope, expires_at, grantor_kind, grantor_id, grantee_kind, grantee_id) VALUES ($1, 'owner', 'worker', $2, now()+interval '1 hour', 'company_agent', $3, 'company_agent', $4)")
            .bind(company_id).bind(SCOPE_DAEMON).bind(owner_id).bind(worker_id).execute(&pool).await.unwrap();
        sqlx::query(
            "UPDATE company_agents SET status='inactive' WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let governance = governance_context_tx(&mut tx, company_id, "worker", SCOPE_DAEMON, None)
            .await
            .unwrap();
        assert_eq!(governance["delegation"]["mode"], "unscoped_bearer");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_delegation_must_be_expiring_and_unique(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('grant-uniqueness', 'Grant Uniqueness') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_agents (company_id, name, role) VALUES ($1, 'owner', 'owner'), ($1, 'worker', 'worker')")
            .bind(company_id).execute(&pool).await.unwrap();
        let state = ConsoleState::new("/tmp/hsm-grant-uniqueness".into(), Some(pool));
        let owner = issue_principal_token(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(PrincipalTokenBody {
                principal: "owner".into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            owner["token"].as_str().unwrap().parse().unwrap(),
        );
        let no_expiry = create_delegation(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            admission(company_id, "owner"),
            Json(DelegationBody {
                grantor: "owner".into(),
                grantee: "worker".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: None,
                actor: Some("owner".into()),
                parent_delegation_id: None,
                redelegable: false,
            }),
        )
        .await
        .expect_err("new delegations must expire");
        assert_eq!(no_expiry.0, StatusCode::BAD_REQUEST);
        let body = || {
            Json(DelegationBody {
                grantor: "owner".into(),
                grantee: "worker".into(),
                action_scope: SCOPE_DAEMON.into(),
                expires_in_hours: Some(1),
                actor: Some("owner".into()),
                parent_delegation_id: None,
                redelegable: false,
            })
        };
        let _ = create_delegation(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            admission(company_id, "owner"),
            body(),
        )
        .await
        .unwrap();
        let duplicate = create_delegation(
            State(state),
            Path(company_id),
            headers,
            admission(company_id, "owner"),
            body(),
        )
        .await
        .expect_err("duplicate active grant rejected");
        assert_eq!(duplicate.0, StatusCode::CONFLICT);
    }
}

#[cfg(test)]
mod signing_key_enrolment_tests {
    //! Tier 1 of `hsm-collab-layer-trustworthy-core-eoqe.3`: enrol a public key
    //! so a HUMAN can produce an attributable event. Before this, a HITL record
    //! was a row the server wrote, so it was only ever as trustworthy as the
    //! server.
    use super::*;
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    use ed25519_dalek::{Signer, SigningKey};

    async fn owner_company(pool: &sqlx::PgPool, slug: &str) -> (Uuid, HeaderMap) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let out = bootstrap_owner_principal(pool, company_id, true)
            .await
            .expect("bootstrap owner");
        let token = out["principal_token"].as_str().expect("token").to_string();
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().expect("header"));
        (company_id, headers)
    }

    fn keypair(seed: u8) -> (SigningKey, String) {
        let signing = SigningKey::from_bytes(&[seed; 32]);
        let public = BASE64.encode(signing.verifying_key().to_bytes());
        (signing, public)
    }

    fn body(principal: &str, kind: &str, public_key: &str) -> SigningKeyBody {
        SigningKeyBody {
            principal: principal.into(),
            principal_kind: kind.into(),
            public_key_base64: public_key.into(),
            expires_at: None,
            rotated_from: None,
            actor: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_enrolled_human_can_produce_an_attributable_event(pool: sqlx::PgPool) {
        let (company_id, headers) = owner_company(&pool, "enrol-human").await;
        let (signing, public) = keypair(71);
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-enrol-human"),
            Some(pool.clone()),
        );

        let out = register_signing_key_route(
            State(state),
            Path(company_id),
            headers,
            Json(body("cno", "human", &public)),
        )
        .await
        .expect("an owner may enrol a human key")
        .0;
        assert_eq!(out["principal_kind"], json!("human"));
        let key_id = out["key_id"].as_str().expect("key_id").to_string();

        // The point of the whole tier: a human signs, and a reader with only
        // the database can establish it was them.
        let payload = json!({"decision": "approve", "subject": "deploy"});
        let signature = BASE64.encode(
            signing
                .sign(&super::super::event_signatures::signing_payload(
                    super::super::event_signatures::DOMAIN_HITL_OVERRIDE,
                    company_id,
                    &super::super::event_signatures::payload_digest(&payload),
                ))
                .to_bytes(),
        );
        let signer = super::super::event_signatures::verify_signed_event(
            &pool,
            company_id,
            super::super::event_signatures::DOMAIN_HITL_OVERRIDE,
            &payload,
            super::super::event_signatures::SignedEnvelope {
                key_id: &key_id,
                signature_base64: &signature,
                recorded_at: chrono::Utc::now(),
            },
        )
        .await
        .expect("the human's signature verifies against the registry");
        assert_eq!(signer.principal, "cno");
        assert_eq!(signer.principal_kind, "human");

        // And the enrolment itself left a receipt naming who did it.
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3",
        )
        .bind(company_id)
        .bind(RECEIPT_SIGNING_KEY_REGISTER)
        .bind(&key_id)
        .fetch_one(&pool)
        .await
        .expect("read receipts");
        assert_eq!(receipts, 1, "enrolment must be attributable too");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn enrolment_requires_an_authenticated_admin(pool: sqlx::PgPool) {
        // Enrolling a key mints the ability to author events as `principal`, so
        // an unauthenticated caller must not be able to manufacture an identity.
        let (company_id, _) = owner_company(&pool, "enrol-unauth").await;
        let (_, public) = keypair(72);
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-enrol-unauth"),
            Some(pool.clone()),
        );
        let (status, _) = register_signing_key_route(
            State(state),
            Path(company_id),
            HeaderMap::new(),
            Json(body("cno", "human", &public)),
        )
        .await
        .expect_err("anonymous enrolment must fail");
        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
            "got {status}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_agent_key_must_name_a_real_active_agent(pool: sqlx::PgPool) {
        // Agent attribution points at a registry row, not a free-text label.
        let (company_id, headers) = owner_company(&pool, "enrol-ghost").await;
        let (_, public) = keypair(73);
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-enrol-ghost"),
            Some(pool.clone()),
        );
        let (status, _) = register_signing_key_route(
            State(state),
            Path(company_id),
            headers,
            Json(body("ghost-agent", "company_agent", &public)),
        )
        .await
        .expect_err("a key for a non-existent agent must be refused");
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unusable_key_material_is_refused_at_enrolment(pool: sqlx::PgPool) {
        let (company_id, headers) = owner_company(&pool, "enrol-malformed").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-enrol-malformed"),
            Some(pool.clone()),
        );
        let (status, _) = register_signing_key_route(
            State(state),
            Path(company_id),
            headers,
            Json(body("cno", "human", "not-base64!!")),
        )
        .await
        .expect_err("unusable key material must be refused at the door");
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revocation_is_admin_gated_and_leaves_a_receipt(pool: sqlx::PgPool) {
        let (company_id, headers) = owner_company(&pool, "enrol-revoke").await;
        let (_, public) = keypair(74);
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-enrol-revoke"),
            Some(pool.clone()),
        );
        let out = register_signing_key_route(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(body("cno", "human", &public)),
        )
        .await
        .expect("enrol")
        .0;
        let key_id = out["key_id"].as_str().expect("key_id").to_string();

        let (status, _) = revoke_signing_key_route(
            State(state.clone()),
            Path((company_id, key_id.clone())),
            HeaderMap::new(),
            None,
        )
        .await
        .expect_err("anonymous revocation must fail");
        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
            "got {status}"
        );

        let _ = revoke_signing_key_route(
            State(state.clone()),
            Path((company_id, key_id.clone())),
            headers.clone(),
            Some(Json(SigningKeyRevokeBody {
                actor: None,
                reason: Some("rotated out".into()),
                compromised: Some(false),
            })),
        )
        .await
        .expect("an owner may revoke");

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3",
        )
        .bind(company_id)
        .bind(RECEIPT_SIGNING_KEY_REVOKE)
        .bind(&key_id)
        .fetch_one(&pool)
        .await
        .expect("read receipts");
        assert_eq!(receipts, 1);

        // One-shot: the registry refuses a second revocation.
        let (status, _) =
            revoke_signing_key_route(State(state), Path((company_id, key_id)), headers, None)
                .await
                .expect_err("re-revocation must be refused");
        assert_eq!(status, StatusCode::CONFLICT);
    }
}

#[cfg(test)]
mod org_chart_authority_tests {
    //! Sub-delegation bounded by `company_agents.reports_to`.
    //!
    //! Before this, every delegation check required the grantor to be an active
    //! owner/admin, so the authority graph was one hop deep and a manager in the
    //! middle of a chart could grant nothing to anyone. These tests pin the shape
    //! that replaced it: a grant may be carved from a grant, but only by whoever
    //! holds it, only for someone beneath them, and only for as long and as wide
    //! as what they hold.
    //!
    //! Most of them write to `company_delegations` directly rather than through
    //! the HTTP handler. That is deliberate — it proves the invariants live in the
    //! row trigger and therefore hold for any writer, not just the one endpoint.
    use super::*;
    use crate::company_os::work_package_governance::{SCOPE_ANY, SCOPE_MEMORY, SCOPE_TASKS};

    // ── Org-chart sub-delegation (hsm org-chart-authority) ──────────────────
    //
    // Fixture shape, shared by the tests below:
    //
    //     exec (owner)
    //      └── cos
    //           ├── mgr ── builder
    //           └── other_mgr ── other_builder
    //
    // Returns (company_id, [exec, cos, mgr, builder, other_mgr, other_builder]).
    async fn org_chart_fixture(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Vec<Uuid>) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");

        let mut ids = Vec::new();
        for (name, role, parent) in [
            ("exec", "owner", None),
            ("cos", "Chief of Staff", Some(0usize)),
            ("mgr", "Engineering Lead", Some(1)),
            ("builder", "worker", Some(2)),
            ("other-mgr", "Research Lead", Some(1)),
            ("other-builder", "worker", Some(4)),
        ] {
            let reports_to = parent.map(|i| ids[i]);
            let id = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO company_agents (company_id,name,role,status,reports_to) \
                 VALUES ($1,$2,$3,'active',$4) RETURNING id",
            )
            .bind(company_id)
            .bind(name)
            .bind(role)
            .bind(reports_to)
            .fetch_one(pool)
            .await
            .unwrap_or_else(|e| panic!("seed agent {name}: {e}"));
            ids.push(id);
        }
        (company_id, ids)
    }

    /// Issue a grant straight at the table, bypassing the HTTP handler, so these tests
    /// exercise the row trigger rather than the handler's own checks. That is the
    /// stronger assertion: the invariants have to hold for any writer.
    #[allow(clippy::too_many_arguments)]
    async fn grant(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        grantor: (&str, Uuid),
        grantee: (&str, Uuid),
        scope: &str,
        days: i64,
        parent: Option<Uuid>,
        depth: i16,
        redelegable: bool,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_delegations \
               (company_id, grantor, grantee, action_scope, status, expires_at, \
                grantor_kind, grantor_id, grantee_kind, grantee_id, \
                parent_delegation_id, depth, redelegable) \
             VALUES ($1,$2,$3,$4,'active', now() + make_interval(days => $5::int), \
                     'company_agent',$6,'company_agent',$7,$8,$9,$10) \
             RETURNING id",
        )
        .bind(company_id)
        .bind(grantor.0)
        .bind(grantee.0)
        .bind(scope)
        .bind(days as i32)
        .bind(grantor.1)
        .bind(grantee.1)
        .bind(parent)
        .bind(depth)
        .bind(redelegable)
        .fetch_one(pool)
        .await
    }

    async fn resolves(pool: &sqlx::PgPool, company_id: Uuid, actor: &str, scope: &str) -> bool {
        let mut tx = pool.begin().await.unwrap();
        let found = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM company_active_delegation($1,$2,$3,true)",
        )
        .bind(company_id)
        .bind(actor)
        .bind(scope)
        .fetch_optional(&mut *tx)
        .await
        .expect("delegation lookup");
        tx.rollback().await.unwrap();
        found.is_some()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_manager_can_carve_a_grant_for_its_own_report(pool: sqlx::PgPool) {
        let (company_id, a) = org_chart_fixture(&pool, "subdel-happy").await;
        let (exec, cos, mgr, builder) = (a[0], a[1], a[2], a[3]);

        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .expect("owner may issue a root grant");

        let carved = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            20,
            Some(root),
            1,
            true,
        )
        .await
        .expect("the CoS holds a redelegable grant, so it may carve one for its report");

        grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("builder", builder),
            SCOPE_TASKS,
            10,
            Some(carved),
            2,
            false,
        )
        .await
        .expect("and the manager may carve one for its own report");

        // The whole point: authority reaches the bottom of the chart, three hops from
        // the only owner/admin in the company.
        assert!(resolves(&pool, company_id, "builder", SCOPE_TASKS).await);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_carve_out_can_widen_neither_scope_nor_lifetime(pool: sqlx::PgPool) {
        let (company_id, a) = org_chart_fixture(&pool, "subdel-widen").await;
        let (exec, cos, mgr) = (a[0], a[1], a[2]);
        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .unwrap();

        let wider_scope = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_MEMORY,
            10,
            Some(root),
            1,
            false,
        )
        .await;
        assert!(
            wider_scope.is_err(),
            "a carve-out must not reach a scope the parent never held"
        );

        let wildcard = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_ANY,
            10,
            Some(root),
            1,
            false,
        )
        .await;
        assert!(
            wildcard.is_err(),
            "platform authority must not be reachable by sub-delegation"
        );

        let longer = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            90,
            Some(root),
            1,
            false,
        )
        .await;
        assert!(
            longer.is_err(),
            "a carve-out must not outlive the grant it came from"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_grant_cannot_leave_the_grantors_subtree(pool: sqlx::PgPool) {
        let (company_id, a) = org_chart_fixture(&pool, "subdel-subtree").await;
        let (exec, cos, mgr, other_builder) = (a[0], a[1], a[2], a[5]);
        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .unwrap();
        let carved = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            20,
            Some(root),
            1,
            true,
        )
        .await
        .unwrap();

        // other_builder reports to other_mgr, a sibling branch under the same CoS.
        let sideways = grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("other-builder", other_builder),
            SCOPE_TASKS,
            10,
            Some(carved),
            2,
            false,
        )
        .await;
        assert!(
            sideways.is_err(),
            "a manager must not reach into a sibling branch"
        );

        // Upward is refused for the same reason, from the other direction.
        let upward = grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("cos", cos),
            SCOPE_TASKS,
            10,
            Some(carved),
            2,
            false,
        )
        .await;
        assert!(
            upward.is_err(),
            "a manager must not grant to its own manager"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoking_a_root_grant_collapses_everything_beneath_it(pool: sqlx::PgPool) {
        let (company_id, a) = org_chart_fixture(&pool, "subdel-revoke").await;
        let (exec, cos, mgr, builder) = (a[0], a[1], a[2], a[3]);
        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .unwrap();
        let carved = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            20,
            Some(root),
            1,
            true,
        )
        .await
        .unwrap();
        let leaf = grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("builder", builder),
            SCOPE_TASKS,
            10,
            Some(carved),
            2,
            false,
        )
        .await
        .unwrap();
        assert!(resolves(&pool, company_id, "builder", SCOPE_TASKS).await);

        sqlx::query(
            "UPDATE company_delegations SET status='revoked', revoked_at=now() WHERE id=$1",
        )
        .bind(root)
        .execute(&pool)
        .await
        .unwrap();

        assert!(
            !resolves(&pool, company_id, "builder", SCOPE_TASKS).await,
            "revoking the root must collapse the whole subtree"
        );
        assert!(
            !resolves(&pool, company_id, "mgr", SCOPE_TASKS).await,
            "and every intermediate link with it"
        );

        // Collapse is a read-time property, not a cascade of writes: the leaf row is
        // untouched, so the ledger never claims the builder's grant was independently
        // revoked when it was only orphaned.
        let leaf_status: String =
            sqlx::query_scalar("SELECT status FROM company_delegations WHERE id=$1")
                .bind(leaf)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(leaf_status, "active");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_locking_and_preflight_paths_agree(pool: sqlx::PgPool) {
        // These were two hand-copied predicates before sub-delegation and are now one
        // SQL function behind a flag. Drift here does not fail loudly — it makes the
        // preflight guard admit what the handler refuses — so it is worth asserting
        // rather than assuming.
        let (company_id, a) = org_chart_fixture(&pool, "subdel-parity").await;
        let (exec, cos, mgr, builder) = (a[0], a[1], a[2], a[3]);
        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .unwrap();
        let carved = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            20,
            Some(root),
            1,
            true,
        )
        .await
        .unwrap();
        grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("builder", builder),
            SCOPE_TASKS,
            10,
            Some(carved),
            2,
            false,
        )
        .await
        .unwrap();

        for (actor, label) in [
            ("builder", "a live three-hop chain"),
            ("mgr", "a live two-hop chain"),
            ("cos", "a root grant"),
            ("other-builder", "no grant at all"),
            ("nobody", "an actor that is not in the company"),
        ] {
            let mut tx = pool.begin().await.unwrap();
            let locked = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM company_active_delegation($1,$2,$3,true)",
            )
            .bind(company_id)
            .bind(actor)
            .bind(SCOPE_TASKS)
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
            let preflight = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM company_active_delegation($1,$2,$3,false)",
            )
            .bind(company_id)
            .bind(actor)
            .bind(SCOPE_TASKS)
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
            tx.rollback().await.unwrap();
            assert_eq!(
                locked, preflight,
                "locked and preflight disagreed on {label}"
            );
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_chart_and_the_chain_are_both_depth_bounded(pool: sqlx::PgPool) {
        let (company_id, a) = org_chart_fixture(&pool, "subdel-depth").await;
        let (exec, cos, mgr, builder) = (a[0], a[1], a[2], a[3]);

        // A cycle in the chart would make every authority walk non-terminating.
        let cycle = sqlx::query("UPDATE company_agents SET reports_to=$1 WHERE id=$2")
            .bind(builder)
            .bind(cos)
            .execute(&pool)
            .await;
        assert!(cycle.is_err(), "reports_to must refuse a cycle");

        let self_ref = sqlx::query("UPDATE company_agents SET reports_to=$1 WHERE id=$1")
            .bind(mgr)
            .execute(&pool)
            .await;
        assert!(self_ref.is_err(), "reports_to must refuse self-reference");

        // Build the chain out to the cap, then one past it.
        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .unwrap();
        let d1 = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            20,
            Some(root),
            1,
            true,
        )
        .await
        .unwrap();
        let d2 = grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("builder", builder),
            SCOPE_TASKS,
            10,
            Some(d1),
            2,
            true,
        )
        .await
        .unwrap();

        let mut parent = d2;
        let mut below = builder;
        let mut below_name = "builder".to_string();
        let mut depth: i16 = 3;
        let mut last_ok = None;
        while depth <= 5 {
            let name = format!("deep{depth}");
            let id = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO company_agents (company_id,name,role,status,reports_to) \
                 VALUES ($1,$2,'worker','active',$3) RETURNING id",
            )
            .bind(company_id)
            .bind(&name)
            .bind(below)
            .fetch_one(&pool)
            .await
            .unwrap();
            // Each level gets a strictly shorter life than its parent. Passing the
            // same duration at both levels fails, and correctly so: `now()` advances
            // between the two inserts, so an equal-duration child expires microseconds
            // *after* its parent and the lifetime invariant refuses it. That is the
            // rule biting at sub-millisecond resolution, not a rounding artifact.
            let issued = grant(
                &pool,
                company_id,
                (below_name.as_str(), below),
                (name.as_str(), id),
                SCOPE_TASKS,
                8 - i64::from(depth),
                Some(parent),
                depth,
                true,
            )
            .await;
            if depth <= 4 {
                let issued =
                    issued.unwrap_or_else(|e| panic!("depth {depth} should be allowed: {e}"));
                last_ok = Some(issued);
                parent = issued;
                below = id;
                below_name = name;
            } else {
                assert!(issued.is_err(), "depth 5 must be refused");
            }
            depth += 1;
        }
        assert!(last_ok.is_some(), "the chain should have reached the cap");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn re_parenting_revokes_the_grants_it_invalidates(pool: sqlx::PgPool) {
        let (company_id, a) = org_chart_fixture(&pool, "subdel-reparent").await;
        let (exec, cos, mgr, builder, other_mgr) = (a[0], a[1], a[2], a[3], a[4]);
        let root = grant(
            &pool,
            company_id,
            ("exec", exec),
            ("cos", cos),
            SCOPE_TASKS,
            30,
            None,
            0,
            true,
        )
        .await
        .unwrap();
        let carved = grant(
            &pool,
            company_id,
            ("cos", cos),
            ("mgr", mgr),
            SCOPE_TASKS,
            20,
            Some(root),
            1,
            true,
        )
        .await
        .unwrap();
        let leaf = grant(
            &pool,
            company_id,
            ("mgr", mgr),
            ("builder", builder),
            SCOPE_TASKS,
            10,
            Some(carved),
            2,
            false,
        )
        .await
        .unwrap();

        // Move the builder to the other branch. The manager's grant to it is now
        // pointing outside its own subtree, so it must not survive as a live grant.
        sqlx::query("UPDATE company_agents SET reports_to=$1 WHERE id=$2")
            .bind(other_mgr)
            .bind(builder)
            .execute(&pool)
            .await
            .unwrap();

        let (status, reason): (String, Option<String>) =
            sqlx::query_as("SELECT status, revocation_reason FROM company_delegations WHERE id=$1")
                .bind(leaf)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            status, "revoked",
            "re-parenting must revoke the orphaned grant"
        );
        assert!(
            reason.unwrap_or_default().contains("reports_to"),
            "and say why, so the change is auditable rather than silent"
        );

        // The CoS's grant to the manager is untouched: that relationship still holds.
        let untouched: String =
            sqlx::query_scalar("SELECT status FROM company_delegations WHERE id=$1")
                .bind(carved)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(untouched, "active");
    }
}
