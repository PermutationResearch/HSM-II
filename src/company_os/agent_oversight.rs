//! Member-reserved authority and model-backed agent auto-suspension.
//!
//! Adapted from the agent-operated-company governance policy
//! (General-Legal/agent-operated-company, AI Governance Policy §6 and §10):
//!
//! - **Member-reserved actions** expand authority, so only an active human
//!   owner takes them: granting owner/admin, changing an owner's standing,
//!   changing a model-backed agent's model binding, granting a root delegation,
//!   minting a credential that acts as an owner, lifting a malfunction flag,
//!   and deciding an approval whose request declares
//!   `required_authority: "owner"`. Succession is the one exception: while the
//!   company has no active human owner, an admin may install a human agent as
//!   owner, and nothing else.
//! - **Auto-suspension**: a model-driven principal holds no authority while the
//!   company has no active human owner, or while an unlifted malfunction flag
//!   names its agent. Suspension is derived on every read, never stored as
//!   agent status, and a read failure refuses rather than admits.
//!
//! The rules live here; dispatch (`http_worker`), tool admission
//! (`model_gateway` → `ToolRegistry`), principal-token mutation admission
//! (`http_ops`), and signed run-capability actions each call in.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db};

/// Refusal code for every suspended-principal refusal; `reason_code` says why.
pub(crate) const CODE_AGENT_SUSPENDED: &str = "agent_suspended";
pub(crate) const REASON_OVERSIGHT_VACANT: &str = "oversight_vacant";
pub(crate) const REASON_MALFUNCTION_FLAGGED: &str = "agent_malfunction_flagged";
pub(crate) const REASON_OWNER_REQUIRED: &str = "member_reserved_owner_required";
pub(crate) const REASON_DECIDER_NOT_HUMAN: &str = "approval_decider_not_human";
/// Approval request payload key a producer sets to reserve the decision.
pub(crate) const REQUIRED_AUTHORITY_KEY: &str = "required_authority";

/// Required authority value: an active human owner or admin.
pub(crate) const OWNER_OR_ADMIN_AUTHORITY: &str = "owner_or_admin";

/// Whether a stored `required_authority` value is one this server enforces.
pub(crate) fn is_known_required_authority(value: &str) -> bool {
    value.eq_ignore_ascii_case("owner") || value.eq_ignore_ascii_case(OWNER_OR_ADMIN_AUTHORITY)
}

/// Authority required to decide an approval for a server-derived effect class.
///
/// Consequential classes already require a human gate in the tool and
/// extension contracts; deciding them takes an owner or admin. Lower-impact
/// local/database edits may be approved by any active human member when
/// another policy asks for review. A class this server does not recognize
/// fails closed to owner-only.
pub(crate) fn required_authority_for_effect_class(effect_class: &str) -> Option<&'static str> {
    match effect_class.trim().to_ascii_lowercase().as_str() {
        "pure" | "read_only" | "network_request" | "local_artifact" | "database_mutation"
        | "workspace_mutation" | "file_modification" => None,
        "external_mutation"
        | "financial_effect"
        | "communication_effect"
        | "identity_or_permission_change"
        | "destructive_effect"
        | "code_execution"
        | "notification"
        | "unclassified_mutation" => Some(OWNER_OR_ADMIN_AUTHORITY),
        _ => Some("owner"),
    }
}

#[cfg(test)]
mod effect_authority_tests {
    use super::{required_authority_for_effect_class, OWNER_OR_ADMIN_AUTHORITY};

    #[test]
    fn consequential_effect_classes_need_an_owner_or_admin() {
        for effect in [
            "external_mutation",
            "financial_effect",
            "communication_effect",
            "identity_or_permission_change",
            "destructive_effect",
            "code_execution",
            "notification",
            "unclassified_mutation",
        ] {
            assert_eq!(
                required_authority_for_effect_class(effect),
                Some(OWNER_OR_ADMIN_AUTHORITY),
                "{effect}"
            );
        }
    }

    #[test]
    fn unknown_effect_classes_fail_closed_to_owner() {
        assert_eq!(
            required_authority_for_effect_class("future_unknown_effect"),
            Some("owner")
        );
        assert_eq!(required_authority_for_effect_class(""), Some("owner"));
    }

    #[test]
    fn bounded_local_effects_do_not_gain_reserved_authority() {
        for effect in [
            "pure",
            "read_only",
            "network_request",
            "local_artifact",
            "database_mutation",
            "workspace_mutation",
            "file_modification",
        ] {
            assert_eq!(required_authority_for_effect_class(effect), None);
        }
    }
}

const REASON_MAX_CHARS: usize = 2_000;

/// Why a model-driven principal is suspended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Suspension {
    /// The company has no active human owner to oversee its agents.
    OversightVacant,
    /// An unlifted malfunction flag names this agent.
    MalfunctionFlagged { agent_id: Uuid, flag_id: Uuid },
}

impl Suspension {
    pub(crate) fn reason_code(&self) -> &'static str {
        match self {
            Self::OversightVacant => REASON_OVERSIGHT_VACANT,
            Self::MalfunctionFlagged { .. } => REASON_MALFUNCTION_FLAGGED,
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            Self::OversightVacant => "agent authority is suspended: the company has no active human owner; an owner must be restored before agents can act".to_string(),
            Self::MalfunctionFlagged { agent_id, flag_id } => format!(
                "agent {agent_id} is suspended by malfunction flag {flag_id}; an owner must lift it"
            ),
        }
    }

    /// The HTTP refusal every enforcement point returns (423 Locked).
    pub(crate) fn refusal(&self) -> (StatusCode, Json<Value>) {
        let mut body = json!({
            "error": self.detail(),
            "code": CODE_AGENT_SUSPENDED,
            "reason_code": self.reason_code(),
        });
        if let Self::MalfunctionFlagged { agent_id, flag_id } = self {
            body["agent_id"] = json!(agent_id);
            body["malfunction_flag_id"] = json!(flag_id);
        }
        (StatusCode::LOCKED, Json(body))
    }

    fn projection(&self) -> Value {
        json!({ "suspended": true, "reason_code": self.reason_code(), "detail": self.detail() })
    }
}

/// True when the company has a reachable human owner: an owner membership
/// whose identity can authenticate through an active, authorized device, or
/// the adapter-less owner-agent bootstrap exception. One SQL definition
/// (migration 20261006011000), shared with `company_agent_role_set`.
pub(crate) async fn company_has_active_human_owner_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT public.company_has_active_human_owner($1)")
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
}

/// Suspension for a model-driven context acting as any of `agent_ids`.
///
/// Callers pass only model-driven contexts (a worker run, a tool call inside
/// a run, a model-backed principal): human principals are never suspended.
/// Installs the tenant context itself because the flag ledger forces RLS, and
/// a read without it would see no flags and admit.
pub(crate) async fn suspension_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_ids: &[Uuid],
) -> Result<Option<Suspension>, sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    if !company_has_active_human_owner_tx(tx, company_id).await? {
        return Ok(Some(Suspension::OversightVacant));
    }
    if agent_ids.is_empty() {
        return Ok(None);
    }
    let flag: Option<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT id, agent_id FROM company_agent_malfunction_flags
           WHERE company_id=$1 AND agent_id = ANY($2) AND lifted_at IS NULL
           ORDER BY flagged_at, id
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(agent_ids)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(flag.map(|(flag_id, agent_id)| Suspension::MalfunctionFlagged { agent_id, flag_id }))
}

/// [`suspension_tx`] on its own read-only tenant transaction.
pub(crate) async fn suspension(
    pool: &PgPool,
    company_id: Uuid,
    agent_ids: &[Uuid],
) -> Result<Option<Suspension>, sqlx::Error> {
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await?;
    let result = suspension_tx(&mut tx, company_id, agent_ids).await?;
    tx.rollback().await?;
    Ok(result)
}

/// Suspension for an authenticated principal name. Human agent rows are never
/// suspended; model-backed agent rows and runtime agent bindings are.
pub(crate) async fn principal_suspension_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<Option<Suspension>, sqlx::Error> {
    let agent: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT id, principal_kind = 'model' FROM company_agents WHERE company_id=$1 AND name=$2",
    )
    .bind(company_id)
    .bind(principal)
    .fetch_optional(&mut **tx)
    .await?;
    match agent {
        Some((_, false)) => Ok(None),
        Some((agent_id, true)) => suspension_tx(tx, company_id, &[agent_id]).await,
        None => {
            let runtime_binding: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM agent_bindings WHERE company_id=$1 AND label=$2)",
            )
            .bind(company_id)
            .bind(principal)
            .fetch_one(&mut **tx)
            .await?;
            if runtime_binding {
                suspension_tx(tx, company_id, &[]).await
            } else {
                Ok(None)
            }
        }
    }
}

/// True when `principal` is driven by a model: a model-backed agent row, a
/// runtime agent binding, a run's own requester identity (`run:<id>`), or an
/// active principal token authenticating as `principal` that is bound to an
/// agent binding or to a company agent that is missing or model-backed. The
/// token clause matters because a token's principal text need not equal its
/// agent's current name. Humans (agent rows whose principal_kind is human,
/// `human_membership` tokens, operators) are not. The SQL twin is
/// `public.company_principal_is_model_driven` (migration 20261006120000);
/// both must agree.
pub(crate) async fn principal_is_model_driven_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<bool, sqlx::Error> {
    let principal = principal.trim();
    if principal.starts_with("run:") {
        return Ok(true);
    }
    // The identity tables carry tenant RLS; a read without the tenant context
    // would see no rows and classify a model as human.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM company_agents
                          WHERE company_id=$1 AND name=$2 AND principal_kind='model')
               OR EXISTS(SELECT 1 FROM agent_bindings WHERE company_id=$1 AND label=$2)
               OR EXISTS(SELECT 1 FROM company_principal_tokens token
                           LEFT JOIN company_agents agent
                             ON agent.company_id=token.company_id AND agent.id=token.principal_id
                          WHERE token.company_id=$1 AND token.principal=$2
                            AND token.status='active'
                            AND (token.principal_kind='agent_binding'
                                 OR (token.principal_kind='company_agent'
                                     AND (agent.id IS NULL OR agent.principal_kind='model'))))"#,
    )
    .bind(company_id)
    .bind(principal)
    .fetch_one(&mut **tx)
    .await
}

/// 403 for an approval decision attempted by a model-driven principal.
pub(crate) fn decider_not_human() -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "approvals are decided by people; an agent cannot approve or reject them",
            "code": REASON_DECIDER_NOT_HUMAN,
            "reason_code": REASON_DECIDER_NOT_HUMAN,
        })),
    )
}

/// True when `actor` is an active owner agent row with no model adapter.
pub(crate) async fn is_active_human_owner_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM company_agents
             WHERE company_id=$1 AND name=$2 AND status='active'
               AND lower(role)='owner' AND adapter_type IS NULL)"#,
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
}

/// A human credential must never fall back to a same-named legacy agent row.
/// Callers already revalidated admission under the company authority lock.
pub(crate) async fn legacy_agent_authority_token_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<bool, sqlx::Error> {
    let Some(value) = governance.get("principal_token_id") else {
        return Ok(true);
    };
    let Some(token_id) = value.as_str().and_then(|value| Uuid::parse_str(value).ok()) else {
        return Ok(false);
    };
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_principal_tokens WHERE company_id=$1 AND id=$2 AND principal=$3 AND principal_kind='company_agent' AND status='active' AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>clock_timestamp()))")
        .bind(company_id).bind(token_id).bind(actor).fetch_one(&mut **tx).await
}

pub(crate) async fn active_human_owner_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<bool, sqlx::Error> {
    if let Some(human) = super::tool_call_approvals::active_human_decider_authority_tx(
        tx, company_id, actor, governance,
    )
    .await?
    {
        return Ok(is_owner(&human.role));
    }
    if !legacy_agent_authority_token_tx(tx, company_id, actor, governance).await? {
        return Ok(false);
    }
    is_active_human_owner_tx(tx, company_id, actor).await
}

/// 403 for a member-reserved action taken without owner authority.
/// Refusal for an owner/admin-reserved decision taken by another role.
pub(crate) fn owner_or_admin_required(action: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": format!("an owner or admin must take this action: {action}"),
            "code": "approval_owner_or_admin_required",
            "reason_code": "approval_owner_or_admin_required",
        })),
    )
}

/// Apply [`required_authority_for_effect_class`] to a human decider's role.
pub(crate) fn effect_authority_refusal(
    effect_class: &str,
    role: &str,
    action: &str,
) -> Option<(StatusCode, Json<Value>)> {
    match required_authority_for_effect_class(effect_class) {
        None => None,
        Some(OWNER_OR_ADMIN_AUTHORITY) => {
            (!role_is_owner_or_admin(role)).then(|| owner_or_admin_required(action))
        }
        Some(_) => (!is_owner(role)).then(|| owner_required(action)),
    }
}

pub(crate) fn owner_required(reserved_action: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": format!("{reserved_action} is member-reserved; an active human owner is required"),
            "code": REASON_OWNER_REQUIRED,
            "reason_code": REASON_OWNER_REQUIRED,
            "reserved_action": reserved_action,
        })),
    )
}

/// True for a reserved-authority refusal that decision handlers should receipt
/// after rolling back the attempted mutation.
pub(crate) fn is_reserved_authority_refusal(refusal: &(StatusCode, Json<Value>)) -> bool {
    // Decision handlers build refusals two ways: `{"code": ..}` and
    // `{"error": <code>, "message": ..}`.
    let body = &refusal.1 .0;
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| body.get("error").and_then(Value::as_str));
    matches!(
        code,
        Some(
            REASON_OWNER_REQUIRED
                | REASON_DECIDER_NOT_HUMAN
                | "approval_human_membership_required"
                | "approval_authority_unknown"
                | "approval_owner_or_admin_required"
                | "approval_effect_authority_mismatch"
        )
    )
}

/// A member-reserved change to an agent row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReservedAgentAction {
    /// The role becomes owner or admin.
    PrivilegedRoleGrant,
    /// An owner's role or status changes, or an owner row is deleted.
    OwnerStandingChange,
    /// A model-backed agent's adapter or model configuration changes.
    ModelBindingChange,
}

impl ReservedAgentAction {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::PrivilegedRoleGrant => "granting owner or admin",
            Self::OwnerStandingChange => "changing an owner's standing",
            Self::ModelBindingChange => "changing an agent's model binding",
        }
    }
}

/// The standing fields of an agent row that member-reserved rules read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AgentStanding<'a> {
    pub role: &'a str,
    pub status: &'a str,
    pub adapter_type: Option<&'a str>,
    pub adapter_config: &'a Value,
}

fn is_privileged(role: &str) -> bool {
    matches!(role.trim().to_ascii_lowercase().as_str(), "owner" | "admin")
}

/// Whether a human membership role carries owner/admin authority.
pub(crate) fn role_is_owner_or_admin(role: &str) -> bool {
    is_privileged(role)
}

fn is_owner(role: &str) -> bool {
    role.trim().eq_ignore_ascii_case("owner")
}

/// The model-selecting part of an adapter config: everything except the
/// skill assignment, which is capability curation rather than a binding.
fn model_binding_config(config: &Value) -> Value {
    let mut config = config.clone();
    if let Some(paperclip) = config.get_mut("paperclip").and_then(Value::as_object_mut) {
        paperclip.remove("skills");
        if paperclip.is_empty() {
            if let Some(root) = config.as_object_mut() {
                root.remove("paperclip");
            }
        }
    }
    config
}

/// Every member-reserved action in the edit `current` → `next`.
pub(crate) fn reserved_agent_changes(
    current: AgentStanding<'_>,
    next: AgentStanding<'_>,
) -> Vec<ReservedAgentAction> {
    let mut actions = Vec::new();
    if !next.role.eq_ignore_ascii_case(current.role) && is_privileged(next.role) {
        actions.push(ReservedAgentAction::PrivilegedRoleGrant);
    }
    if is_owner(current.role)
        && (!next.role.eq_ignore_ascii_case(current.role) || next.status != current.status)
    {
        actions.push(ReservedAgentAction::OwnerStandingChange);
    }
    let model_backed = current.adapter_type.is_some() || next.adapter_type.is_some();
    if model_backed
        && (current.adapter_type != next.adapter_type
            || model_binding_config(current.adapter_config)
                != model_binding_config(next.adapter_config))
    {
        actions.push(ReservedAgentAction::ModelBindingChange);
    }
    actions
}

/// Whether the owner requirement is waived by succession: the only reserved
/// action is installing a human (adapter-less) agent as owner, and the company
/// has no active human owner. The caller already holds owner/admin authority.
pub(crate) fn succession_applies(
    actions: &[ReservedAgentAction],
    next: AgentStanding<'_>,
    current_adapter_type: Option<&str>,
    company_has_owner: bool,
) -> bool {
    !company_has_owner
        && actions == [ReservedAgentAction::PrivilegedRoleGrant]
        && is_owner(next.role)
        && next.adapter_type.is_none()
        && current_adapter_type.is_none()
}

/// Enforce the member-reserved tier for an agent edit inside the lifecycle
/// transaction. `Ok(None)` admits; `Ok(Some(action))` is the refused action.
pub(crate) async fn reserved_agent_change_refusal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    current: AgentStanding<'_>,
    next: AgentStanding<'_>,
) -> Result<Option<ReservedAgentAction>, sqlx::Error> {
    let actions = reserved_agent_changes(current, next);
    let Some(first) = actions.first().copied() else {
        return Ok(None);
    };
    if active_human_owner_authority_tx(tx, company_id, actor, governance).await? {
        return Ok(None);
    }
    let company_has_owner = company_has_active_human_owner_tx(tx, company_id).await?;
    if succession_applies(&actions, next, current.adapter_type, company_has_owner) {
        return Ok(None);
    }
    Ok(Some(first))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SuspensionReasonBody {
    pub(crate) reason: String,
}

pub(crate) fn bounded_reason(reason: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let reason = reason.trim();
    if reason.is_empty()
        || reason.chars().count() > REASON_MAX_CHARS
        || reason.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("reason must be 1-{REASON_MAX_CHARS} printable characters"),
            })),
        ));
    }
    Ok(reason.to_string())
}

async fn agent_row_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
) -> Result<(String, bool), (StatusCode, Json<Value>)> {
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT name, principal_kind = 'model' FROM company_agents WHERE company_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("agent suspension", error))?;
    row.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "agent not found" })),
        )
    })
}

fn open_flag_projection(row: Option<(Uuid, String, String, String)>) -> Value {
    match row {
        Some((id, reason, flagged_by, flagged_at)) => json!({
            "id": id, "reason": reason, "flagged_by": flagged_by, "flagged_at": flagged_at,
        }),
        None => Value::Null,
    }
}

async fn open_flag_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
) -> Result<Option<(Uuid, String, String, String)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT id, reason, flagged_by, flagged_at::text
           FROM company_agent_malfunction_flags
           WHERE company_id=$1 AND agent_id=$2 AND lifted_at IS NULL"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_optional(&mut **tx)
    .await
}

/// `GET …/agents/:agent_id/suspension` — the derived suspension state.
pub(crate) async fn get_agent_suspension(
    State(st): State<ConsoleState>,
    Path((company_id, agent_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("agent suspension", error))?;
    let agent: Option<(String, bool)> = sqlx::query_as(
        "SELECT name, principal_kind = 'model' FROM company_agents WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("agent suspension", error))?;
    let Some((name, model_backed)) = agent else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "agent not found" })),
        ));
    };
    let suspension = if model_backed {
        suspension_tx(&mut tx, company_id, &[agent_id])
            .await
            .map_err(|error| db_err("agent suspension", error))?
    } else {
        None
    };
    let flag = open_flag_tx(&mut tx, company_id, agent_id)
        .await
        .map_err(|error| db_err("agent suspension", error))?;
    tx.rollback()
        .await
        .map_err(|error| db_err("agent suspension", error))?;
    Ok(Json(json!({
        "agent_id": agent_id,
        "agent_name": name,
        "model_backed": model_backed,
        "suspension": suspension
            .as_ref()
            .map(Suspension::projection)
            .unwrap_or_else(|| json!({ "suspended": false })),
        "open_malfunction_flag": open_flag_projection(flag),
    })))
}

/// Flag a model-backed agent as malfunctioning, inside the caller's
/// authorized agent-lifecycle transaction (`POST …/agents/:agent_id/suspension`
/// in `agents.rs`). Any active human owner/admin may restrict authority;
/// repeating the flag while one is open is idempotent.
pub(crate) async fn flag_malfunction_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
    actor: &str,
    governance: &Value,
    reason: &str,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let (agent_name, model_backed) = agent_row_tx(tx, company_id, agent_id).await?;
    if !model_backed {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "only a model-backed agent can be flagged as malfunctioning",
                "code": "malfunction_flag_requires_model_backed_agent",
            })),
        ));
    }
    let inserted: Option<(Uuid, String)> = sqlx::query_as(
        r#"INSERT INTO company_agent_malfunction_flags (company_id, agent_id, reason, flagged_by)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (company_id, agent_id) WHERE lifted_at IS NULL DO NOTHING
           RETURNING id, flagged_at::text"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(reason)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("flag agent malfunction", error))?;
    let already_flagged = inserted.is_none();
    if let Some((flag_id, _)) = inserted.as_ref() {
        super::tool_catalog::record_governed_receipt_tx(
            tx,
            company_id,
            actor,
            "company_agent_malfunction_flagged",
            "company_agent",
            &agent_id.to_string(),
            json!({
                "agent_name": &agent_name,
                "malfunction_flag_id": flag_id,
                "reason": reason,
            }),
            governance,
        )
        .await?;
    }
    let flag = open_flag_tx(tx, company_id, agent_id)
        .await
        .map_err(|error| db_err("flag agent malfunction", error))?;
    Ok(json!({
        "agent_id": agent_id,
        "already_flagged": already_flagged,
        "open_malfunction_flag": open_flag_projection(flag),
    }))
}

/// Lift the open malfunction flag inside the caller's authorized
/// agent-lifecycle transaction (`POST …/agents/:agent_id/suspension/lift` in
/// `agents.rs`). The caller has already required an active human owner:
/// restoring an agent's authority is member-reserved.
pub(crate) async fn lift_malfunction_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
    actor: &str,
    governance: &Value,
    reason: &str,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let (agent_name, _) = agent_row_tx(tx, company_id, agent_id).await?;
    let lifted: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE company_agent_malfunction_flags
           SET lifted_by=$3, lift_reason=$4, lifted_at=clock_timestamp()
           WHERE company_id=$1 AND agent_id=$2 AND lifted_at IS NULL
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(actor)
    .bind(reason)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("lift agent malfunction", error))?;
    let Some(flag_id) = lifted else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "agent has no open malfunction flag",
                "code": "no_open_malfunction_flag",
            })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        "company_agent_malfunction_lifted",
        "company_agent",
        &agent_id.to_string(),
        json!({
            "agent_name": &agent_name,
            "malfunction_flag_id": flag_id,
            "reason": reason,
        }),
        governance,
    )
    .await?;
    Ok(json!({
        "agent_id": agent_id,
        "lifted_malfunction_flag_id": flag_id,
    }))
}

#[cfg(test)]
mod tests;
