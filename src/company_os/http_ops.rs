use super::http_worker::{
    build_worker_context_prefix, company_worker_exec_identity_markdown, truncate_worker_log,
};
use super::*;
use axum::{extract::Extension, http::Method};
use sqlx::{Postgres, Row, Transaction};

#[path = "http_api/auto_dispatch.rs"]
mod auto_dispatch;
use auto_dispatch::claim_auto_dispatch;

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/runtime/activity", get(get_runtime_activity))
        .route(
            "/api/company/companies/:company_id/runtime/events/stream",
            get(stream_company_runtime_events),
        )
        .route(
            "/api/company/runtime/portability-matrix",
            get(runtime_portability_matrix),
        )
        .route(
            "/api/company/companies/:company_id/improvement-runs",
            get(list_improvement_runs).post(create_improvement_run),
        )
        .route(
            "/api/company/companies/:company_id/agents/:agent_id/computer-leases",
            get(list_agent_computer_leases),
        )
        .route(
            "/api/company/improvement-runs/:run_id/decision",
            post(decide_improvement_run),
        )
        .route(
            "/api/company/contracts/versions",
            get(list_contract_versions).post(create_contract_version),
        )
        .route(
            "/api/company/contracts/versions/:version_id/status",
            patch(patch_contract_version_status),
        )
        .route(
            "/api/company/connectors/presets",
            get(list_connector_presets).post(upsert_connector_preset),
        )
        .route(
            "/api/company/companies/:company_id/go-live-checklist",
            get(list_go_live_checklist).post(post_go_live_checklist_item),
        )
        .route(
            "/api/company/companies/:company_id/go-live-checklist/seed",
            post(seed_go_live_checklist),
        )
        .route(
            "/api/company/go-live-checklist/:item_id/complete",
            post(complete_go_live_checklist_item),
        )
}

/// Secret-free lease projection for the owning bot. Provider handles and
/// encrypted envelopes are deliberately excluded; cleanup failures remain
/// visible as their durable state and terminal reason.
async fn list_agent_computer_leases(
    State(state): State<ConsoleState>,
    Path((company_id, agent_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "company database is unavailable" })),
        )
    })?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("agent computer lease status transaction", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let leases = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT COALESCE(jsonb_agg(jsonb_build_object(
                   'lease_id', lease.lease_id,
                   'task_id', lease.task_id,
                   'run_id', lease.run_id,
                   'dispatch_generation', lease.dispatch_generation,
                   'state', lease.state,
                   'workspace_provider', lease.workspace_provider,
                   'workspace_attached', lease.workspace_ref_digest IS NOT NULL,
                   'terminal_provider', lease.terminal_provider,
                   'terminal_attached', lease.terminal_ref_digest IS NOT NULL,
                   'browser_provider', lease.browser_provider,
                   'browser_attached', lease.browser_ref_digest IS NOT NULL,
                   'browser_capability_profile', lease.browser_capability_profile,
                   'tool_allowlist_digest', lease.tool_allowlist_digest,
                   'granted_tools', COALESCE((
                       SELECT jsonb_agg(grant_row.tool_key ORDER BY grant_row.tool_key)
                         FROM public.company_worker_environment_lease_tool_grants grant_row
                        WHERE grant_row.company_id=lease.company_id
                          AND grant_row.lease_id=lease.lease_id
                   ), '[]'::jsonb),
                   'created_at', lease.created_at,
                   'updated_at', lease.updated_at,
                   'heartbeat_at', lease.heartbeat_at,
                   'terminal_reason', lease.terminal_reason
               ) ORDER BY lease.updated_at DESC), '[]'::jsonb)
           FROM (
               SELECT * FROM public.company_worker_environment_leases
                WHERE company_id=$1 AND company_agent_id=$2
                ORDER BY updated_at DESC
                LIMIT 25
           ) lease"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("agent computer lease status query", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("agent computer lease status commit", error))?;
    Ok(Json(json!({ "leases": leases.0 })))
}

/// Length-checked constant-time byte comparison for shared secrets.
///
/// `pub(crate)` because secret comparison must not be re-derived per call site.
/// The codebase currently carries four other private copies of this function
/// (`investor_demo`, `http_tasks`, `api::mod`, `api::openai_v1`); this is the
/// one new callers should reach for, and those should converge on it. The
/// length check leaks length, which is the standard trade for a fixed-time
/// body and is acceptable for the fixed-length secrets compared here.
pub(crate) fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut v = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        v |= x ^ y;
    }
    v == 0
}

pub(super) fn hash_bearer_for_audit(headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    Some(format!("{:x}", hasher.finalize()))
}

fn configured_company_api_transport_token() -> Option<String> {
    std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("HSM_COMPANY_API_TOKEN")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

pub(super) fn require_company_api_transport(
    headers: &HeaderMap,
    path: &str,
) -> Result<(), StatusCode> {
    let explicit_test_no_auth = [
        "HSM_COMPANY_API_ALLOW_NO_AUTH",
        "HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH",
    ]
    .into_iter()
    .all(|name| {
        std::env::var(name)
            .ok()
            .map(|value| {
                let normalized = value.trim().to_ascii_lowercase();
                normalized == "1"
                    || normalized == "true"
                    || normalized == "yes"
                    || normalized == "on"
            })
            .unwrap_or(false)
    });
    let Some(expected) = configured_company_api_transport_token() else {
        if explicit_test_no_auth && !super::runtime_policy::is_production_app_env() {
            return Ok(());
        }
        return Err(StatusCode::UNAUTHORIZED);
    };
    // Fleet telemetry envelopes come from installs that hold no principal;
    // the collector route enforces its own flag, key, size and rate caps.
    if path == "/api/company/health"
        || path == "/api/company/host-proof"
        || path.starts_with("/api/company/webhooks/triggers/")
        || path == super::fleet_telemetry::INGEST_PATH
    {
        return Ok(());
    }
    if super::run_capability_actions::run_capability_transport_authorized(headers, path) {
        return Ok(());
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !constant_time_eq_bytes(token.as_bytes(), expected.as_bytes()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

/// Transport-bearer gate.
///
/// `pub(crate)` because it is layered in two places, and the second one is not
/// optional: this middleware is the LAST line of [`router`], so it covers only
/// routes registered on that sub-router. Routes registered directly on
/// `console_router` before it merges this one — `/api/console/*` — are NOT
/// reached by it, and the mutation-admission layer above skips them too because
/// [`is_company_mutation`] requires an `/api/company/` prefix. That combination
/// left three console POST routes completely unauthenticated (hsm-cjq0), so the
/// console mounts this explicitly over its own mutations.
pub(crate) async fn require_company_api_auth(
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    // Browser provider callbacks carry only a single-use state-bound result.
    // Token exchange and account writes remain on principal-authenticated POSTs.
    if request.method() == axum::http::Method::GET
        && super::connector_oauth::public_callback_path(request.uri().path())
    {
        return Ok(next.run(request).await);
    }
    require_company_api_transport(request.headers(), request.uri().path())?;
    Ok(next.run(request).await)
}

/// Authenticate a principal for sensitive company-scoped read projections.
///
/// Transport bearer auth alone proves that the caller reached Company OS but
/// does not bind the read to a company principal. Operator/session/MCP
/// projections therefore use this read-only transaction helper. It never
/// stamps `last_used_at` or performs handler-owned mutation, and it rejects
/// the legacy no-token fallback even when a company's mutation policy has not
/// enabled mandatory principal tokens yet.
pub(crate) async fn require_company_read_principal(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("company read admission", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("company read tenant context", error))?;
    let actor = require_company_read_principal_tx(&mut tx, company_id, headers).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("company read admission commit", error))?;
    Ok(actor)
}

/// Authenticate a reader of a company's own record.
///
/// The transport bearer alone never binds a read to a company. Accepted
/// callers are the configured platform principal and an active principal
/// token issued for exactly this company, including a device-authorized
/// human membership. Sensitive projections continue to use the narrower
/// agent-only read boundary above.
pub(crate) async fn require_company_member_read_principal(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    if let Some(platform) = verified_platform_principal(headers) {
        return Ok(platform);
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("company member read admission", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("company member read tenant context", error))?;
    let actor = require_company_read_principal_kind_tx(
        &mut tx,
        company_id,
        headers,
        HumanRead::AnyDeviceAuthorized,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("company member read admission commit", error))?;
    Ok(actor)
}

/// Authenticate a reader of company working context that is shared with the
/// company's agents and its device-authorized human owners and admins, but
/// not with plain members or viewers (for example a task's assembled LLM
/// context). The configured platform principal is also accepted.
pub(crate) async fn require_company_owner_admin_read_principal(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    if let Some(platform) = verified_platform_principal(headers) {
        return Ok(platform);
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("company owner read admission", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("company owner read tenant context", error))?;
    let actor = require_company_read_principal_kind_tx(
        &mut tx,
        company_id,
        headers,
        HumanRead::OwnerOrAdmin,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("company owner read admission commit", error))?;
    Ok(actor)
}

/// The configured host platform principal, when the request presents it.
/// Listing every company is the only cross-company read this unlocks.
pub(crate) fn platform_read_principal(headers: &HeaderMap) -> Option<String> {
    verified_platform_principal(headers)
}

/// Verify the company-bound read principal inside an already established
/// tenant transaction. Sensitive multi-query projections use this variant so
/// authentication and evidence share one database snapshot.
pub(crate) async fn require_company_read_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::Refused).await
}

/// Verify a company member in the same tenant snapshot as a read projection.
pub(crate) async fn require_company_member_read_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    if let Some(platform) = verified_platform_principal(headers) {
        return Ok(platform);
    }
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::AnyDeviceAuthorized)
        .await
}

/// Authenticate the narrow first-run Desktop projection.
///
/// A device-bound human membership is the product identity for a person using
/// the native Company OS Desktop.  It has already been checked by
/// `company_authenticate_principal_token` against the active membership,
/// device authorization, and authorization version.  This helper admits that
/// identity only for the Desktop readiness projection; it must not be used to
/// broaden the generic sensitive-read boundary above.
pub(crate) async fn require_company_desktop_read_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::AnyDeviceAuthorized)
        .await
}

/// Surface documents are explicitly shared with device-authorized humans.
/// The generic sensitive-read boundary remains agent-only.
pub(crate) async fn require_company_surface_read_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::AnyDeviceAuthorized)
        .await
}

/// Decision review is available to company agents and device-authorized owners and admins.
pub(crate) async fn require_company_decision_read_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::OwnerOrAdmin).await
}

/// Read the sanitized approval list on the same tenant snapshot as the
/// role check. Individual decisions still need their own authority and envelope.
pub(crate) async fn require_workflow_inbox_reader_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::OwnerOrAdmin).await
}

/// The Console CRM is shared with the company's owners and admins signed in on
/// an authorized device: deal records and the order, invoice and ticket
/// activity lists. Members and viewers are refused, and only those reads use
/// this helper; the generic sensitive-read boundary remains agent-only.
pub(crate) async fn require_company_crm_read_principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    require_company_read_principal_kind_tx(tx, company_id, headers, HumanRead::OwnerOrAdmin).await
}

/// Authenticate a read reserved to the company's human owners/admins or the
/// host platform operator: host inventories and other projections that expose
/// more than the company's own records.
///
/// Unlike [`HumanRead::OwnerOrAdmin`], company agents are refused: only an
/// active, device-authorized human membership whose active role is owner or
/// admin is admitted. A missing or invalid token is 401; any other
/// authenticated principal is 403 `human_owner_or_admin_required`.
pub(crate) async fn require_company_human_owner_admin_read(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    action: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    if let Some(platform) = verified_platform_principal(headers) {
        return Ok(platform);
    }
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("owner read admission", error))?;
    let result =
        require_company_human_owner_admin_read_tx(&mut tx, company_id, headers, action).await;
    tx.rollback()
        .await
        .map_err(|error| db_err("owner read admission close", error))?;
    result
}

/// Authenticate a tenant owner/admin in the caller's read snapshot.
pub(super) async fn require_company_human_owner_admin_read_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    action: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    let (actor, role) = company_human_read_role_tx(tx, company_id, headers, action).await?;
    if matches!(role.as_deref(), Some("owner" | "admin")) {
        Ok(actor)
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!("{action} is reserved to the company's human owners and admins and the host operator"),
                "code": "human_owner_or_admin_required",
            })),
        ))
    }
}

/// Read the membership role from the same tenant snapshot as the requested data.
/// An authenticated company agent has no human role.
pub(super) async fn company_human_read_role_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    action: &str,
) -> Result<(String, Option<String>), (StatusCode, Json<Value>)> {
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(
                    json!({"error": format!("{action} requires an authenticated principal token")}),
                ),
            )
        })?;
    let Some((token_id, actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(tx, company_id, token)
            .await
            .map_err(|error| db_err("human read principal verification", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid, expired, revoked, or inactive principal token"})),
        ));
    };
    let role: Option<String> = sqlx::query_scalar(
        r#"SELECT membership.role
                 FROM company_principal_tokens candidate
                 JOIN company_human_memberships membership
                   ON membership.company_id=candidate.company_id
                  AND membership.id=candidate.principal_id
                WHERE candidate.company_id=$1
                  AND candidate.id=$2
                  AND candidate.status='active'
                  AND candidate.principal_kind='human_membership'
                  AND membership.status='active'"#,
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("human read authority", error))?;
    Ok((actor, role))
}

/// Which device-authorized human memberships a read admits besides company agents.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HumanRead {
    Refused,
    AnyDeviceAuthorized,
    OwnerOrAdmin,
}

impl HumanRead {
    fn as_sql(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::AnyDeviceAuthorized => "any",
            Self::OwnerOrAdmin => "owner_or_admin",
        }
    }
}

async fn require_company_read_principal_kind_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    human_read: HumanRead,
) -> Result<String, (StatusCode, Json<Value>)> {
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"an authenticated principal token is required for this company read"})),
            )
        })?;
    let Some((token_id, actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(tx, company_id, token)
            .await
            .map_err(|error| db_err("company read principal verification", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid, expired, revoked, or inactive principal token"})),
        ));
    };
    // Authentication above already checked the bearer hash, active authority,
    // device authorization, and company scope. Read only the authenticated
    // token's kind here: the older discovery function omits human memberships.
    let principal_allowed: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
                 FROM company_principal_tokens candidate
                WHERE candidate.company_id=$1
                  AND candidate.id=$2
                  AND candidate.status='active'
                  AND (
                      candidate.principal_kind='company_agent'
                      OR ($3='any' AND candidate.principal_kind='human_membership')
                      OR ($3='owner_or_admin' AND candidate.principal_kind='human_membership'
                          AND EXISTS(
                              SELECT 1 FROM company_human_memberships membership
                               WHERE membership.company_id=candidate.company_id
                                 AND membership.id=candidate.principal_id
                                 AND membership.status='active'
                                 AND membership.role IN ('owner','admin')))
                  )
           )"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(human_read.as_sql())
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("company read principal kind", error))?;
    if !principal_allowed {
        let error = match human_read {
            HumanRead::Refused => "an active company-agent principal is required for this read",
            HumanRead::AnyDeviceAuthorized => {
                "an active company-agent or device-authorized human principal is required for this desktop read"
            }
            HumanRead::OwnerOrAdmin => {
                "an active company-agent principal or a device-authorized owner or admin is required for this read"
            }
        };
        return Err((StatusCode::FORBIDDEN, Json(json!({"error":error}))));
    }
    Ok(actor)
}

pub(crate) const PRINCIPAL_COMPANY_HEADER: &str = "x-hsm-principal-company-id";
const PLATFORM_PRINCIPAL_TOKEN_ENV: &str = "HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN";
const PLATFORM_PRINCIPAL_ENV: &str = "HSM_COMPANY_OS_PLATFORM_PRINCIPAL";

fn verified_platform_principal(headers: &HeaderMap) -> Option<String> {
    let expected = std::env::var(PLATFORM_PRINCIPAL_TOKEN_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    if expected.len() < 32 {
        return None;
    }
    if configured_company_api_transport_token()
        .is_some_and(|transport| constant_time_eq_bytes(expected.as_bytes(), transport.as_bytes()))
    {
        return None;
    }
    let principal = std::env::var(PLATFORM_PRINCIPAL_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    let presented = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    constant_time_eq_bytes(presented.as_bytes(), expected.as_bytes()).then_some(principal)
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedMutationAdmission {
    pub company_id: Uuid,
    pub actor: String,
    pub platform_authority: bool,
}

/// Non-secret authority snapshot carried from an authenticated HTTP boundary
/// into one worker/agent turn. The scope flag is a policy snapshot; the
/// principal's identity and delegated scopes remain database-derived. The
/// bounded governance object is retained only for server-owned evidence
/// receipts (for example an oversized tool-result spill); it is never sent to
/// the model or accepted from tool parameters.
#[derive(Clone, Debug)]
pub(crate) struct VerifiedTurnContext {
    pub principal: crate::harness::PrincipalRef,
    pub enforce_scopes: bool,
    pub governance: Value,
}

/// Convert the immutable governance projection produced by admission into the
/// envelope reference used by tool dispatch. Active, human-backed owner/admin
/// principals and platform principals receive the known scope catalog;
/// delegated principals receive only the exact active action scope.
/// Unknown/blank scopes never expand authority.
pub(crate) fn verified_turn_context_from_governance(
    actor: &str,
    governance: &Value,
    platform_authority: bool,
    enforce_scopes: bool,
) -> VerifiedTurnContext {
    let identity_role = governance
        .pointer("/identity/role")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase);
    // Owner/admin standing needs an active registry row that is not model-backed:
    // model-backed agents are exactly the principals that dispatch tools, and
    // they hold no owner/admin authority whatever their role says (review
    // finding AG-3). A projection missing either field fails closed.
    let human_owner_admin = matches!(identity_role.as_deref(), Some("owner" | "admin"))
        && governance
            .pointer("/identity/status")
            .and_then(Value::as_str)
            == Some("active")
        && governance
            .pointer("/identity/model_backed")
            .and_then(Value::as_bool)
            == Some(false);
    let delegated = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("delegated");
    let mut scopes: Vec<String> = if platform_authority || human_owner_admin {
        super::work_package_governance::known_scopes()
            .into_iter()
            .filter(|scope| *scope != super::work_package_governance::SCOPE_ANY)
            .map(str::to_string)
            .collect()
    } else if delegated {
        governance
            .pointer("/delegation/action_scope")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|scope| {
                !scope.is_empty()
                    && *scope != super::work_package_governance::SCOPE_ANY
                    && super::work_package_governance::known_scopes().contains(scope)
            })
            .map(|scope| vec![scope.to_string()])
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    scopes.sort();
    scopes.dedup();

    let token_id = governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let on_behalf_of = governance
        .get("on_behalf_of")
        .and_then(Value::as_str)
        .or_else(|| {
            governance
                .pointer("/delegation/grantor")
                .and_then(Value::as_str)
        })
        .filter(|grantor| delegated && !grantor.trim().is_empty())
        .map(str::to_owned);

    VerifiedTurnContext {
        principal: crate::harness::PrincipalRef::verified(
            actor.to_string(),
            token_id,
            scopes,
            on_behalf_of,
        ),
        enforce_scopes,
        governance: governance.clone(),
    }
}

impl VerifiedMutationAdmission {
    pub(crate) fn require_company(
        &self,
        target_company_id: Uuid,
    ) -> Result<(), (StatusCode, Json<Value>)> {
        if self.company_id == target_company_id {
            Ok(())
        } else {
            Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "mutation target belongs to a different company" })),
            ))
        }
    }
}

/// The shared execution envelope minted by handler-owned admission.
///
/// Every entry point that revalidates a mutation gets the same five things:
/// tenant, authenticated actor, governance evidence, request identity
/// (causation/correlation, minted when the client sent none, plus the retry
/// key when it did), and the authority scope. Downstream code that needs a
/// canonical `NormalizedExecutionIntent` builds it from
/// [`Self::attested_entry`] and [`Self::correlation_hints`] instead of
/// re-deriving identity from headers, which would mint a second, different
/// identity for the same request.
#[derive(Clone, Debug)]
pub(crate) struct AdmittedMutationEnvelope {
    pub(crate) company_id: Uuid,
    pub(crate) actor: String,
    pub(crate) governance: Value,
    pub(crate) provenance: super::event_provenance::EventProvenance,
}

impl AdmittedMutationEnvelope {
    /// Server-attested entry for a non-HTTP-shaped origin (gateway,
    /// scheduler, native caller) acting under this envelope's actor.
    pub(crate) fn attested_entry(
        &self,
        origin: super::execution_intent::EntryOrigin,
    ) -> super::execution_intent::AttestedEntry {
        super::execution_intent::AttestedEntry::server(self.company_id, self.actor.clone(), origin)
    }

    /// Lineage hints that reuse the identity admission already installed.
    pub(crate) fn correlation_hints(&self) -> super::execution_intent::CorrelationHints {
        super::execution_intent::CorrelationHints {
            causation_id: Some(self.provenance.causation_id),
            correlation_id: Some(self.provenance.correlation_id),
        }
    }

    /// The pre-envelope shape most handlers still destructure.
    pub(crate) fn into_actor_and_governance(self) -> (String, Value) {
        (self.actor, self.governance)
    }
}

/// Handler-owned revalidation returning the shared envelope. The 200+
/// existing call sites of [`revalidate_mutation_admission_tx`] are served by
/// the tuple wrapper below; new entry points take the envelope.
pub(crate) async fn revalidate_mutation_admission_envelope_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<AdmittedMutationEnvelope, (StatusCode, Json<Value>)> {
    // Admission and the handler-owned mutation transaction may use different
    // pooled connections. Re-install the signed tenant binding before either
    // the platform-principal branch or governed-principal revalidation can
    // touch tenant-scoped event/replay state.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(admission.company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("mutation tenant context", error))?;
    // Request identity is installed after tenant binding and before either
    // principal revalidation branch can perform handler-owned DML. Identity is
    // minted server-side when the client sent none, so no admitted mutation
    // writes NULL causation/correlation. Event triggers copy these
    // transaction-local values into every immutable ledger touched by the
    // mutation.
    let provenance = super::event_provenance::install_from_headers_tx(tx, headers).await?;
    let (actor, governance) =
        revalidate_mutation_principal_tx(tx, headers, admission, scope).await?;
    Ok(AdmittedMutationEnvelope {
        company_id: admission.company_id,
        actor,
        governance,
        provenance,
    })
}

pub(crate) async fn revalidate_mutation_admission_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    revalidate_mutation_admission_envelope_tx(tx, headers, admission, scope)
        .await
        .map(AdmittedMutationEnvelope::into_actor_and_governance)
}

/// Principal revalidation after tenant binding and identity install.
async fn revalidate_mutation_principal_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    if admission.platform_authority {
        if scope != super::work_package_governance::SCOPE_ANY {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error":"platform authority is valid only for global scope"})),
            ));
        }
        let actor = verified_platform_principal(headers).ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"configured platform principal token required"})),
            )
        })?;
        if actor != admission.actor {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"platform principal identity changed after admission"})),
            ));
        }
        return Ok((
            actor.clone(),
            json!({
                "identity": {"kind":"platform_principal","actor":actor,"verified":true},
                "delegation": {"mode":"platform_authority"},
                "scope": scope,
                "auth_mode": "platform_principal_token",
                "authenticated_principal": actor,
            }),
        ));
    }
    if scope == HUMAN_APPROVAL_SCOPE {
        return require_human_approval_principal_tx(
            tx,
            admission.company_id,
            headers,
            &admission.actor,
        )
        .await;
    }
    // Revalidation, not first authentication: `admit_company_mutation_guard`
    // already authenticated this request and stamped the token's usage. Stamping
    // again appends a second principal-token authority event carrying the same
    // `Idempotency-Key`, which collides with the first on
    // `company_authority_events_idempotency_uq` and fails any keyed request on a
    // handler-owned-admission route. The delegation lock is still taken.
    let (actor, governance) = super::tool_catalog::require_governed_principal_revalidation_tx(
        tx,
        admission.company_id,
        headers,
        scope,
    )
    .await?;
    if actor != admission.actor {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"principal identity changed after admission"})),
        ));
    }
    // A person reaches this point only as an owner/admin: admission refuses
    // members and viewers, and the approval routes returned above. The
    // delegation gate re-checks that standing only while enforcement is on,
    // so re-check it here, in the writing transaction, on the presented token:
    // a membership demoted or suspended after admission must not carry the
    // old authority into the write.
    if actor.starts_with("human-membership:") {
        let token_id = governance
            .get("principal_token_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        let holds = match token_id {
            Some(token_id) => {
                principal_holds_owner_authority_tx(tx, admission.company_id, token_id, &actor)
                    .await
                    .map_err(|error| db_err("mutation revalidation", error))?
            }
            None => false,
        };
        if !holds {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "an owner or admin membership is required to change company state",
                    "code": "human_owner_or_admin_required",
                })),
            ));
        }
    }
    Ok((actor, governance))
}

fn human_approval_governance(token_id: Uuid, actor: &str) -> Value {
    json!({
        "auth_mode":"principal_token",
        "principal_token_id":token_id,
        "authenticated_principal":actor,
        "scope":HUMAN_APPROVAL_SCOPE,
        "delegation":{"mode":"human_approval"},
    })
}

/// Authenticate a human bearer for one of the exact pending-decision routes.
/// Ordinary scope delegation is intentionally skipped here; the active,
/// device-authorized membership check is the route's authority and must run in
/// the same transaction as its decision write.
pub(crate) async fn require_human_approval_principal_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    let (actor, auth) = super::work_package_governance::resolve_principal_read_only_tx(
        tx,
        company_id,
        headers,
        claimed_actor,
        "",
    )
    .await?;
    let token_id = auth
        .as_ref()
        .and_then(|governance| governance.get("principal_token_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"a human membership principal token is required"})),
            )
        })?;
    let governance = human_approval_governance(token_id, &actor);
    let Some(_) = super::tool_call_approvals::active_human_decider_authority_tx(
        tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| db_err("human approval identity", error))?
    else {
        return Err(super::tool_call_approvals::human_membership_required());
    };
    Ok((actor, governance))
}

fn mutation_path_is_membership_self_service(path: &str) -> bool {
    path.contains("/human-access/") || path.starts_with("/api/company/cli-auth/")
}

/// The membership role behind a `human_membership` token; `None` for an agent
/// or binding token.
async fn principal_token_human_role_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    principal_token_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT membership.role FROM company_principal_tokens token
             JOIN company_human_memberships membership
               ON membership.company_id=token.company_id AND membership.id=token.principal_id
            WHERE token.id=$1 AND token.principal_kind='human_membership'"#,
    )
    .bind(principal_token_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Root authority that needs no delegation: an active owner/admin agent with
/// no model adapter named `actor`, or the active owner/admin human membership
/// behind the authenticated token `principal_token_id`.
///
/// Authority principals are humans, never model-backed agents. A row wired to
/// a model adapter (`adapter_type IS NOT NULL`) carries no owner/admin
/// authority whatever its `role` says (review finding AG-3). A person signed
/// in on the Console holds a `human_membership` token whose actor is
/// `human-membership:<id>`; no agent row carries that name, so the membership
/// role is read through the token instead.
pub(crate) async fn principal_holds_owner_authority_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    principal_token_id: Uuid,
    actor: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
                  SELECT 1 FROM company_agents
                   WHERE company_id=$1 AND name=$2 AND status='active'
                     AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)
               OR EXISTS(
                  SELECT 1 FROM company_principal_tokens token
                    JOIN company_human_memberships membership
                      ON membership.company_id=token.company_id
                     AND membership.id=token.principal_id
                   WHERE token.company_id=$1 AND token.id=$3
                     AND token.principal_kind='human_membership' AND token.principal=$2
                     AND membership.status='active' AND membership.role IN ('owner','admin'))"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(principal_token_id)
    .fetch_one(&mut **tx)
    .await
}

fn is_company_mutation(method: &Method, path: &str) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) && (path.starts_with("/api/company/")
        || path == company_os_api::http::COMPANY_RUNTIME_CHAT_PATH)
}

/// `/api/company/companies/{id}` with no segment after the id: the company's
/// own root resource. Its authority is that company's owner/admin, not the
/// platform, because erasing one workspace is not a cross-tenant mutation of
/// anybody else's data.
fn company_root_resource_id(path: &str) -> Option<Uuid> {
    let suffix = path.strip_prefix("/api/company/companies/")?;
    if suffix.is_empty() || suffix.contains('/') {
        return None;
    }
    Uuid::parse_str(suffix).ok()
}

/// How the SCOPE_ANY guard treats a tenant principal on a global route.
#[derive(Debug, PartialEq, Eq)]
enum CompanyRootErasure {
    /// DELETE of the caller's own company by its owner or admin.
    Admitted,
    /// DELETE of the caller's own company by anyone else: refused with the
    /// same code the erasure handler uses.
    OwnerOrAdminRequired,
    /// Any other SCOPE_ANY mutation, including PATCH of the company root
    /// (which can repoint `hsmii_home`): platform authority only.
    OtherScopeAnyMutation,
}

/// Every SCOPE_ANY route mutates across tenants, so only the platform may
/// reach it. The one exception is erasing a company: the erasure plan takes
/// the global authority lock and then requires an owner or admin of that same
/// company, so the guard admits exactly that principal for DELETE and nothing
/// else on the company root.
fn company_root_erasure_admission(
    method: &Method,
    path: &str,
    company_id: Uuid,
    is_owner_or_admin: bool,
) -> CompanyRootErasure {
    if *method != Method::DELETE || company_root_resource_id(path) != Some(company_id) {
        return CompanyRootErasure::OtherScopeAnyMutation;
    }
    if is_owner_or_admin {
        CompanyRootErasure::Admitted
    } else {
        CompanyRootErasure::OwnerOrAdminRequired
    }
}

#[cfg(test)]
mod company_root_admission_tests;
#[cfg(test)]
mod governed_analytics_admission_tests;
mod world_repair_admission;
use world_repair_admission::world_repair_executor_route;

fn specialized_or_bootstrap_mutation(path: &str) -> bool {
    world_repair_executor_route(path) || path == "/api/company/companies"
        // A company with no usable owner/admin credential must be able to
        // self-issue its first owner token through the handler's explicit
        // root-transport recovery branch. Once a usable admin token exists,
        // the handler still requires an authenticated principal token.
        || path.ends_with("/work-packages/principal-tokens")
        || path == "/api/company/import"
        || path == "/api/company/onboarding/apply"
        // Pre-company Passport mutations cannot present tenant authority yet.
        // These exact routes remain behind the Company API transport bearer;
        // UUID/version fencing and the append-only receipt chain are enforced
        // by their handlers. Do not widen this to an arbitrary prefix.
        || path == "/api/company/onboarding/draft"
        || path == "/api/company/passports"
        || path
            .strip_prefix("/api/company/passports/")
            .is_some_and(|suffix| {
                let segments = suffix.split('/').count();
                segments == 1 || (segments == 2 && suffix.ends_with("/evidence")) || segments == 3
            })
        || path == "/api/company/task-handoffs/actions/verify"
        // Fleet reporters have no Company OS principal. The collector handler owns its explicit
        // opt-in, optional shared key, envelope bounds, rate cap, and database transaction.
        || path == "/api/company/telemetry/v1/ingest"
        // CLI refresh/status/logout authenticate an isolated `companyos-cli-*`
        // principal inside their handler from a keychain-held rotating token.
        // They remain behind the transport bearer and cannot accept browser
        // cookies, root authority, or an arbitrary company principal.
        || path.starts_with("/api/company/cli-auth/")
        // Outside-agent OAuth (`agent_app_auth`): the token endpoint is
        // authenticated by PKCE-bound single-use codes and rotating refresh
        // tokens of an isolated `agent-app-*` principal, introspection and
        // client-metadata are read-only, and revoke ends only the presented
        // session. Same lane and transport-bearer boundary as `/cli-auth/`.
        || path.starts_with("/api/company/agent-app-auth/")
        // Human-access routes authenticate a server-held device key inside the
        // handler; owner-only invitation/decision routes additionally verify a
        // live company principal there. Principal exchange cannot present the
        // credential it is asking Rust to mint, so the generic pre-handler
        // principal gate would make the secure flow unreachable.
        || path.starts_with("/api/company/human-access/")
        || path.contains("/human-access/")
        // Customer personal-agent routes own their authentication: `/admin/*`
        // verifies a live owner/admin principal in the handler, and `/oauth/*`
        // is the OAuth flow itself, authenticated by single-use invite codes,
        // PKCE-bound authorization codes, and rotating refresh tokens. None of
        // them accepts or mints a company principal.
        || (path.starts_with("/api/company/companies/") && path.contains("/customer-agent/"))
        || path.starts_with("/api/company/webhooks/triggers/")
        || (path.contains("/runtime/daemons/")
            && (path.ends_with("/heartbeat") || path.ends_with("/deregister")))
        || path.ends_with("/runtime/daemons/register")
        // The Beads executor lane authenticates the host executor credential in
        // each handler. The enrolled outbox worker holds no delegations
        // (hsm-r1bi), so its liveness ping and its own enrollment and refresh
        // calls cannot pass the delegation-scoped guard and must not need to.
        || (path.contains("/beads/outbox/")
            && (path.ends_with("/begin")
                || path.ends_with("/observe")
                || path.ends_with("/reconcile")
                || path.ends_with("/beads/outbox/heartbeat")
                || path.ends_with("/beads/outbox/enrollment/request")
                || path.ends_with("/beads/outbox/enrollment/redeem")
                || path.ends_with("/beads/outbox/enrollment/refresh")))
}

#[derive(Clone, Copy)]
enum MutationRouteMatch {
    Template,
    Exact,
    Prefix,
    Contains,
    CompanyRoot,
}

#[derive(Clone, Copy)]
struct MutationScopeRule {
    route_match: MutationRouteMatch,
    pattern: &'static str,
    scope: &'static str,
}

impl MutationScopeRule {
    const fn template(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Template,
            pattern,
            scope,
        }
    }

    const fn exact(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Exact,
            pattern,
            scope,
        }
    }

    const fn prefix(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Prefix,
            pattern,
            scope,
        }
    }

    const fn contains(pattern: &'static str, scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::Contains,
            pattern,
            scope,
        }
    }

    const fn company_root(scope: &'static str) -> Self {
        Self {
            route_match: MutationRouteMatch::CompanyRoot,
            pattern: "/api/company/companies/",
            scope,
        }
    }

    fn matches(self, path: &str) -> bool {
        match self.route_match {
            MutationRouteMatch::Template => route_template_matches(self.pattern, path),
            MutationRouteMatch::Exact => path == self.pattern,
            MutationRouteMatch::Prefix => path.starts_with(self.pattern),
            MutationRouteMatch::Contains => path.contains(self.pattern),
            MutationRouteMatch::CompanyRoot => path
                .strip_prefix(self.pattern)
                .is_some_and(|company_id| !company_id.is_empty() && !company_id.contains('/')),
        }
    }
}

use super::work_package_governance::{
    SCOPE_ANY, SCOPE_CONNECTORS, SCOPE_CONTEXT, SCOPE_CUSTOMERS, SCOPE_DAEMON, SCOPE_HALO,
    SCOPE_MEMORY, SCOPE_POLICY, SCOPE_SCENARIO, SCOPE_SELF_IMPROVEMENT, SCOPE_SIGNING_KEYS,
    SCOPE_TASKS, SCOPE_TOOLS, SCOPE_TRACE_PROMOTION, SCOPE_VALIDATION, SCOPE_WORKFLOW,
    SCOPE_WORKSPACE_FILES,
};

/// Internal admission scope for the exact human-decision routes listed in
/// [`human_approval_mutation_path`]. It is deliberately absent from
/// `known_scopes`: tenants cannot mint a general delegation for this lane.
pub(crate) const HUMAN_APPROVAL_SCOPE: &str = "company_os:human_approval";

/// The exact pending-decision routes. Human memberships may reach only these
/// route shapes without a per-domain delegation; each handler must revalidate
/// the same device-authorized human in its write transaction before applying
/// the decision. `*` is exactly one non-empty path segment, so a caller-chosen
/// identifier can never steer another route into this lane.
const HUMAN_APPROVAL_ROUTES: &[&str] = &[
    "api/company/companies/*/decision-curations/*/review",
    "api/company/companies/*/decision-curations/*/promote",
    "api/company/companies/*/model-training/datasets/*/review",
    "api/company/companies/*/model-training/releases/*/activate",
    "api/company/companies/*/model-training/releases/*/rollback",
    "api/company/companies/*/governed-analytics/queries/*/versions/*/review",
    "api/company/companies/*/governed-analytics/certifications",
    "api/company/companies/*/governed-analytics/certifications/*/deprecate",
    "api/company/companies/*/tool-call-approvals/decision",
    "api/company/companies/*/native-action-approvals/*/decision",
    "api/company/companies/*/approval-requests/*/decision",
    "api/company/companies/*/workflow-approvals/*/decision",
    "api/company/companies/*/navigator/actions/*/approve",
    "api/company/companies/*/intelligence/outcome-radar/*/decision",
    "api/company/tasks/*/decision",
    "api/company/companies/*/hitl/preferences/*/learned-flip/decision",
    "api/company/email/operator-queue/*/decision",
    "api/company/companies/*/dsh-adaptations/*/promote",
    "api/company/companies/*/trace-skill-promotions/*/verify",
    "api/company/companies/*/trace-skill-promotions/*/review",
    "api/company/companies/*/trace-skill-promotions/*/activate",
    "api/company/companies/*/trace-skill-promotions/*/monitor",
    "api/company/companies/*/trace-skill-promotions/*/rollback",
    "api/company/companies/*/runtime-policy/deltas/*/review",
    "api/company/companies/*/runtime-policy/deltas/*/verify",
    "api/company/companies/*/runtime-policy/deltas/*/activate",
    "api/company/companies/*/runtime-policy/versions/*/rollback",
    "api/company/companies/*/context-map-proposals/*/verify",
    "api/company/companies/*/extensions/effects/approval/finish",
    // Answering a pending executor elicitation resumes an agent run on a
    // person's behalf; an agent or CLI session holding tasks scope must not.
    "api/company/companies/*/agent-runs/*/interactions/*/respond",
    // Living world: accepting a definition, moving a head back, retiring one.
    "api/company/companies/*/world/definitions/*/decision",
    "api/company/companies/*/world/heads/*/rollback",
    "api/company/companies/*/world/heads/*/retire",
    "api/company/companies/*/world/grants",
    "api/company/companies/*/world/grants/*/revoke",
    "api/company/companies/*/world/calls/*/undo",
    "api/company/companies/*/world/repair-enrollment",
    "api/company/companies/*/world/repairs/*/triage",
    "api/company/companies/*/world/repairs/*/retry",
    "api/company/companies/*/world/repairs/intake/*/triage",
];

/// Decisions an active `member` may take. Tool and native-action approvals
/// still apply the effect-class authority (owner/admin for consequential
/// classes) in their handlers; a learned HITL flip is decided by the human
/// who owns that preference. Every other human-approval route requires an
/// owner or admin.
const MEMBER_DECIDABLE_ROUTES: &[&str] = &[
    "api/company/companies/*/tool-call-approvals/decision",
    "api/company/companies/*/native-action-approvals/*/decision",
    "api/company/companies/*/hitl/preferences/*/learned-flip/decision",
];

fn route_template_matches(template: &str, path: &str) -> bool {
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    let mut segments = path.split('/');
    for expected in template.split('/') {
        match segments.next() {
            Some(segment) if expected == "*" && !segment.is_empty() => {}
            Some(segment) if segment == expected => {}
            _ => return false,
        }
    }
    segments.next().is_none()
}

fn human_approval_mutation_path(path: &str) -> bool {
    HUMAN_APPROVAL_ROUTES
        .iter()
        .any(|template| route_template_matches(template, path))
}

fn member_may_decide(path: &str) -> bool {
    MEMBER_DECIDABLE_ROUTES
        .iter()
        .any(|template| route_template_matches(template, path))
}

const MUTATION_SCOPE_RULES: &[MutationScopeRule] = &[
    // First: an external_ref is caller-chosen text and must never select
    // another route family's scope (e.g. a ref containing "tool-call-approvals").
    MutationScopeRule::contains("/external-records/", SCOPE_TASKS),
    // Living-world definition names are caller-chosen path text (`/world/heads/<name>/…`),
    // so the world family claims its scope before any name-like rule below can match.
    MutationScopeRule::contains("/world/", SCOPE_TOOLS),
    // Agent instances: sends and alarms are coordination; the approved-email
    // outbox is drained by a connector worker. `/instance/workspace/` falls to
    // the `/workspace/` rule below.
    MutationScopeRule::contains("/instance/outbox/", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/instance/send", SCOPE_TASKS),
    MutationScopeRule::contains("/instance/alarm", SCOPE_TASKS),
    MutationScopeRule::contains("/process-definitions", SCOPE_TASKS),
    MutationScopeRule::contains("/process-instances", SCOPE_TASKS),
    MutationScopeRule::exact("/api/company/telemetry/v1/ingest", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/connectors/presets", SCOPE_ANY),
    MutationScopeRule::prefix("/api/company/contracts/versions", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/self-improvement/weekly-nudge", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/companies", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/import", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/onboarding/apply", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/onboarding/contracts/validate", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/onboarding/draft", SCOPE_ANY),
    MutationScopeRule::exact("/api/company/passports", SCOPE_ANY),
    MutationScopeRule::prefix("/api/company/passports/", SCOPE_ANY),
    MutationScopeRule::prefix("/api/company/webhooks/triggers/", SCOPE_CONNECTORS),
    // The router constant contains Axum's `:company_id` template, while
    // admission receives the concrete UUID path. Match the stable route
    // suffix so tenant runtime chat cannot fall through to global authority.
    MutationScopeRule::contains("/runtime/v1/chat/completions", SCOPE_TOOLS),
    MutationScopeRule::contains("/desktop-control/", SCOPE_TASKS),
    MutationScopeRule::contains("/customers", SCOPE_CUSTOMERS),
    MutationScopeRule::contains("/customer-requests", SCOPE_CUSTOMERS),
    MutationScopeRule::contains("/memory", SCOPE_MEMORY),
    MutationScopeRule::contains("/human-preferences", SCOPE_MEMORY),
    MutationScopeRule::contains("/connectors", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/email", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/external-adapter", SCOPE_CONNECTORS),
    MutationScopeRule::contains("paperclip", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/connector-", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/credentials", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/trigger-subscriptions", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/setup-readiness", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/agent-chat", SCOPE_TOOLS),
    // Matches the scope post_companion_history locks and revalidates; without
    // it central admission preflights this company route as SCOPE_ANY.
    MutationScopeRule::contains("/companion-history", SCOPE_TOOLS),
    MutationScopeRule::contains("/agent-hooks", SCOPE_TOOLS),
    MutationScopeRule::contains("/tools", SCOPE_TOOLS),
    MutationScopeRule::contains("/models", SCOPE_TOOLS),
    MutationScopeRule::contains("/mcp-servers", SCOPE_TOOLS),
    MutationScopeRule::contains("/sandbox-providers", SCOPE_TOOLS),
    MutationScopeRule::contains("/skills-store", SCOPE_TOOLS),
    // Canonical Company Skill validation and persistence are tenant-scoped
    // tool-governance operations. The route uses `company-skills` rather than
    // the older `/skills/` namespace, so it needs an explicit match before the
    // company-root SCOPE_ANY fallback.
    MutationScopeRule::contains("/company-skills", SCOPE_TOOLS),
    MutationScopeRule::contains("/shared-packages", SCOPE_POLICY),
    // Governed typed command dispatch is tooling: the same coarse grant that
    // admits catalog calls and batch dispatch admits registry operations. The
    // command ledger, not the scope, decides approval-gated operations.
    MutationScopeRule::contains("/commands/dispatch", SCOPE_TOOLS),
    MutationScopeRule::template(
        "api/company/companies/*/decision-episodes/*/curations",
        SCOPE_VALIDATION,
    ),
    MutationScopeRule::contains("/decision-curations", SCOPE_VALIDATION),
    MutationScopeRule::contains("/model-training/datasets", SCOPE_VALIDATION),
    MutationScopeRule::contains("/model-training/releases", SCOPE_VALIDATION),
    MutationScopeRule::template(
        "api/company/companies/*/model-training/inference",
        SCOPE_TASKS,
    ),
    MutationScopeRule::contains("/decision-episodes", SCOPE_TASKS),
    MutationScopeRule::contains("/improvement-episodes", SCOPE_TASKS),
    MutationScopeRule::contains("/packs", SCOPE_POLICY),
    MutationScopeRule::contains("/skills/", SCOPE_TOOLS),
    MutationScopeRule::contains("/migrations/legacy-agent-data", SCOPE_TOOLS),
    MutationScopeRule::contains("/governed-analytics", SCOPE_TOOLS),
    MutationScopeRule::contains("/schema-catalog", SCOPE_TOOLS),
    MutationScopeRule::contains("/rlm-tools", SCOPE_TOOLS),
    MutationScopeRule::contains("/openapi/", SCOPE_TOOLS),
    MutationScopeRule::contains("/tool-sources", SCOPE_TOOLS),
    MutationScopeRule::contains("/web-run", SCOPE_TOOLS),
    MutationScopeRule::contains("/web-search", SCOPE_TOOLS),
    MutationScopeRule::contains("/dialogue/", SCOPE_TOOLS),
    MutationScopeRule::contains("/hitl", SCOPE_POLICY),
    MutationScopeRule::contains("/policies", SCOPE_POLICY),
    MutationScopeRule::contains("/policy", SCOPE_POLICY),
    MutationScopeRule::contains("/admission-control", SCOPE_POLICY),
    MutationScopeRule::contains("/context-policies", SCOPE_POLICY),
    MutationScopeRule::contains("/go-live-checklist", SCOPE_POLICY),
    MutationScopeRule::contains("/runtime-policy", SCOPE_POLICY),
    MutationScopeRule::contains("/workflow-definitions", SCOPE_POLICY),
    // Document branding and invoice-format overrides are company policy
    // mutations. Keep this specific route classified consistently with the
    // handler-owned policy transaction.
    MutationScopeRule::contains("/document-profile", SCOPE_POLICY),
    MutationScopeRule::contains("/profile", SCOPE_POLICY),
    MutationScopeRule::contains("/governance/", SCOPE_POLICY),
    MutationScopeRule::contains("/capability-home", SCOPE_POLICY),
    MutationScopeRule::contains("/work-packages/delegations", SCOPE_POLICY),
    MutationScopeRule::contains(
        "/work-packages/delegation-expiry-warning-windows",
        SCOPE_POLICY,
    ),
    MutationScopeRule::contains("/work-packages/principal-tokens", SCOPE_POLICY),
    MutationScopeRule::contains("/scenarios", SCOPE_SCENARIO),
    MutationScopeRule::contains("/workspace/", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/context-repo/", SCOPE_WORKSPACE_FILES),
    // Enterprise snapshots use the handler's validation authority.
    MutationScopeRule::contains("/intelligence/enterprise-context/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/snapshots", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/rewind-points", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/thread-sessions", SCOPE_WORKSPACE_FILES),
    MutationScopeRule::contains("/self-improvement", SCOPE_SELF_IMPROVEMENT),
    MutationScopeRule::contains("/improvement-runs", SCOPE_SELF_IMPROVEMENT),
    MutationScopeRule::contains("/failure-classes", SCOPE_SELF_IMPROVEMENT),
    MutationScopeRule::contains("/trace-router", SCOPE_TRACE_PROMOTION),
    MutationScopeRule::contains("/trace-skill", SCOPE_TRACE_PROMOTION),
    MutationScopeRule::contains("/traces/", SCOPE_TRACE_PROMOTION),
    MutationScopeRule::contains("/eval-pack", SCOPE_VALIDATION),
    MutationScopeRule::contains("/kill-criteria", SCOPE_VALIDATION),
    MutationScopeRule::contains("/dsh-adaptations", SCOPE_VALIDATION),
    MutationScopeRule::contains("/promotion", SCOPE_VALIDATION),
    // Installed application behavior uses tools authority. Match only the exact
    // public endpoint; extension trust, lifecycle and future sibling paths stay policy.
    MutationScopeRule::template(
        "api/company/companies/*/extensions/applications",
        SCOPE_TOOLS,
    ),
    // Extension Center admission, broker declarations, dev links, safe mode,
    // and crash reporting all revalidate the principal in their handler-owned
    // transaction and therefore share the extension policy lane.
    MutationScopeRule::contains("/extensions", SCOPE_POLICY),
    MutationScopeRule::contains("/promote/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/flywheel", SCOPE_VALIDATION),
    MutationScopeRule::contains("/sentinel", SCOPE_VALIDATION),
    MutationScopeRule::contains("/review-artifacts/", SCOPE_TASKS),
    MutationScopeRule::contains("/handbook-proposals", SCOPE_TASKS),
    MutationScopeRule::contains("/papercuts", SCOPE_TASKS),
    MutationScopeRule::contains("/diagnostics", SCOPE_TASKS),
    MutationScopeRule::contains("/ttsr", SCOPE_POLICY),
    // Prepared run-fork branch execution reuses the task admission transaction
    // before claiming the branch intent, so it belongs to the task lane.
    MutationScopeRule::contains("/run-fork-branches", SCOPE_TASKS),
    // Subagent delegation prepares and dispatches ordinary child tasks under
    // the task admission transaction, so it belongs to the task lane too.
    MutationScopeRule::contains("/subagent-spawns", SCOPE_TASKS),
    // Authenticated Gate selection is a consequential task/run mutation. The
    // handler owns the short transaction that revalidates the principal and
    // invokes the database-owned spend/settlement function.
    MutationScopeRule::contains("/run-forks", SCOPE_TASKS),
    // Resilience records have narrower owners than the general intelligence
    // lane. Keep these before `/intelligence/` so the central admission scope
    // agrees with each handler-owned transaction.
    MutationScopeRule::contains(
        "/intelligence/resilience/provider-observations",
        SCOPE_TASKS,
    ),
    MutationScopeRule::contains("/intelligence/resilience/records", SCOPE_POLICY),
    MutationScopeRule::contains("/intelligence/outcome-radar/", SCOPE_TASKS),
    // CCIR conditions and ingest receipts change halt policy, so both routes
    // use the policy lane their handler revalidates.
    MutationScopeRule::contains("/ccir", SCOPE_POLICY),
    // Navigator lifecycle records and task creation are task authority.
    MutationScopeRule::contains("/navigator/", SCOPE_TASKS),
    MutationScopeRule::contains("/intelligence/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/gepa/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/optimizers/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/eval-reviews", SCOPE_VALIDATION),
    MutationScopeRule::contains("/validation/", SCOPE_VALIDATION),
    MutationScopeRule::contains("/workflows", SCOPE_WORKFLOW),
    // Workflow frame admission and approval decisions mutate task/run
    // execution state and revalidate SCOPE_TASKS inside their own transaction.
    MutationScopeRule::contains("/workflow-approvals", SCOPE_TASKS),
    MutationScopeRule::contains("/routines", SCOPE_WORKFLOW),
    MutationScopeRule::contains("/runtime/daemons", SCOPE_DAEMON),
    MutationScopeRule::contains("/tasks", SCOPE_TASKS),
    MutationScopeRule::contains("/goals", SCOPE_TASKS),
    MutationScopeRule::contains("/projects", SCOPE_TASKS),
    // Workforce identity and role changes are authority-policy mutations, not
    // ordinary task operations. Keeping these under SCOPE_TASKS lets a
    // tasks-only principal create or patch itself into an owner/admin role.
    MutationScopeRule::contains("/agents", SCOPE_POLICY),
    // Hire-pack materialization uses the same owner/admin lifecycle guard as
    // direct agent creation, so keep the tenant route in the policy lane
    // instead of falling through to the global SCOPE_ANY catch-all.
    MutationScopeRule::contains("/hire-pack", SCOPE_POLICY),
    // Independent result certification is a quality-policy mutation. Keep it
    // ahead of the broader agent-run task rule so only policy-scoped
    // principals can append a verdict.
    MutationScopeRule::contains("/quality-verdicts", SCOPE_POLICY),
    MutationScopeRule::contains("/agent-runs", SCOPE_TASKS),
    MutationScopeRule::contains("/surfaces", SCOPE_TASKS),
    MutationScopeRule::contains("/openui", SCOPE_TASKS),
    MutationScopeRule::contains("/dri-assignments", SCOPE_TASKS),
    MutationScopeRule::contains("/issue-labels", SCOPE_TASKS),
    // News-digest configuration and runs are egress-policy mutations: both
    // handlers lock and revalidate SCOPE_POLICY in their own transactions.
    MutationScopeRule::contains("/news-feed-policy", SCOPE_POLICY),
    MutationScopeRule::contains("/news-digests", SCOPE_POLICY),
    MutationScopeRule::contains("/squads", SCOPE_TASKS),
    MutationScopeRule::contains("/beads/", SCOPE_TASKS),
    MutationScopeRule::contains("/execution-events", SCOPE_TASKS),
    MutationScopeRule::contains("/dead-star", SCOPE_TASKS),
    MutationScopeRule::contains("/review-annotations", SCOPE_TASKS),
    MutationScopeRule::contains("/agent-channel", SCOPE_TASKS),
    MutationScopeRule::contains("/spawn-rules", SCOPE_TASKS),
    MutationScopeRule::contains("/task-handoffs", SCOPE_TASKS),
    MutationScopeRule::contains("/plan/materialize", SCOPE_TASKS),
    MutationScopeRule::contains("/control/v2/", SCOPE_TASKS),
    MutationScopeRule::contains("/context-map", SCOPE_CONTEXT),
    MutationScopeRule::contains("/context-canvas", SCOPE_CONTEXT),
    MutationScopeRule::contains("/blob-store", SCOPE_MEMORY),
    MutationScopeRule::contains("/work-packages/daemon", SCOPE_DAEMON),
    MutationScopeRule::contains("/work-packages/halo", SCOPE_HALO),
    MutationScopeRule::contains("/work-packages/workflow", SCOPE_WORKFLOW),
    // hsm-20f: four routes reached `company_root`'s SCOPE_ANY fallback, which the
    // inventory reports as "no explicit shared runtime scope rule" — a wildcard
    // scope on a mutation route means any scoped principal can reach it. Each
    // scope below is the one the handler itself already enforces, not a fresh
    // judgement: `release_bound` locks on SCOPE_VALIDATION, and both signing-key
    // routes build their governance context with SCOPE_SIGNING_KEYS. `post_run_steer`
    // mutates a live `agent_runs` row, which is SCOPE_TASKS like every other
    // run-directed route.
    //
    // Deliberately placed immediately before the `company_root` catch-all: these
    // patterns are narrow, but appending them here means no route that already
    // matched an earlier rule can have its scope changed by this addition.
    MutationScopeRule::contains("/quality-ratchet", SCOPE_VALIDATION),
    MutationScopeRule::contains("/work-packages/signing-keys", SCOPE_SIGNING_KEYS),
    MutationScopeRule::contains("/runs/", SCOPE_TASKS),
    // Same reasoning, second batch: nine more routes reached SCOPE_ANY through the
    // absence of any rule, which lets a principal scoped to anything at all reach
    // them. Each scope below is the one the handler ALREADY revalidates in its own
    // transaction, so this narrows the central guard to agree with the handler
    // rather than inventing a new lane:
    //   gateway inbound            -> SCOPE_TASKS  (revalidate_mutation_admission_tx)
    //   gateway outbox/claim/…     -> SCOPE_TOOLS  (revalidate_mutation_admission_tx)
    //   native-action decision     -> SCOPE_TASKS  (revalidate_mutation_admission_tx)
    // The remaining two have no scope of their own to copy. `/cli-auth/` mints and
    // revokes principal tokens, so it shares the lane of the principal-token route
    // above; both are specialised/bootstrap lanes that never open a guard
    // transaction, and the rule states the lane the way that one does. The operator
    // canary drives governance deny-paths and appends `governance_events` receipts
    // for the controls it exercised, which is the policy lane too.
    MutationScopeRule::contains("/gateway/inbound", SCOPE_TASKS),
    MutationScopeRule::contains("/gateway/outbox", SCOPE_TOOLS),
    // Operator notice targets register gateway threads for automated notices;
    // the handlers lock and revalidate SCOPE_CONNECTORS and require a human
    // owner/admin.
    MutationScopeRule::contains("/operator-notice-targets", SCOPE_CONNECTORS),
    MutationScopeRule::contains("/native-action-approvals", SCOPE_TASKS),
    MutationScopeRule::contains("/tool-call-approvals", SCOPE_TOOLS),
    MutationScopeRule::contains("/approval-requests/", SCOPE_POLICY),
    MutationScopeRule::contains("/external-effect-approvals", SCOPE_TOOLS),
    MutationScopeRule::contains("/cli-auth/", SCOPE_POLICY),
    // Outside-agent OAuth mints and rotates principal tokens like `/cli-auth/`.
    MutationScopeRule::contains("/agent-app-auth/", SCOPE_POLICY),
    // Human-access routes are a specialised identity lane like `/cli-auth/`:
    // the handler authenticates a server-held device key (and mints principal
    // tokens) in its own transaction and never opens the central guard, so the
    // rule states the lane the way the cli-auth bootstrap rule above does
    // instead of letting the family fall through to the SCOPE_ANY wildcard.
    MutationScopeRule::contains("/human-access/", SCOPE_POLICY),
    // Customer personal-agent routes register agent clients, issue customer
    // consent invites, and run the OAuth flow that grants an external agent
    // read access to one customer's records: the customers lane, stated here
    // rather than inherited from the company-root wildcard. The handlers own
    // their authentication and never open the central guard.
    MutationScopeRule::contains("/customer-agent/", SCOPE_CUSTOMERS),
    MutationScopeRule::contains("/operator/canary", SCOPE_POLICY),
    MutationScopeRule::contains("/risk-posture", SCOPE_POLICY),
    MutationScopeRule::company_root(SCOPE_ANY),
];

fn mutation_scope(path: &str) -> &'static str {
    if human_approval_mutation_path(path) {
        return HUMAN_APPROVAL_SCOPE;
    }
    MUTATION_SCOPE_RULES
        .iter()
        .copied()
        .find(|rule| rule.matches(path))
        .map(|rule| rule.scope)
        .unwrap_or(SCOPE_ANY)
}

/// Route families whose handlers own the canonical authority lock and perform their
/// route-appropriate authority check inside the same transaction that performs authoritative DML.
/// Most delegated routes call [`revalidate_mutation_admission_tx`]; agent-principal and admin-only
/// routes use their stricter principal/admin checks instead, because requiring a delegation there
/// would reject the authority model those routes intentionally implement. Connector routes may
/// commit only a durable, configuration-bound external-effect claim in that transaction; network
/// I/O happens after the claim and settles it monotonically.
///
/// For these the central guard releases its connection before `next.run`, because a guard that
/// stays checked out while the handler asks the same pool for another connection deadlocks under
/// a bounded pool. Serialization is not lost: it moves into the handler transaction, where it is
/// strictly tighter, since the applicable authority check and either the mutation or its durable
/// claim now commit atomically. Revocation and connector-policy disablement prevent new claims;
/// already-claimed effects must be drained before an operator treats the lane as quiesced.
///
/// Only add a route here once its handler takes [`lock_mutation_authority_tx`], performs the
/// applicable in-transaction identity/scope/delegation or principal/admin check, and commits its
/// DML or durable external-effect claim in that same transaction. Anything not listed keeps the
/// guard and its existing behaviour.
const HANDLER_OWNED_ADMISSION_ROUTES: &[MutationRoutePattern] = &[
    // The OpenUI host delegates writes to governed Surface admission.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/openui"),
    // Living world: proposals and calls revalidate SCOPE_TOOLS, and decisions, rollbacks and
    // retirements revalidate the human-approval lane, each under the company authority lock
    // with its version/head/state DML, ledger event and receipt in the same transaction.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/definitions"),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/world/definitions/*/decision",
    ),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/heads/*/rollback"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/heads/*/retire"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/calls"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/requests"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/grants"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/grants/*/revoke"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/calls/*/undo"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/repair-enrollment"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/repairs/*/triage"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/repairs/*/retry"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/repairs/intake/*/triage"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/repairs/*/candidate"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/world/repairs/*/verification"),
    // Surface publication revalidates SCOPE_TASKS with its revision/event DML
    // under the same company authority lock.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/surfaces"),
    // OpenUI delegates writes to the same transaction-owning Surface handlers.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/openui"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/surfaces/compact"),
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/surfaces/*"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/surfaces/*/events"),
    // Enterprise-context writes own one SCOPE_VALIDATION transaction from the canonical lock
    // through principal revalidation, append-only receipt, and commit.
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/enterprise-context/snapshots",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/enterprise-context/lineage",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/enterprise-context/mappings",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/enterprise-context/metrics",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/enterprise-context/reconciliations",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/enterprise-context/access-policies",
    ),
    // Resilience record commands own one SCOPE_POLICY transaction. Even an
    // "activation" is an inert reviewed record and cannot create runtime
    // policy, admission, task, run, grant, or recovery-outbox authority.
    MutationRoutePattern::template("/api/company/companies/*/intelligence/resilience/records"),
    // The provider broker binds one secret-free readiness/quota report to the
    // already-minted run grant. The handler revalidates SCOPE_TASKS and the
    // immutable company/run/principal/provider/model tuple before recording.
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/resilience/provider-observations",
    ),
    // Accepting a Radar opportunity creates the canonical task and both
    // receipts in one SCOPE_TASKS transaction owned by the handler.
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/outcome-radar/*/decision",
    ),
    // Native capability actions revalidate the run principal and signed grant
    // under the canonical task lock before appending an immutable action
    // authorization or settlement receipt.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/authorize",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/*/settle",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/events",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/finish",
    ),
    // A run's own session credential: the signed grant is revalidated under the
    // canonical task lock before an in-memory gateway token is minted.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/session-credential",
    ),
    // The broker's ACP recorder appends and reloads one principal's provider
    // chat; the handler revalidates the live grant in its own transaction.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/conversation",
    ),
    // The broker's provider evidence is authorised by its signed run grant:
    // record_grant_evidence takes the canonical task lock and validates the
    // live grant in its own transaction before appending the observation, so
    // the central guard must release first or the two locks deadlock.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/capability-actions/provider-evidence",
    ),
    // The separate high-risk desktop surface prepares and durably claims an
    // exact frame/snapshot-bound effect, then re-takes the same task authority
    // lock immediately before input and holds it through settlement.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/desktop-control/observe"),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/desktop-control/computer",
    ),
    // Runtime controls own one short transaction for principal revalidation,
    // idempotency, and the typed control receipt. Release the central
    // admission connection before the handler opens that transaction.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/control"),
    // Run-tree spend ceiling: the handler takes the SCOPE_TASKS authority lock,
    // revalidates admission, upserts, and receipts in one transaction.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/tree-budget"),
    // Model escalation: parity verdict + receipt in one handler-owned
    // transaction; the fork step revalidates in its own short transaction
    // before the successor machinery runs.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/escalate-model"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/escalate-model/fork"),
    // MCP lifecycle actions own the connector lock and revalidate the
    // authenticated principal in their short transaction.
    MutationRoutePattern::template("/api/company/companies/*/mcp/connectors/*/lifecycle"),
    MutationRoutePattern::template("/api/company/companies/*/mcp/connectors/*/elicitation"),
    // Setup observations are immutable evidence from an already-authenticated
    // MCP/desktop round trip; the handler revalidates connector scope before
    // appending the receipt and never grants runtime authority.
    MutationRoutePattern::template("/api/company/companies/*/setup-readiness/observations"),
    // Compact & Continue commits its intent/claim transitions in short
    // Company OS transactions, then performs the dialogue-sidecar recovery
    // decision under the canonical session locks.
    MutationRoutePattern::template("/api/company/companies/*/dialogue/sessions/*/compact-continue"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/admissions"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/runtime/safe-mode"),
    MutationRoutePattern::template("/api/company/companies/*/capability-home/safe-mode"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/mcp-declarations"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/contributions"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/dev-links"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/capabilities"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/health/crash"),
    // Controlled execution delegates to a backend-specific transaction that
    // re-takes the canonical task authority lock and revalidates the exact
    // admitted company/principal before dispatch.
    MutationRoutePattern::method_template("POST", "/api/company/tasks/*/execute"),
    MutationRoutePattern::method_template("POST", "/api/company/tasks/*/execution-events"),
    MutationRoutePattern::method_template("POST", "/api/company/tasks/*/fork"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/agent-runs/*/park"),
    // Operator hold verbs own one SCOPE_TASKS transaction apiece: pause
    // validates through the decision core and (until the cooperative yield
    // lands) refuses a live worker; resume records the release on the wait
    // condition's own row so the poller re-admits through the one resume door.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/agent-runs/*/pause"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/agent-runs/*/resume"),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/agent-runs/*/wait-resume",
    ),
    // The news-digest trigger performs a bounded external feed fetch and one
    // LLM synthesis between two handler-owned SCOPE_POLICY transactions
    // (authorize+receipt before the wire call; persist+receipt after).
    // Holding the central admission guard across ~60s of external latency
    // would starve the pool, so the handler re-takes the authority lock
    // itself in each transaction.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/news-digests"),
    // Governed Analytics executes source SQL in a separate database-enforced read-only
    // transaction, then owns one canonical SCOPE_TOOLS transaction that revalidates the
    // principal and appends the immutable result receipt before anything is returned.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/governed-analytics/query",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/governed-analytics/compile",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/governed-analytics/queries/*/versions/*/review",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/governed-analytics/certifications",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/governed-analytics/certifications/*/deprecate",
    ),
    MutationRoutePattern::method_template("PATCH", "/api/company/companies/*/connectors/*"),
    MutationRoutePattern::template("/api/company/companies/*/credentials/rewrap"),
    MutationRoutePattern::template("/api/company/companies/*/migrations/legacy-agent-data"),
    MutationRoutePattern::template("/api/company/companies/*/skills/agentskills/import"),
    MutationRoutePattern::template("/api/company/companies/*/skills/agentskills/import-from-fs"),
    MutationRoutePattern::template("/api/company/companies/*/skills/bootstrap/prune"),
    MutationRoutePattern::template("/api/company/companies/*/skills/import-hermes"),
    // Canonical Company Skill persistence takes the SCOPE_TOOLS authority
    // lock and revalidates the admitted principal in the same transaction as
    // the immutable row and governance receipt.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/company-skills"),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/company-skills/*/lifecycle",
    ),
    // Restore-version owns one tenant transaction: SCOPE_TOOLS lock, exact
    // admission revalidation, active-human-owner check, the candidate-only
    // restore write (the version trigger attributes it to the actor), and the
    // governance receipt.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/company-skills/*/restore-version",
    ),
    MutationRoutePattern::template("/api/company/companies/*/shared-packages/publish"),
    MutationRoutePattern::template("/api/company/companies/*/shared-packages/*/install"),
    MutationRoutePattern::template("/api/company/companies/*/thread-sessions/*/join"),
    MutationRoutePattern::template("/api/company/email/operator-queue/*/decision"),
    MutationRoutePattern::template("/api/company/email/operator-queue/*/propose-reply"),
    // These route families reach reviewed shared helpers that take the
    // canonical lock in their own transaction. Keeping the middleware guard
    // across the handler would self-deadlock on the bounded pool.
    MutationRoutePattern::template("/api/company/companies/*/agent-channel-messages/*/ack"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/members"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/messages"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/group-turns"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/wake"),
    // Workflow frames own one transaction from the canonical lock through
    // exact admission revalidation, frame/approval DML, wake intent, and
    // commit. The approval decision route takes HUMAN_APPROVAL_SCOPE; frame
    // admission stays on SCOPE_TASKS. Registering them releases the central
    // connection before the handler asks the same pool for that transaction.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/workflow-frames/admit-next",
    ),
    MutationRoutePattern::template("/api/company/companies/*/workflow-approvals/*/decision"),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/generations",
    ),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/runs/*/handbook-proposals"),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/handbook-proposals/*/decision",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/handbook-proposals/*/revisions",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/handbook-proposals/*/revisions/*/index",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/handbook-proposals/*/revisions/*/revoke",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/review-map/focuses/*",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/annotations/*/outcomes",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/calibration-candidates",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/calibration-candidates/*/promote",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/intelligence/calibration-candidates/*/promotions/*/rollback",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/approve",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/send",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/synchronize",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/deliveries/*/promote-task",
    ),
    // tbh.1.2.5.4: the work-package work-action family. All five reach
    // `work_package_mutation_guard_tx`, which takes the company authority lock
    // first, resolves the principal inside the handler's transaction, builds the
    // governance context and refuses an unscoped bearer where the company
    // enforces delegation — the same four properties `task_mutation_guard_tx`
    // carries, verified by the inventory against the body rather than the name.
    //
    // Registration and the lock had to land together: taking that lock while the
    // central guard still held it across `next.run` is a self-deadlock, not a fix.
    //
    // The lane's three authority-administering routes (delegation revoke,
    // principal-token revoke/rotate) are deliberately NOT here. They resolve
    // authority by another path and each needs its serialization argument
    // written down rather than assumed.
    MutationRoutePattern::template("/api/company/companies/*/work-packages/daemon/install"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/daemon/wake"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/workflow/trigger"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/halo/report"),
    // zwzy: signing-key enrollment and revocation own one SCOPE_SIGNING_KEYS
    // transaction. The admin-only guard locks first, authenticates the caller,
    // verifies an active owner/admin role, and the transaction-aware registry
    // helpers keep the key mutation and receipt on that same connection.
    MutationRoutePattern::template("/api/company/companies/*/work-packages/signing-keys"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/signing-keys/*/revoke"),
    MutationRoutePattern::template(
        "/api/company/companies/*/work-packages/signing-keys/webauthn/registration/start",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/work-packages/signing-keys/webauthn/registration/finish",
    ),
    MutationRoutePattern::template("/api/company/companies/*/hitl/webauthn/authentication/start"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/effects/approval/finish"),
    // zwzy: OpenAPI ingestion already owns one transaction for source/tool
    // replacement and its receipt. Its canonical SCOPE_TOOLS lock now leads
    // that transaction, while the existing in-transaction principal and
    // delegation check remains unchanged.
    MutationRoutePattern::template("/api/company/companies/*/openapi/ingest"),
    // hsm-self-resolving-principal-admission-zwzy, first mechanical batch.
    // Serialization argument: each of these four handlers owns ONE transaction
    // that takes the canonical authority lock FIRST and then revalidates on it
    // (hitl via require_governed_principal_tx, context-policy create via
    // revalidate_mutation_admission_tx), so the guard can release before
    // next.run without a second connection ever being needed.
    // update_preference resolves its tenant with an UNLOCKED pre-read before
    // the canonical lock and only then re-reads FOR UPDATE, keeping the lock
    // order canonical -> rows everywhere.
    MutationRoutePattern::exact("/api/company/hitl/preferences"),
    MutationRoutePattern::template("/api/company/hitl/preferences/*"),
    MutationRoutePattern::template(
        "/api/company/companies/*/hitl/preferences/*/learned-flip/decision",
    ),
    MutationRoutePattern::exact("/api/company/hitl/record-override"),
    MutationRoutePattern::template("/api/company/companies/*/hitl/record-override"),
    MutationRoutePattern::exact("/api/company/context-policies"),
    // hsm-self-resolving-principal-admission-zwzy, second batch: the
    // agent-channel interaction family joins post_channel and post_ack (the
    // file's two worked examples). Each handler owns one tenant transaction
    // that takes the canonical lock, revalidates the admission, and runs its
    // channel mutation through the _tx helper (send_message_with_reply_tx
    // existed; advance_cursor_tx and heartbeat_tx were extracted, moving the
    // membership access check INSIDE the same transaction as the write).
    // Moderator/member authority checks remain the routes' own resolvers.
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/cursor"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/members"),
    // Zeron group edits: rename/archive and member removal own one tenant
    // transaction exactly like post_member — canonical SCOPE_TASKS lock,
    // admission revalidation, principal-token creator/owner/admin check,
    // channel-row lock, DML, and the authored_channel_* receipt.
    MutationRoutePattern::method_template("PATCH", "/api/company/companies/*/agent-channels/*"),
    MutationRoutePattern::method_template(
        "DELETE",
        "/api/company/companies/*/agent-channels/*/members/*",
    ),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/messages"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/group-turns"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channels/*/presence"),
    MutationRoutePattern::template("/api/company/companies/*/agent-channel-messages/*/moderation"),
    // Agent instances (`agent_instance/mod.rs`): each handler owns one tenant
    // transaction that takes the canonical lock for its scope, revalidates the
    // admission, and commits its DML (channel message + wake, approval request
    // or outbox row, alarm, outbox settlement, workspace-git receipt) together
    // with its receipt. Refusals roll back and are receipted afterwards.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/instance/send"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/instance/alarm"),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/instance/outbox/*/claim",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/instance/outbox/*/sent",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/instance/outbox/*/failed",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/instance/workspace/git",
    ),
    // zwzy D1, agent-principal class: these handlers own one transaction and
    // authenticate with `require_company_agent_principal_tx`, which is stronger
    // than the generic triple on identity (it demands an actual principal token
    // and share-locks the token against a live agent row) and deliberately not
    // delegation-scoped, because the principal acts as itself. Each now takes
    // the canonical lock first, inside that same transaction.
    // zwzy D1, admin-only class: admission-control and exploration-canary
    // mutations authenticate an admin principal and require an ACTIVE
    // owner/admin row, inside their own transaction. Not delegation-scoped:
    // admin authority is the model, and layering the generic triple on top
    // would demand a delegation no operator grants themselves.
    MutationRoutePattern::template("/api/company/companies/*/admission-control/overrides"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/overrides/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/policy/confirm"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/llm-gateway-policy"),
    MutationRoutePattern::template("/api/company/companies/*/agent-hooks/admission"),
    MutationRoutePattern::template("/api/company/companies/*/agent-hooks/receipts"),
    MutationRoutePattern::template("/api/company/companies/*/agent-hooks/context-reset"),
    MutationRoutePattern::template("/api/company/companies/*/agent-hooks/state-readback"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/exploration-canary"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas/*/verify"),
    MutationRoutePattern::template("/api/company/companies/*/eval-reviews/*"),
    MutationRoutePattern::template("/api/company/companies/*/context-canvas/branches"),
    // hsm-20f: post_ack owns its transaction, takes the authority lock and
    // revalidates on it. acknowledge_tx runs in the same transaction, so the
    // route uses one connection end to end.
    MutationRoutePattern::template("/api/company/companies/*/agent-channel-messages/*/ack"),
    // zwzy: the global-id settlement route resolves the event's tenant without a row
    // lock, then owns one transaction for canonical authority locking, admission
    // revalidation, the settlement update, and its authenticated receipt.
    MutationRoutePattern::template("/api/company/dead-star/royalty-events/*/settle"),
    // zwzy: checklist completion resolves its global item id without a row
    // lock, then owns one SCOPE_POLICY transaction for canonical authority
    // locking, exact admission revalidation, actor attribution, update, and
    // commit. The UPDATE repeats both item and company binding.
    MutationRoutePattern::template("/api/company/go-live-checklist/*/complete"),
    // zwzy: improvement-run decisions resolve the global run id without a row
    // lock, then own one SCOPE_SELF_IMPROVEMENT transaction for canonical
    // locking, exact admission revalidation, decision checks, mutation, and
    // authenticated receipt. Quality-bound observation remains post-commit and
    // best-effort, matching its established failure contract.
    MutationRoutePattern::template("/api/company/improvement-runs/*/decision"),
    // zwzy Wall 3: dialogue mutations revalidate admission in a short
    // transaction, release it before filesystem I/O, and serialize the actual
    // session resource with a process-local async mutex. Fork locks both source
    // and target in canonical key order. This is valid for the single console
    // supervisor tree; multi-process support must replace it with a shared lease.
    MutationRoutePattern::template("/api/company/companies/*/dialogue/sessions/*/fork"),
    MutationRoutePattern::template("/api/company/companies/*/dialogue/sessions/*/ingest"),
    MutationRoutePattern::template("/api/company/companies/*/dialogue/sessions/*/rewind"),
    // zwzy Wall 3, first workspace-files slice: both delete transports keep
    // verified admission and durable intent in one short transaction, then
    // hold an existing exclusive agent-file lease across the filesystem
    // delete and terminal receipt without retaining a database connection.
    MutationRoutePattern::method_template("DELETE", "/api/company/companies/*/workspace/file"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/file/delete"),
    // zwzy Wall 3, remaining workspace-files family. These routes are
    // registered together with their handler-owned short admission
    // transaction and shared lease boundary; PUT/upload/mkdir serialize one
    // normalized path, while trash atomically leases both rename paths.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/workspace/file"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/file/trash"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/mkdir"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/upload"),
    // Dev-session leases revalidate under a short handler-owned authority transaction.
    MutationRoutePattern::template("/api/company/companies/*/workspace/file-leases/ensure"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/file-leases/release-session"),
    // zwzy: connector configuration writes already own one database
    // transaction for governed authority, configuration DML, receipt, and
    // commit. The canonical lock and exact admitted-principal revalidation
    // now live at the head of those same transactions.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/connector-accounts"),
    MutationRoutePattern::method_template(
        "PUT",
        "/api/company/companies/*/connector-session-templates/*",
    ),
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/connector-sessions/*"),
    MutationRoutePattern::template(
        "/api/company/companies/*/connector-sessions/apply-role-template",
    ),
    // Connector-catalog registry. Each route opens its own transaction, takes
    // the canonical authority lock, authenticates the governed principal,
    // writes, and records its receipt before commit. Discovery is the one that
    // leaves the process: it admits, connects, then re-validates the admitted
    // principal before writing anything it learned.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/connector-accounts/*/agent-grants",
    ),
    MutationRoutePattern::method_template(
        "DELETE",
        "/api/company/companies/*/connector-accounts/*/agent-grants/*",
    ),
    MutationRoutePattern::template("/api/company/companies/*/connectors/registry"),
    // Installing a directory entry owns the same short admission transaction.
    // Leaving it off this list let the central guard hold the authority lock
    // while the handler waited for it — a deadlock, not a refusal.
    MutationRoutePattern::template("/api/company/companies/*/connectors/registry/install"),
    MutationRoutePattern::method_template(
        "PATCH",
        "/api/company/companies/*/connectors/registry/*",
    ),
    MutationRoutePattern::method_template(
        "DELETE",
        "/api/company/companies/*/connectors/registry/*",
    ),
    MutationRoutePattern::template("/api/company/companies/*/connectors/registry/*/discover"),
    MutationRoutePattern::template(
        "/api/company/companies/*/connectors/registry/*/tools/*/promote",
    ),
    MutationRoutePattern::template("/api/company/companies/*/trigger-subscriptions"),
    // zwzy: Flywheel evidence/selection and claim preparation already commit
    // through one tenant transaction. They now take the canonical validation
    // lock before executor/principal authentication and before their existing
    // idempotency or task-row locks.
    MutationRoutePattern::template("/api/company/companies/*/flywheel/bead-evidence"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/claim-offers"),
    MutationRoutePattern::template(
        "/api/company/companies/*/flywheel/projection-reconciliation-events",
    ),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/selection-decisions"),
    MutationRoutePattern::template(
        "/api/company/companies/*/flywheel/selection-decisions/*/prepare-claim",
    ),
    // zwzy: live steering holds a process-local per-run delivery boundary
    // before opening its short SCOPE_TASKS admission/admin transaction, then
    // retains that boundary through the non-blocking queue send and receipt.
    MutationRoutePattern::template("/api/company/companies/*/runs/*/steer"),
    // zwzy: trace re-runs commit their existing lease-recoverable promotion
    // claim under canonical trace-promotion admission before worker dispatch.
    MutationRoutePattern::template("/api/company/companies/*/trace-skill-promotions/*/re-run"),
    // zwzy/shared workflow-frame lane: checkpoint binding owns its canonical
    // SCOPE_TASKS admission transaction before the append-only evidence bind.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/workflow-frames/*/checkpoint",
    ),
    // zwzy/shared workflow-frame lane: successor binding records the exact
    // cross-run lineage edge in the handler-owned transaction; it cannot
    // restore a workspace or schedule the successor.
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/workflow-frames/*/successor",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/workflow-frames/*/successor/prepare",
    ),
    // zwzy: Trace-to-Skill proposal creation and verification share one
    // transaction-owned promotion guard. The rerun route is intentionally absent:
    // it crosses an external worker dispatch and later reconciliation transactions.
    MutationRoutePattern::template("/api/company/companies/*/traces/*/skill-proposals"),
    // Curation owns admission, source-head fencing, publication and receipts
    // in one transaction. Review and promotion require a device-backed human.
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/*/curations"),
    MutationRoutePattern::template("/api/company/companies/*/decision-curations/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/decision-curations/*/promote"),
    MutationRoutePattern::template("/api/company/companies/*/model-training/datasets"),
    MutationRoutePattern::template("/api/company/companies/*/model-training/datasets/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/model-training/releases"),
    MutationRoutePattern::template("/api/company/companies/*/model-training/releases/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/model-training/releases/*/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/model-training/inference"),
    MutationRoutePattern::template("/api/company/companies/*/trace-skill-promotions/*/verify"),
    // Each separated trace release transition locks and revalidates authenticated human authority in its own transaction.
    MutationRoutePattern::template("/api/company/companies/*/trace-skill-promotions/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/trace-skill-promotions/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/trace-skill-promotions/*/monitor"),
    MutationRoutePattern::template("/api/company/companies/*/trace-skill-promotions/*/rollback"),

    // zwzy: Control v2 queries and commands keep principal binding, work and
    // operation/command locks, offer mutation, receipts, and commit inside
    // their handler-owned transactions. The operation-status query branch
    // repeats the canonical authority lock in its delegated transaction owner.
    MutationRoutePattern::exact("/api/company/control/v2/query"),
    MutationRoutePattern::exact("/api/company/control/v2/command"),
    // zwzy: close preparation revalidates its request principal and calls the
    // existing prepare_close_tx path under the same canonical task lock and
    // transaction. Claim preparation remains refused in favor of Flywheel.
    MutationRoutePattern::template("/api/company/companies/*/beads/outbox/prepare"),
    // zwzy: governance-event creation uses generic policy-scope admission;
    // policy-rule creation retains its stronger active owner/admin authority.
    // Both keep mutation and receipt under one canonical policy lock.
    MutationRoutePattern::template("/api/company/companies/*/governance/events"),
    MutationRoutePattern::template("/api/company/companies/*/policies/rules"),
    MutationRoutePattern::template("/api/company/companies/*/web-run/egress-policy"),
    // The web search gateway revalidates SCOPE_TOOLS in its own transaction,
    // releases it across the provider call, and writes evidence, cache and
    // its receipt after a second revalidation.
    MutationRoutePattern::template("/api/company/companies/*/web-search"),
    MutationRoutePattern::template("/api/company/companies/*/review-annotations/*/ack"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/dispatch"),
    // zwzy: run telemetry now takes the SCOPE_TASKS authority lock and
    // revalidates the admitted principal in its own transaction before
    // locking/updating the task snapshot. Background receipt callers keep the
    // same core without HTTP admission; only this route needs the handler-owned
    // registry entry because the central middleware releases its connection.
    MutationRoutePattern::template("/api/company/tasks/*/run-telemetry"),
    // zwzy: blob storage performs the external object write first, then owns
    // the durable artifact index transaction under SCOPE_MEMORY. The object
    // key is the idempotent external claim; the Company OS row is serialized
    // and principal-revalidated by the handler before commit.
    MutationRoutePattern::exact("/api/company/blob-store"),
    // zwzy: policy patch and principal-token issuance already own their
    // transaction; the handlers now take the canonical policy lock first and
    // run the active owner/admin resolver on that same transaction.
    MutationRoutePattern::template("/api/company/companies/*/work-packages/policy"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/principal-tokens"),
    MutationRoutePattern::template(
        "/api/company/companies/*/work-packages/principal-tokens/*/revoke",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/work-packages/principal-tokens/*/rotate",
    ),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/delegations/*/revoke"),
    MutationRoutePattern::template("/api/company/companies/*/work-packages/delegations"),
    MutationRoutePattern::template(
        "/api/company/companies/*/work-packages/delegation-expiry-warning-windows",
    ),
    // zwzy: external-adapter wake owns its durable run-creation transaction;
    // the handler passes verified admission into that transaction before task
    // activation and the creation receipt, then performs provider I/O after
    // commit as an idempotent wake claim.
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/wake"),
    MutationRoutePattern::template("/api/company/companies/*/trigger-subscriptions/*/deliver"),
    MutationRoutePattern::template("/api/company/companies/*/agent-chat"),
    MutationRoutePattern::template("/api/company/companies/*/companion-history"),
    MutationRoutePattern::template("/api/company/tasks/*/execute-worker"),
    // The fixed operator-only Mac baseline owns short admission/settlement
    // transactions and revalidates task authority before any subprocess starts.
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/workspace-baseline-selftest",
    ),
    // Prepared run-fork branch execution performs the task admission lock and
    // revalidation before claiming the branch intent; release the central guard
    // before the handler opens those own transactions.
    MutationRoutePattern::template("/api/company/companies/*/run-fork-branches/*/execute"),
    // Gate selection releases the central connection and re-takes the
    // canonical task authority lock in its own transaction before invoking
    // the authenticated, spend-gated database function.
    MutationRoutePattern::template("/api/company/companies/*/run-forks/*/select"),
    // Governed subagent delegation revalidates against the parent (spawn) or
    // child (execute) task in its own admission transaction before mutating
    // the spawn ledger; the execute route then re-enters the canonical worker
    // admission path, which takes the same locks again.
    MutationRoutePattern::template("/api/company/companies/*/runs/*/subagents"),
    MutationRoutePattern::template("/api/company/companies/*/subagent-spawns/*/execute"),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/proposals/*/apply"),
    MutationRoutePattern::template("/api/company/companies/*/tools/*/call"),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/annotations",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/annotations/*/delivery",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/annotations/*",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/tasks/*/runs/*/review-artifacts/*/annotations/*/submit",
    ),
    // hsm-20f: the first of the self-resolving-principal family. `post_channel`
    // resolved its actor through `resolve_actor`, which opened a transaction of
    // its own — a second connection taken while the central guard held the
    // first. It now takes the authority lock, revalidates, resolves the
    // principal and runs `ensure_channel_tx` in one transaction.
    MutationRoutePattern::template("/api/company/companies/*/agent-channels"),
    // Reach their family's shared guard indirectly — through a same-file impl function, or
    // across files — so they take the authority lock without naming it.
    MutationRoutePattern::template("/api/company/tasks/*/release"),
    MutationRoutePattern::template("/api/company/tasks/*/terminal-break-glass"),
    MutationRoutePattern::template("/api/company/companies/*/scenarios/economics/resolve"),
    MutationRoutePattern::template("/api/company/scenarios/*/economics/resolve"),
    // Scenario Lab family: shares `scenario_governance_tx`, which now takes the authority
    // lock alongside the identity, scope and delegation checks it already performed in
    // the caller's transaction.
    MutationRoutePattern::template("/api/company/companies/*/scenarios"),
    MutationRoutePattern::template("/api/company/companies/*/scenarios/run"),
    MutationRoutePattern::template("/api/company/companies/*/scenarios/*/run"),
    MutationRoutePattern::template("/api/company/scenarios/*"),
    MutationRoutePattern::template("/api/company/scenarios/*/run"),
    MutationRoutePattern::template("/api/company/scenarios/*/*/run"),
    // Task-mutation family: these share `task_mutation_guard_tx`, which resolves identity,
    // scope and delegation inside the caller's transaction and now takes the authority
    // lock there too, so the central guard has nothing left to hold across them.
    MutationRoutePattern::template("/api/company/companies/*/spawn-rules"),
    MutationRoutePattern::template("/api/company/companies/*/tasks"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/handoffs"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/spawn-subagents"),
    MutationRoutePattern::template("/api/company/task-handoffs/*/actions/token"),
    MutationRoutePattern::template("/api/company/task-handoffs/*/review"),
    MutationRoutePattern::template("/api/company/tasks/*/blocker"),
    MutationRoutePattern::template("/api/company/tasks/*/checkout"),
    MutationRoutePattern::template("/api/company/tasks/*/context"),
    MutationRoutePattern::template("/api/company/tasks/*/conversation"),
    MutationRoutePattern::template("/api/company/tasks/*/decision"),
    MutationRoutePattern::template("/api/company/tasks/*/channel-decision-request"),
    MutationRoutePattern::template("/api/company/tasks/*/harness-overlay"),
    MutationRoutePattern::template("/api/company/tasks/*/requires-human"),
    MutationRoutePattern::template("/api/company/tasks/*/sla"),
    MutationRoutePattern::template("/api/company/tasks/*/state"),
    MutationRoutePattern::template("/api/company/tasks/*/stigmergic-note"),
    MutationRoutePattern::exact("/api/company/connectors/presets"),
    MutationRoutePattern::exact("/api/company/contracts/versions"),
    MutationRoutePattern::exact("/api/company/self-improvement/weekly-nudge"),
    MutationRoutePattern::template("/api/company/contracts/versions/*/status"),
    MutationRoutePattern::template("/api/company/companies/*/improvement-runs"),
    MutationRoutePattern::template("/api/company/companies/*/go-live-checklist/seed"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/feedback"),
    MutationRoutePattern::template("/api/company/companies/*/papercuts"),
    MutationRoutePattern::template("/api/company/companies/*/papercuts/*/resolve"),
    MutationRoutePattern::template("/api/company/companies/*/papercuts/*/promote-task"),
    MutationRoutePattern::template("/api/company/companies/*/diagnostics"),
    MutationRoutePattern::template("/api/company/companies/*/diagnostics/*/annotations"),
    MutationRoutePattern::template("/api/company/companies/*/ttsr/sessions"),
    MutationRoutePattern::template("/api/company/companies/*/ttsr/sessions/*/cancel"),
    MutationRoutePattern::template("/api/company/companies/*/thread-sessions"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/business-data/sync-runs"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/versions/*/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/versions/*/monitor"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/deltas/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/runtime-policy/import-best-config"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/feedback/*/promote-task"),
    MutationRoutePattern::template("/api/company/companies/*/context-map-proposals/*/verify"),
    MutationRoutePattern::template("/api/company/companies/*/context-repo/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/dashboards/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/promote/ladybug-bundle"),
    MutationRoutePattern::template("/api/company/companies/*/promote/rollback/*"),
    MutationRoutePattern::template("/api/company/companies/*/promote/roodb-skills"),
    MutationRoutePattern::template("/api/company/companies/*/tools/executions/*/resume"),
    MutationRoutePattern::template("/api/company/companies/*/tools/executions/*/reconcile"),
    MutationRoutePattern::template("/api/company/companies/*/goals"),
    MutationRoutePattern::template("/api/company/companies/*/eval-pack/preload-fixtures"),
    MutationRoutePattern::template("/api/company/companies/*/eval-pack/tasks"),
    MutationRoutePattern::template("/api/company/companies/*/eval-pack/tasks/*"),
    MutationRoutePattern::template("/api/company/companies/*/kill-criteria"),
    MutationRoutePattern::template("/api/company/companies/*/kill-criteria/*"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors/*"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors/*/accrue"),
    MutationRoutePattern::template("/api/company/companies/*/dead-star/contributors/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/goals/*"),
    MutationRoutePattern::template("/api/company/companies/*/connectors"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/*/verify"),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/analytics-store",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/definitions",
    ),
    MutationRoutePattern::template("/api/company/companies/*/sandbox-providers/register"),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/patch-versions/*/promote",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/patch-versions/*/rollback",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/patch-versions/*/start-canary",
    ),
    MutationRoutePattern::template("/api/company/companies/*/skills-store/install"),
    MutationRoutePattern::template("/api/company/companies/*/squads/*/members"),
    // Zeron team edits mirror add_squad_member: one transaction from the
    // SCOPE_TASKS lock through revalidation, DML, and the governed receipt.
    MutationRoutePattern::method_template("PATCH", "/api/company/companies/*/squads/*"),
    MutationRoutePattern::method_template("DELETE", "/api/company/companies/*/squads/*/members/*"),
    MutationRoutePattern::template("/api/company/companies/*/sync/paperclip-goals"),
    MutationRoutePattern::template("/api/company/companies/*/workflows"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/child"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/transition"),
    MutationRoutePattern::template("/api/company/companies/*/workflow-definitions/import"),
    MutationRoutePattern::template("/api/company/companies/*/workflow-definitions/*/archive"),
    MutationRoutePattern::template(
        "/api/company/companies/*/workflow-definitions/*/versions/*/promotion-events",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/workflow-definitions/*/versions/*/tasks/*",
    ),
    MutationRoutePattern::template("/api/company/companies/*/profile"),
    MutationRoutePattern::template("/api/company/companies/*/document-profile"),
    MutationRoutePattern::template("/api/company/companies/*/dri-assignments"),
    MutationRoutePattern::template("/api/company/companies/*/dri-assignments/*"),
    MutationRoutePattern::template("/api/company/companies/*/go-live-checklist"),
    MutationRoutePattern::template("/api/company/companies/*/issue-labels"),
    MutationRoutePattern::template("/api/company/companies/*/issue-labels/seed-defaults"),
    MutationRoutePattern::template("/api/company/companies/*/news-feed-policy"),
    MutationRoutePattern::template("/api/company/companies/*/projects"),
    MutationRoutePattern::template("/api/company/companies/*/projects/*"),
    MutationRoutePattern::template("/api/company/companies/*/sync/paperclip-dris"),
    MutationRoutePattern::template("/api/company/companies/*/connectors/discover"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/checks"),
    MutationRoutePattern::template("/api/company/companies/*/memory/artifacts/*/retry"),
    MutationRoutePattern::template("/api/company/companies/*/models/parity-probe"),
    MutationRoutePattern::template("/api/company/companies/*/promotion-experiments"),
    MutationRoutePattern::template("/api/company/companies/*/schema-catalog/sources"),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/check-functions"),
    MutationRoutePattern::template("/api/company/companies/*/sentinel/baseline"),
    MutationRoutePattern::template("/api/company/companies/*/tools/discover"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/deltas"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/openapi/execute"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/*/migrate-agent"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/install"),
    MutationRoutePattern::template("/api/company/companies/*/external-adapter/reconcile"),
    MutationRoutePattern::template("/api/company/companies/*/beads/correlations/reconcile"),
    MutationRoutePattern::template("/api/company/companies/*/import-paperclip-home"),
    MutationRoutePattern::template("/api/company/companies/*/routines"),
    MutationRoutePattern::template("/api/company/companies/*/squads"),
    MutationRoutePattern::template("/api/company/companies/*/squads/*/route"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/db-preview/promote"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/dashboards"),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/analytics/run",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/intelligence/business-data/quality/run",
    ),
    MutationRoutePattern::template("/api/company/companies/*/models/parity-check"),
    MutationRoutePattern::template("/api/company/companies/*/models/adopt"),
    MutationRoutePattern::template("/api/company/companies/*/snapshots"),
    MutationRoutePattern::template("/api/company/companies/*/routines/*/runs"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs"),
    MutationRoutePattern::template(
        "/api/company/companies/*/failure-classes/*/benchmark-pack/curate",
    ),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/proposals/*/replay"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/deltas/*/activate"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/deltas/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/versions/*/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/sentinel/events"),
    MutationRoutePattern::template("/api/company/companies/*"),
    MutationRoutePattern::template("/api/company/companies/*/context-repo/ensure"),
    MutationRoutePattern::template("/api/company/companies/*/context-repo/publish"),
    MutationRoutePattern::template("/api/company/companies/*/connectors/executor/sync"),
    // Direct OAuth owns its connector-authority transaction and records a
    // claim before provider I/O; the canonical account write rechecks it.
    MutationRoutePattern::template("/api/company/companies/*/connectors/oauth/*/start"),
    MutationRoutePattern::template("/api/company/companies/*/connectors/oauth/*/complete"),
    MutationRoutePattern::template("/api/company/companies/*/connectors/oauth/*/cancel"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/execution-events"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/quality-verdicts"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/export"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/business-data/sources"),
    MutationRoutePattern::template(
        "/api/company/companies/*/self-improvement/applies/*/check-effectiveness",
    ),
    MutationRoutePattern::template("/api/company/companies/*/self-improvement/proposals/generate"),
    MutationRoutePattern::template("/api/company/companies/*/promotion-experiments/*/promote"),
    MutationRoutePattern::template("/api/company/companies/*/promotion-experiments/*/rollback"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/audio"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/file"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/image"),
    MutationRoutePattern::template("/api/company/companies/*/memory/ingest/web"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/assign"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/external-adapter/claim"),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/external-adapter/progress",
    ),
    MutationRoutePattern::template(
        "/api/company/companies/*/agent-runs/*/external-adapter/complete",
    ),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/contract/evaluate"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/*/contract/violations"),
    MutationRoutePattern::template(
        "/api/company/companies/*/workflows/*/contract/violations/*/resolve",
    ),
    // Agent lifecycle: create, patch, delete, and pack hiring all authorize through handler-owned
    // transactions that take the authority lock and perform their identity checks before DML.
    MutationRoutePattern::template("/api/company/companies/*/agents"),
    MutationRoutePattern::template("/api/company/companies/*/agents/*"),
    // Malfunction flag and lift authorize through the same lifecycle transaction.
    MutationRoutePattern::template("/api/company/companies/*/agents/*/suspension"),
    MutationRoutePattern::template("/api/company/companies/*/agents/*/suspension/lift"),
    MutationRoutePattern::template("/api/company/companies/*/hire-pack"),
    MutationRoutePattern::template("/api/company/companies/*/packs"),
    // Typed command dispatch admits in its own transaction, releases the lock,
    // runs the command through the command ledger, then records the governed
    // receipt in a second transaction so the pool is never held across execution.
    MutationRoutePattern::template("/api/company/companies/*/commands/dispatch"),
    // Decision roots, events, refusal receipts, and request idempotency commit
    // with task-scope revalidation under one handler-owned authority lock.
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes"),
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/*/commands"),
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/*/recommend-with-codex"),
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/outcome-requests"),
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/*/outcomes"),
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/*/executions"),
    MutationRoutePattern::template("/api/company/companies/*/decision-episodes/*/settlements"),
    // Improvement Episode roots and canonical attribution bindings commit with
    // task-scope revalidation and their governance receipt under one lock.
    MutationRoutePattern::template("/api/company/companies/*/improvement-episodes"),
    MutationRoutePattern::template("/api/company/companies/*/improvement-episodes/*/evaluations"),
    MutationRoutePattern::template("/api/company/companies/*/improvement-episodes/*/promotions"),
    MutationRoutePattern::template("/api/company/companies/*/improvement-episodes/*/successors"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/choice-class-controls"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/choice-class-policies"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/exploration-kill"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/promotion-assessments"),
    MutationRoutePattern::template("/api/company/companies/*/flywheel/promotion-controls"),
    // hsm-self-resolving-principal-admission-zwzy, company_memory family
    // (claude-fable batch). Serialization argument: every one of these
    // handlers already ran its DML on ONE handler-opened transaction;
    // `memory_mutation_guard_tx` now takes the canonical authority lock
    // FIRST on that same transaction and then re-resolves the principal,
    // rebuilds the governance context and enforces delegation inside it —
    // the exact properties the central guard held its connection across
    // `next.run` for. All non-GET siblings under /memory are registered
    // below; every other /memory route (export.md, lineage, neighborhood,
    // export-jsonld, get/list) is GET-only and never reaches mutation
    // admission, so the single-segment wildcards capture no read route.
    MutationRoutePattern::template("/api/company/companies/*/memory"),
    MutationRoutePattern::template("/api/company/companies/*/memory/*"),
    MutationRoutePattern::template("/api/company/companies/*/human-preferences/*/events"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/human-preference-subject"),
    MutationRoutePattern::template("/api/company/companies/*/memory/*/delete"),
    MutationRoutePattern::template("/api/company/companies/*/memory/*/edges"),
    // Watched-source refresh/disable (the create route is covered by `/memory/*` above). Each
    // handler opens ONE transaction, and `memory_source_watch::authorize_mutation_tx` takes the
    // canonical SCOPE_MEMORY lock on it and revalidates the admission before the UPDATE, the
    // governed receipt and the commit run on that same transaction.
    MutationRoutePattern::template("/api/company/companies/*/memory/source-watches/*/refresh"),
    MutationRoutePattern::template("/api/company/companies/*/memory/source-watches/*/disable"),
    MutationRoutePattern::template("/api/company/companies/*/memory-edges/*"),
    MutationRoutePattern::template("/api/company/companies/*/memory-candidates/*/review"),
    MutationRoutePattern::template("/api/company/companies/*/memory-contradictions/resolve"),
    // Watched-source refresh/disable: each handler opens ONE transaction in which
    // `memory_source_watch::authorize_mutation_tx` takes the SCOPE_MEMORY authority
    // lock and revalidates the admission before the UPDATE, governed receipt, and
    // commit. Creation (`/memory/source-watches`) is already covered by `/memory/*`.
    MutationRoutePattern::template("/api/company/companies/*/memory/source-watches/*/refresh"),
    MutationRoutePattern::template("/api/company/companies/*/memory/source-watches/*/disable"),
    // Consolidation drafts run `memory_mutation_guard_tx` on the handler's
    // transaction, like every other /memory mutation above.
    MutationRoutePattern::template("/api/company/companies/*/memory-consolidation/*/draft"),
    // hsm-self-resolving-principal-admission-zwzy, validation-claim family
    // (claude-fable batch). Serialization argument: each handler opens ONE
    // transaction; `authorize_validation_tx` takes it BY VALUE, locks the
    // canonical authority FIRST, revalidates (principal, governance,
    // delegation — committing the denial receipt itself on refusal), and
    // hands the transaction back for the claim `_in_tx` core, which the
    // handler then commits. The claim table's own generation fencing and
    // row locks continue to serialize per-key claimants exactly as before;
    // the canonical lock restores the per-company ordering the central
    // guard provided. The GET listing on the same base path never reaches
    // mutation admission.
    MutationRoutePattern::template("/api/company/companies/*/validation/claims"),
    MutationRoutePattern::template("/api/company/companies/*/validation/claims/heartbeat"),
    MutationRoutePattern::template("/api/company/companies/*/validation/claims/complete"),
    MutationRoutePattern::template("/api/company/companies/*/validation/claims/fail"),
    // hsm-self-resolving-principal-admission-zwzy, lock-insertion batch
    // (claude-fable): nine routes across tool_catalog, customer_intake and
    // workspace_catalog whose handlers already revalidated on their own
    // single transaction via require_governed_principal_tx — the canonical
    // authority lock now precedes that revalidation in each handler, so the
    // central guard releases before next.run. `call_tool` is deliberately
    // NOT here: it executes catalog tools (an execution surface, not a
    // plain mutation) and needs its own serialization argument first.
    MutationRoutePattern::template("/api/company/companies/*/tool-sources"),
    MutationRoutePattern::template("/api/company/companies/*/tool-sources/*/ingest"),
    MutationRoutePattern::template("/api/company/companies/*/tools/seed-builtin"),
    MutationRoutePattern::template("/api/company/companies/*/customer-requests"),
    MutationRoutePattern::template("/api/company/companies/*/customer-requests/*/promote-task"),
    MutationRoutePattern::template("/api/company/companies/*/customer-requests/*/field-outcome"),
    MutationRoutePattern::template("/api/company/companies/*/customers"),
    MutationRoutePattern::template("/api/company/companies/*/credentials"),
    MutationRoutePattern::template("/api/company/companies/*/email/operator-queue"),
    // hsm-self-resolving-principal-admission-zwzy: plan materialization. Its
    // full revalidation (principal, governance, delegation with the admin
    // exemption) already ran inline on the handler's one transaction; it is
    // extracted verbatim into goal_graph_mutation_guard_tx with the canonical
    // lock taken first, purely so the inventory can verify it by name.
    MutationRoutePattern::template("/api/company/companies/*/plan/materialize"),
    // hsm-self-resolving-principal-admission-zwzy, D5: the context-policy
    // :id routes, expressible only as method-restricted templates — a plain
    // `/context-policies/*` would also capture the read-only POST evaluate
    // sibling. Both handlers pre-read their tenant unlocked, then take the
    // canonical lock and revalidate_mutation_admission_tx on their own
    // transaction before the FOR UPDATE re-read / delete.
    MutationRoutePattern::method_template("PUT", "/api/company/context-policies/*"),
    MutationRoutePattern::method_template("DELETE", "/api/company/context-policies/*"),
    // hsm-20f: the quality-ratchet release. `release_bound` already owns its
    // admission end to end — it opens its own transaction, calls
    // `lock_mutation_authority_tx` on SCOPE_VALIDATION, then
    // `revalidate_mutation_admission_tx`, and commits the release with the
    // admitted principal as the bound actor. It was simply never listed here,
    // so the central guard kept its connection across a handler that then asks
    // the same pool for another one *and* waits on the very lock the guard
    // holds. Under a bounded pool that is the deadlock the registry exists to
    // prevent, and the inventory reported it as such
    // ("takes the canonical authority lock but is absent from the
    // handler-owned registry"). Registering it moves serialization into the
    // handler transaction, where it is strictly tighter.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/quality-ratchet/release",
    ),
    // hsm-i8b4: both bead-correlation writes. Each used to resolve its principal
    // in one transaction, commit it, then hand the pool to a helper that took
    // another connection while the central guard still held one plus the company
    // advisory lock — the bounded-pool starvation shape. They now take the
    // authority lock, revalidate, and commit their DML in a single transaction
    // via `link_bead_to_task_tx` / `stamp_completion_tx`.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/beads/correlations"),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/beads/correlations/complete",
    ),
    // hsm-i8b4: canonical promotion, in the durable-claim shape this list's
    // contract allows. It writes a file and commits it to git between claim and
    // settle, so it cannot hold one transaction throughout; the authority lock
    // sits on the transaction that commits the claim, and the settle only closes
    // a claim this worker already proved it owns.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/memory/*/promote-to-canonical",
    ),
    // The route families below all shipped with handler-owned admission already
    // written — each opens its own transaction, takes `lock_mutation_authority_tx`
    // on it, revalidates the admission on it, and commits its DML there — but
    // were never added to this list. That combination is not a weakening, it is a
    // SELF-DEADLOCK: the central guard still held the same company advisory lock
    // in its own transaction across `next.run`, so the handler's request for it
    // could only be granted after the handler returned. Registering them is what
    // makes the admission these handlers already perform reachable.
    //
    // Adaptation adoption verbs: one SCOPE_VALIDATION transaction apiece, locked
    // and revalidated before the adoption row and its receipt.
    MutationRoutePattern::template("/api/company/companies/*/dsh-adaptations/*/prepare"),
    MutationRoutePattern::template("/api/company/companies/*/dsh-adaptations/*/validate"),
    MutationRoutePattern::template("/api/company/companies/*/dsh-adaptations/*/promote"),
    MutationRoutePattern::template("/api/company/companies/*/dsh-adaptations/*/disable"),
    // Extension lifecycle transitions lock SCOPE_POLICY, revalidate through
    // `require_governed_principal_tx`, and take the target version `FOR UPDATE`
    // under the generation-epoch fence in that same transaction.
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/lifecycle"),
    // The presence gateway: inbound locks and revalidates SCOPE_TASKS, the outbox
    // verbs SCOPE_TOOLS, each with its idempotency key, state transition and
    // receipt on that one transaction.
    MutationRoutePattern::template("/api/company/companies/*/gateway/inbound"),
    MutationRoutePattern::template("/api/company/companies/*/gateway/outbox"),
    MutationRoutePattern::template("/api/company/companies/*/gateway/outbox/*/claim"),
    MutationRoutePattern::template("/api/company/companies/*/gateway/outbox/*/complete"),
    // Operator notice targets: each handler locks and revalidates
    // SCOPE_CONNECTORS, checks a human owner/admin, and writes the row and its
    // receipt on that one transaction.
    MutationRoutePattern::template("/api/company/companies/*/operator-notice-targets"),
    MutationRoutePattern::template("/api/company/companies/*/operator-notice-targets/*/revoke"),
    // Host model handoff binds a run to a host-provided model under the canonical
    // SCOPE_TASKS lock and revalidation before recording the binding.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/host-model-binding"),
    // The denied-native-action doorbell decision: SCOPE_TASKS lock and
    // revalidation, then the immutable decision receipt, in one transaction.
    MutationRoutePattern::template("/api/company/companies/*/native-action-approvals/*/decision"),
    // The tool-call approval decision: SCOPE_TOOLS lock and revalidation, then
    // the decision and its governed receipt, in one transaction.
    MutationRoutePattern::template("/api/company/companies/*/tool-call-approvals/decision"),
    // An executor elicitation response: the human-approval lock and
    // revalidation, the run row lock, a one-shot dispatch claim and its receipt
    // commit before the executor call; settlement appends a second receipt.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/interactions/*/respond"),
    // Resilience policy approvals are owner-only and revalidate the human
    // membership on the same policy transaction as the decision receipt.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/approval-requests/*/decision",
    ),
    // An external service's request for one exact effect: SCOPE_TOOLS lock and
    // revalidation, then grant consumption or a pending request, one
    // transaction. The decision stays on the route above.
    MutationRoutePattern::template("/api/company/companies/*/external-effect-approvals"),
    // External records upsert: SCOPE_TASKS lock and revalidation, then the DML
    // and its governed receipt, one transaction.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/external-records/*/*"),
    // Process definitions and instances: SCOPE_TASKS lock and revalidation
    // with their DML and receipts in one transaction.
    MutationRoutePattern::template("/api/company/companies/*/process-definitions"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/process-instances"),
    MutationRoutePattern::template("/api/company/companies/*/process-instances/*/cancel"),
    // The provider-neutral runtime_event.v2 append: SCOPE_TASKS lock and
    // revalidation ahead of the validated envelope insert.
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/execution-events/v2"),
    // CCIR condition changes and escalation ingestion both own the policy
    // transaction that authenticates the principal, takes the canonical lock,
    // and records any resulting halt receipts before commit.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/ccir/*"),
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/ccir/ingest"),
    // Navigator plan/preview/approval/execute/verify all share `admit_tx`,
    // which takes SCOPE_TASKS and revalidates the admitted principal on the
    // handler-owned transaction before each lifecycle receipt or task write.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/navigator/actions/plan",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/navigator/actions/*/preview",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/navigator/actions/*/approve",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/navigator/actions/*/execute",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/navigator/actions/*/verify",
    ),
    // Email management configuration owns the connector-scope transaction
    // from canonical lock through policy DML and its governance receipt.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/email/management/*"),
    // Task context/evidence packets resolve the tenant from the task row, then
    // keep the task mutation guard and packet receipt on one transaction.
    MutationRoutePattern::method_template("POST", "/api/company/tasks/*/context-packets"),
    MutationRoutePattern::method_template("POST", "/api/company/tasks/*/evidence-packets"),
    // Registered MCP connector trust, authentication, and connection each
    // re-take the connector authority lock around their durable state change;
    // connect deliberately does this in both preflight and post-network phases.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/connectors/registry/*/trust",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/connectors/registry/*/authenticate",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/connectors/registry/*/connect",
    ),
    // Risk posture transitions are SCOPE_POLICY mutations, locked and
    // receipted by the handler before commit.
    MutationRoutePattern::method_template("PUT", "/api/company/companies/*/risk-posture"),
    // Execution-state admission owns a short SCOPE_TASKS transaction before
    // the state-first prepare/settle transition opens its own runtime work.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/runs/*/execution-state/prepare",
    ),
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/runs/*/execution-state/settle",
    ),
];

/// Deliberately a separate match kind from [`MutationScopeRule`]. Scope rules are intentionally
/// broad so no route escapes a scope; this registry must be narrow, because a pattern that is too
/// wide silently removes the guard from a handler that never took over the responsibility.
#[derive(Clone, Copy)]
enum HandlerOwnedRouteMatch {
    Exact,
    /// Segment-wise route template where `*` matches exactly one path segment. Preferred over a
    /// suffix or substring, both of which silently capture unrelated handlers: five different
    /// routes end in `/rollback`, and only one of them owns its admission.
    Template,
}

#[derive(Clone, Copy)]
struct MutationRoutePattern {
    route_match: HandlerOwnedRouteMatch,
    pattern: &'static str,
    /// `None` applies to every method. `Some("PUT")` restricts the entry to
    /// one method, so `:id` routes can register handler-owned without also
    /// capturing a read-only same-shape sibling served under a different
    /// method (the context-policies evaluate/update collision).
    method: Option<&'static str>,
}

impl MutationRoutePattern {
    const fn exact(pattern: &'static str) -> Self {
        Self {
            route_match: HandlerOwnedRouteMatch::Exact,
            pattern,
            method: None,
        }
    }

    const fn template(pattern: &'static str) -> Self {
        Self {
            route_match: HandlerOwnedRouteMatch::Template,
            pattern,
            method: None,
        }
    }

    /// A template entry that applies to exactly one HTTP method.
    const fn method_template(method: &'static str, pattern: &'static str) -> Self {
        Self {
            route_match: HandlerOwnedRouteMatch::Template,
            pattern,
            method: Some(method),
        }
    }

    fn matches(self, method: &str, path: &str) -> bool {
        if let Some(want) = self.method {
            if !want.eq_ignore_ascii_case(method) {
                return false;
            }
        }
        match self.route_match {
            HandlerOwnedRouteMatch::Exact => path == self.pattern,
            HandlerOwnedRouteMatch::Template => {
                let mut expected = self.pattern.split('/');
                let mut actual = path.split('/');
                loop {
                    match (expected.next(), actual.next()) {
                        (None, None) => return true,
                        (Some(want), Some(got)) => {
                            // `*` stands for one concrete segment, so it must not match an empty
                            // one and cannot span a `/`.
                            if want == "*" {
                                if got.is_empty() {
                                    return false;
                                }
                            } else if want != got {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
            }
        }
    }
}

pub(crate) fn handler_owns_admission(method: &str, path: &str) -> bool {
    HANDLER_OWNED_ADMISSION_ROUTES
        .iter()
        .copied()
        .any(|rule| rule.matches(method, path))
}

/// Route families whose central guard releases its connection before `next.run` even though the
/// handler never takes the authority lock, because the route performs no database mutation for
/// that lock to serialize.
///
/// Holding the guard across such a handler buys nothing and costs the deadlock this migration
/// exists to remove: the guard keeps one pooled connection and the company advisory lock while
/// the handler asks the same bounded pool for another.
///
/// Membership is not a judgement call. Every route here must carry the `read_only_operation` or
/// `external_effect_no_db_mutation` classification, whose premise the mutation-auth inventory
/// already enforces by failing closed the moment the handler contains DML; the inventory also
/// checks that each pattern below resolves to a route holding one of those two classifications.
/// A route that starts writing therefore breaks the gate before it can silently lose
/// serialization.
const NON_MUTATING_ADMISSION_ROUTES: &[MutationRoutePattern] = &[
    MutationRoutePattern::exact("/api/company/connectors/openapi/import"),
    MutationRoutePattern::exact("/api/company/external-adapter/diagnose"),
    MutationRoutePattern::template("/api/company/companies/*/admission-control/policy/preview"),
    MutationRoutePattern::template("/api/company/companies/*/intelligence/db-preview"),
    MutationRoutePattern::template("/api/company/companies/*/gepa/optimize"),
    MutationRoutePattern::template("/api/company/companies/*/optimizers/*/optimize"),
    MutationRoutePattern::template("/api/company/companies/*/company-skills/recommend"),
    MutationRoutePattern::template("/api/company/companies/*/runtime/v1/chat/completions"),
    MutationRoutePattern::template("/api/company/companies/*/policies/evaluate"),
    // hsm-self-resolving-principal-admission-zwzy: pure reads behind a POST.
    // Both carry the read_only_operation classification the inventory enforces
    // (any DML appearing in these handlers fails the gate closed).
    MutationRoutePattern::exact("/api/company/hitl/should-pause"),
    MutationRoutePattern::exact("/api/company/context-policies/evaluate"),
    MutationRoutePattern::template("/api/company/companies/*/models/test"),
    MutationRoutePattern::template("/api/company/companies/*/sentinel/do-not-revert-check"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/route"),
    MutationRoutePattern::template("/api/company/companies/*/trace-router/activate"),
    MutationRoutePattern::template("/api/company/companies/*/skills/proposals/promote"),
    MutationRoutePattern::template("/api/company/companies/*/workflows/preview"),
    MutationRoutePattern::template("/api/company/companies/*/workflow-definitions/validate"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/rewind-points"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/colgrep"),
    MutationRoutePattern::template("/api/company/companies/*/workspace/document-parse"),
    MutationRoutePattern::template("/api/company/companies/*/schema-catalog/query"),
    // A bounded PPL read over the disposable OpenSearch span projection. The
    // handler writes no Company OS row and only awaits one capped outbound
    // request, so it carries `external_effect_no_db_mutation`; holding the
    // company lock across that network round-trip would starve the pool.
    MutationRoutePattern::template("/api/company/companies/*/traces/query"),
    // zwzy: web.run resolves the principal through the read-only transaction
    // variant, loads the policy, and performs only the external provider call
    // for this POST. The egress-policy POST remains handler-owned below.
    MutationRoutePattern::method_template("POST", "/api/company/companies/*/web-run"),
    // zwzy D1: the Beads executor liveness ping. It authenticates the executor
    // credential and then updates PROCESS-LOCAL supervisor state — no SQL at
    // all. Releasing early is not just permissible here, it is required for
    // throughput: the executor heartbeats every two seconds, so holding the
    // company authority lock across it would serialize every mutation in the
    // company behind a liveness ping.
    MutationRoutePattern::template("/api/company/companies/*/beads/outbox/heartbeat"),
    // Two more POSTs that only compute. Canonical Company Skill validation takes no
    // State at all and never reaches the database; extension negotiation reads the
    // registered manifest and matches it against the requested capabilities. Both
    // carry `read_only_operation`, so any DML appearing in either fails the gate.
    MutationRoutePattern::template("/api/company/companies/*/company-skills/validate"),
    MutationRoutePattern::template("/api/company/companies/*/extensions/*/negotiate"),
    // The seven below are not classified as non-mutating, so each declares an explicit
    // `guard_release` argument in the classification document for why the central lock serializes
    // nothing it does. The inventory pins every one of those arguments to a string in the
    // handler body.
    MutationRoutePattern::exact("/api/company/onboarding/contracts/validate"),
    MutationRoutePattern::exact("/api/company/onboarding/draft"),
    // The tenant extension lifecycle transport issues no SQL of its own; every
    // durable write belongs to the governed extension host it dispatches to, and
    // holding the company lock across an extension invocation is the same
    // pool-starvation shape as the RLM bridge below.
    MutationRoutePattern::template("/api/company/companies/*/extensions/lifecycle"),
    // The application transport uses the same database-bound capability host.
    // Its state CAS and receipt commit together under token revalidation;
    // retaining the central connection would starve that host on a bounded pool.
    MutationRoutePattern::method_template(
        "POST",
        "/api/company/companies/*/extensions/applications",
    ),
    // The operator canary's only durable effects are append-only: one receipt per
    // canary and a monotonic heartbeat stamp, neither a read-modify-write the
    // company lock orders.
    MutationRoutePattern::template("/api/company/companies/*/operator/canary"),
    // The Passport import-review verbs are pre-company session writes, but unlike
    // their siblings this path shape is NOT in `specialized_or_bootstrap_mutation`,
    // so the guard does open a transaction for them and would hold it across the
    // handler. There is no tenant object for that company lock to order here — the
    // session row is fenced by its own optimistic version in the same transaction
    // as its hash-chained receipt — so release it and let the version fence do the
    // ordering, exactly as `/api/company/onboarding/draft` above does.
    MutationRoutePattern::template("/api/company/passports/*/import-review"),
    MutationRoutePattern::template("/api/company/companies/*/tasks/*/rlm-tools/tools/call"),
    MutationRoutePattern::template("/api/company/companies/*/agent-runs/*/rewind-points/*/restore"),
];

fn route_performs_no_mutation(method: &str, path: &str) -> bool {
    NON_MUTATING_ADMISSION_ROUTES
        .iter()
        .copied()
        .any(|rule| rule.matches(method, path))
}

/// Canonical transaction-local authority lock for handler-owned mutation transactions.
///
/// Takes the company lock first and only then the global lock, which is the same order the
/// central guard uses. A single order across both paths is what keeps a handler-owned
/// transaction and a still-guarded one from deadlocking against each other during the migration.
pub(crate) async fn lock_mutation_authority_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    scope: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    lock_mutation_authority_unchecked_tx(tx, company_id, scope).await?;
    reject_mutation_if_safe_mode_tx(tx, company_id).await
}

/// Acquire the canonical authority lock without applying the global safe-mode
/// overlay. Only the safe-mode state transition itself may use this path; all
/// ordinary mutation owners must call [`lock_mutation_authority_tx`].
pub(crate) async fn lock_mutation_authority_unchecked_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    scope: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    // Timed because lock wait is the leading indicator for the bounded-pool
    // starvation this codebase has hit before: the pool looks healthy and the
    // queries look fast right up until requests serialise behind this call.
    let company_lock_started = std::time::Instant::now();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("mutation authority lock", error))?;
    crate::control_loop_metrics::record(|m| {
        m.observe_lock_wait(
            crate::control_loop_metrics::LockKind::CompanyAuthority,
            company_lock_started.elapsed().as_secs_f64(),
        )
    });
    if scope == super::work_package_governance::SCOPE_ANY {
        // Separate series: the global lock serialises every company against
        // every other, so contention here means something very different from
        // contention on one company's own lock.
        let global_lock_started = std::time::Instant::now();
        sqlx::query("SELECT pg_advisory_xact_lock(-7046029254386353131)")
            .execute(&mut **tx)
            .await
            .map_err(|error| db_err("global mutation authority lock", error))?;
        crate::control_loop_metrics::record(|m| {
            m.observe_lock_wait(
                crate::control_loop_metrics::LockKind::GlobalBootstrap,
                global_lock_started.elapsed().as_secs_f64(),
            )
        });
    }
    Ok(())
}

async fn reject_mutation_if_safe_mode_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("global safe mode tenant context", error))?;
    let control: Option<(i64, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT safe_mode_generation,last_receipt_id
           FROM company_runtime_controls
           WHERE company_id=$1 AND safe_mode=true"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("global safe mode admission", error))?;
    let Some((generation, receipt_id)) = control else {
        return Ok(());
    };
    Err((
        StatusCode::LOCKED,
        Json(json!({
            "error": "company_global_safe_mode",
            "message": "Company safe mode is active; mutations are disabled",
            "company_id": company_id,
            "generation": generation,
            "receipt_id": receipt_id,
            "effect": "deny_mutations",
        })),
    ))
}

fn explicit_company_id(path: &str) -> Result<Option<Uuid>, (StatusCode, Json<Value>)> {
    let raw = path
        .strip_prefix("/api/company/companies/")
        .or_else(|| path.strip_prefix("/api/company/scenarios/"));
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.split('/').next().unwrap_or_default();
    Uuid::parse_str(raw).map(Some).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid company id in mutation path" })),
        )
    })
}

async fn admit_company_mutation_guard(
    state: &ConsoleState,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<
    Option<(
        VerifiedMutationAdmission,
        sqlx::Transaction<'static, sqlx::Postgres>,
    )>,
    (StatusCode, Json<Value>),
> {
    if !is_company_mutation(method, path) || specialized_or_bootstrap_mutation(path) {
        return Ok(None);
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "principal token required for Company OS mutation" })),
            )
        })?;
    let token_hash = super::work_package_governance::hash_principal_token(token);
    let scope = mutation_scope(path);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    if scope == super::work_package_governance::SCOPE_ANY {
        if let Some(actor) = verified_platform_principal(headers) {
            let company_id = headers
                .get(PRINCIPAL_COMPANY_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({"error":"platform mutations require an audit company binding"}),
                        ),
                    )
                })?;
            let company_id = Uuid::parse_str(company_id).map_err(|_| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"invalid platform audit company binding"})),
                )
            })?;
            let company_exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
                    .bind(company_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|error| db_err("platform mutation admission", error))?;
            if !company_exists {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"platform audit company not found"})),
                ));
            }
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))",
            )
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("platform mutation admission", error))?;
            sqlx::query("SELECT pg_advisory_xact_lock(-7046029254386353131)")
                .execute(&mut *tx)
                .await
                .map_err(|error| db_err("global mutation admission", error))?;
            return Ok(Some((
                VerifiedMutationAdmission {
                    company_id,
                    actor,
                    platform_authority: true,
                },
                tx,
            )));
        }
    }
    let candidates = sqlx::query(
        r#"SELECT company_id,token_id,principal
             FROM company_find_active_principal_token($1)"#,
    )
    .bind(token_hash)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("mutation admission", error))?;
    if candidates.len() != 1 {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({ "error": "invalid, expired, revoked, inactive, or ambiguous principal token" }),
            ),
        ));
    }
    let company_id = candidates[0].get::<Uuid, _>("company_id");
    let principal_token_id = candidates[0].get::<Uuid, _>("token_id");
    let actor = candidates[0].get::<String, _>("principal");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 7046029254386353131))")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    if scope == super::work_package_governance::SCOPE_ANY {
        sqlx::query("SELECT pg_advisory_xact_lock(-7046029254386353131)")
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("global mutation admission", error))?;
    }
    if !path.ends_with("/capability-home/safe-mode") {
        reject_mutation_if_safe_mode_tx(&mut tx, company_id).await?;
    }
    if explicit_company_id(path)?.is_some_and(|path_company| path_company != company_id) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "principal token is bound to a different company" })),
        ));
    }
    if let Some(binding) = headers
        .get(PRINCIPAL_COMPANY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let binding = Uuid::parse_str(binding).map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid principal company binding header" })),
            )
        })?;
        if binding != company_id {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "principal company binding does not match the token" })),
            ));
        }
    }

    let Some((verified_id, verified_actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(
            &mut tx, company_id, token,
        )
        .await
        .map_err(|error| db_err("mutation admission", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "principal token became invalid during admission" })),
        ));
    };
    if verified_id != principal_token_id || verified_actor != actor {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "principal token identity changed during admission" })),
        ));
    }
    // A viewer (board member, investor, auditor) reads; it never mutates.
    // Enforced here, once, rather than by each resolver remembering to leave
    // `viewer` out of its role list. Membership self-service (invitations,
    // devices, CLI sessions) keeps its own role checks.
    let human_role = principal_token_human_role_tx(&mut tx, principal_token_id)
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    if !mutation_path_is_membership_self_service(path) && human_role.as_deref() == Some("viewer") {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "a viewer membership is read-only and cannot change company state",
                "code": "viewer_read_only",
            })),
        ));
    }
    if scope == HUMAN_APPROVAL_SCOPE {
        let governance = human_approval_governance(principal_token_id, &actor);
        let authority = super::tool_call_approvals::active_human_decider_authority_tx(
            &mut tx,
            company_id,
            &actor,
            &governance,
        )
        .await
        .map_err(|error| db_err("human approval mutation admission", error))?;
        let refusal = match &authority {
            None => Some(super::tool_call_approvals::human_membership_required()),
            Some(authority)
                if !member_may_decide(path)
                    && !super::agent_oversight::role_is_owner_or_admin(&authority.role) =>
            {
                Some((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "an owner or admin human membership is required for this decision",
                        "code": "approval_owner_or_admin_required",
                        "reason_code": "approval_owner_or_admin_required",
                    })),
                ))
            }
            Some(_) => None,
        };
        if let Some(refusal) = refusal {
            drop(tx);
            super::http_worker::record_governance_refusal(
                state,
                company_id,
                &actor,
                "human_approval_admission_refused",
                "http_route",
                path.to_string(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
        return Ok(Some((
            VerifiedMutationAdmission {
                company_id,
                actor,
                platform_authority: false,
            },
            tx,
        )));
    }
    // A person changes company state from the Console as an owner or admin.
    // Members are refused here rather than left to the delegation gate below:
    // delegations name agents, and a member's Console session must not become
    // an unscoped bearer when a company turns enforcement off.
    if let Some(role) = human_role.as_deref() {
        if !mutation_path_is_membership_self_service(path)
            && !super::agent_oversight::role_is_owner_or_admin(role)
        {
            let refusal = (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "an owner or admin membership is required to change company state",
                    "code": "human_owner_or_admin_required",
                })),
            );
            drop(tx);
            super::http_worker::record_governance_refusal(
                state,
                company_id,
                &actor,
                "company_mutation_refused",
                "http_route",
                path.to_string(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
    }
    let governance = super::work_package_governance::governance_context_preflight_tx(
        &mut tx,
        company_id,
        &actor,
        scope,
        Some(&json!({
            "auth_mode": "principal_token",
            "principal_token_id": principal_token_id,
            "authenticated_principal": actor,
        })),
    )
    .await
    .map_err(|error| db_err("mutation admission", error))?;
    let is_owner_or_admin =
        principal_holds_owner_authority_tx(&mut tx, company_id, principal_token_id, &actor)
            .await
            .map_err(|error| db_err("mutation admission", error))?;
    let delegated = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("delegated");
    if scope == super::work_package_governance::SCOPE_ANY {
        match company_root_erasure_admission(method, path, company_id, is_owner_or_admin) {
            CompanyRootErasure::Admitted => {}
            CompanyRootErasure::OwnerOrAdminRequired => {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "only an owner or admin of this company can delete it",
                        "code": "owner_or_admin_required",
                    })),
                ));
            }
            CompanyRootErasure::OtherScopeAnyMutation => {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(
                        json!({"error":"configured platform authority required for global mutation"}),
                    ),
                ));
            }
        }
    }
    if super::work_package_governance::delegation_enforced_tx(&mut tx, company_id)
        .await
        .map_err(|error| db_err("mutation admission", error))?
        && !delegated
        && !is_owner_or_admin
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!("delegation required for {scope}"),
                "code": "delegation_required",
                "scope": scope,
                "actor": actor,
            })),
        ));
    }
    Ok(Some((
        VerifiedMutationAdmission {
            company_id,
            actor,
            platform_authority: false,
        },
        tx,
    )))
}

#[cfg(test)]
async fn admit_company_mutation(
    state: &ConsoleState,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<Option<VerifiedMutationAdmission>, (StatusCode, Json<Value>)> {
    let Some((admission, guard)) =
        admit_company_mutation_guard(state, headers, method, path).await?
    else {
        return Ok(None);
    };
    guard
        .commit()
        .await
        .map_err(|error| db_err("mutation admission", error))?;
    Ok(Some(admission))
}

#[cfg(feature = "self-improvement")]
async fn record_learning_admission_refusal(
    state: &ConsoleState,
    path: &str,
    status: StatusCode,
    body: &Value,
) {
    super::decision_curation::record_admission_refusal(state, path, status, body).await;
    super::training_datasets::record_admission_refusal(state, path, status, body).await;
    super::model_releases::record_admission_refusal(state, path, status, body).await;
}

pub(crate) async fn require_company_mutation_admission(
    State(state): State<ConsoleState>,
    mut request: Request,
    next: Next,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let bound = super::run_capability_actions::validate_bound_mcp_request(
        &state,
        request.headers(),
        request.method(),
        request.uri().path(),
    )
    .await;
    match bound {
        Ok(Some(context)) => {
            request.extensions_mut().insert(context);
        }
        Ok(None) => {}
        Err(refusal) => {
            super::run_capability_actions::record_bound_mcp_refusal(
                &state,
                request.headers(),
                request.method(),
                request.uri().path(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
    }
    if is_company_mutation(request.method(), request.uri().path()) {
        if let Err(status) = require_company_api_transport(request.headers(), request.uri().path())
        {
            let body = json!({ "error": "valid Company OS transport bearer required" });
            #[cfg(feature = "self-improvement")]
            record_learning_admission_refusal(&state, request.uri().path(), status, &body).await;
            super::governed_analytics::record_admission_refusal(
                &state,
                request.uri().path(),
                status,
                &body,
            )
            .await;
            return Err((status, Json(body)));
        }
    }
    if super::run_capability_actions::run_capability_transport_authorized(
        request.headers(),
        request.uri().path(),
    ) {
        return Ok(next.run(request).await);
    }
    let guarded_admission = match admit_company_mutation_guard(
        &state,
        request.headers(),
        request.method(),
        request.uri().path(),
    )
    .await
    {
        Ok(admission) => admission,
        Err(refusal) => {
            #[cfg(feature = "self-improvement")]
            record_learning_admission_refusal(
                &state,
                request.uri().path(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            super::governed_analytics::record_admission_refusal(
                &state,
                request.uri().path(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
    };
    let mut guard = None;
    if let Some((admission, mut admission_guard)) = guarded_admission {
        // A suspended model-driven principal takes no company action; humans
        // are never suspended, so an owner can always restore oversight.
        if !admission.platform_authority {
            let suspension = super::agent_oversight::principal_suspension_tx(
                &mut admission_guard,
                admission.company_id,
                &admission.actor,
            )
            .await
            .map_err(|error| db_err("mutation admission oversight", error))?;
            if let Some(suspension) = suspension {
                let refusal = suspension.refusal();
                drop(admission_guard);
                super::http_worker::record_governance_refusal(
                    &state,
                    admission.company_id,
                    &admission.actor,
                    "company_mutation_refused",
                    "http_route",
                    request.uri().path().to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
                return Err(refusal);
            }
        }
        let path = request.uri().path();
        // Two independent reasons to hand the connection back before the handler runs, and the
        // serialization argument differs: a handler-owned route re-takes the authority lock in
        // its own transaction, so serialization moves and tightens; a non-mutating route has no
        // mutation for the lock to serialize in the first place.
        let method = request.method().as_str();
        let releases_early =
            handler_owns_admission(method, path) || route_performs_no_mutation(method, path);
        request.extensions_mut().insert(admission);
        if releases_early {
            // Release the admission connection before the handler runs. Holding it only starves
            // the pool of the connection that handler needs.
            admission_guard
                .commit()
                .await
                .map_err(|error| db_err("mutation admission release", error))?;
        } else {
            guard = Some(admission_guard);
        }
    }
    let response = next.run(request).await;
    if let Some(admission_guard) = guard {
        admission_guard
            .commit()
            .await
            .map_err(|error| db_err("mutation admission guard", error))?;
    }
    Ok(response)
}

fn hash_idem_payload(v: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(v.to_string().as_bytes());
    format!("{:x}", hasher.finalize())
}

pub(crate) async fn register_idempotency_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    scope: &str,
    idempotency_key: &str,
    payload: &Value,
) -> Result<bool, sqlx::Error> {
    let request_hash = hash_idem_payload(payload);
    let inserted = sqlx::query_scalar::<_, bool>(
        r#"INSERT INTO request_idempotency (company_id, scope, idempotency_key, request_hash)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (company_id, scope, idempotency_key) DO NOTHING
           RETURNING true"#,
    )
    .bind(company_id)
    .bind(scope)
    .bind(idempotency_key)
    .bind(request_hash)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(inserted.is_some())
}

fn optional_worker_enabled(key: &str) -> bool {
    let enabled = |name: &str| {
        !matches!(
            std::env::var(name)
                .unwrap_or_else(|_| "1".to_string())
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "0" | "false" | "no" | "off"
        )
    };
    enabled("HSM_OPTIONAL_BACKGROUND_WORKERS") && enabled(key)
}

pub fn start_automation_worker(state: ConsoleState) -> Option<tokio::task::JoinHandle<()>> {
    if !optional_worker_enabled("HSM_AUTOMATION_WORKER") {
        tracing::info!(target: "hsm_company_automation", "automation worker disabled by configuration");
        return None;
    }
    let Some(pool) = state.company_db.clone() else {
        tracing::warn!(
            target: "hsm_company_automation",
            "automation worker not started because Company OS database is disabled"
        );
        return None;
    };
    Some(super::worker_supervisor::spawn_supervised_loop(
        "company-automation",
        move || {
            let pool = pool.clone();
            let state = state.clone();
            async move {
                loop {
                    match automation_tick(&pool, &state).await {
                        Ok(()) => super::worker_supervisor::heartbeat("company-automation"),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "company-automation",
                                "automation_tick_failed",
                            );
                            tracing::warn!(target: "hsm_company_automation", "automation tick failed: {error}");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                }
            }
        },
    ))
}

/// Independently supervise expired native-run reclaim. Keeping this outside
/// the broad automation tick prevents an unrelated automation failure from
/// delaying crash recovery and gives operators a distinct health signal.
async fn native_worker_reclaim_schema_ready(pool: &PgPool) -> Result<bool, sqlx::Error> {
    // Keep this probe against information_schema only. In particular, do not
    // mention the migration-owned columns in a query until we have established
    // that they exist: this path is intentionally used with auto-migration off
    // during read-only/recovery launches.
    let ready: bool = sqlx::query_scalar(
        r#"SELECT COUNT(*) = 6
           FROM information_schema.columns
           WHERE table_schema='public'
             AND table_name IN ('agent_runs_stored','agent_runs')
             AND column_name IN ('cancel_requested_at','cancel_requested_by','reclaim_refusals')"#,
    )
    .fetch_one(pool)
    .await?;
    Ok(ready)
}

pub async fn start_native_worker_reclaimer(
    state: ConsoleState,
) -> Option<tokio::task::JoinHandle<()>> {
    if !optional_worker_enabled("HSM_NATIVE_WORKER_RECLAIMER") {
        tracing::info!(target: "hsm_company_automation", "native worker reclaimer disabled by configuration");
        return None;
    }
    let Some(pool) = state.company_db.clone() else {
        tracing::warn!(
            target: "hsm_company_automation",
            "native worker reclaimer not started because Company OS database is disabled"
        );
        return None;
    };
    match native_worker_reclaim_schema_ready(&pool).await {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!(
                target: "hsm_company_automation",
                migration = "20260901020000__agent_runs_durable_cancel_and_reclaim_dead_letter.sql",
                "native worker reclaimer not started: durable cancel/reclaim schema is unavailable; apply the migration before enabling this worker or set HSM_NATIVE_WORKER_RECLAIMER=0"
            );
            return None;
        }
        Err(error) => {
            tracing::warn!(
                target: "hsm_company_automation",
                %error,
                "native worker reclaimer not started: could not verify the durable cancel/reclaim schema"
            );
            return None;
        }
    }
    Some(super::worker_supervisor::spawn_supervised_loop(
        "native-worker-reclaimer",
        move || {
            let pool = pool.clone();
            let state = state.clone();
            async move {
                loop {
                    match reclaim_expired_native_worker_runs(&pool, &state).await {
                        Ok(_) => super::worker_supervisor::heartbeat("native-worker-reclaimer"),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "native-worker-reclaimer",
                                "native_worker_reclaim_tick_failed",
                            );
                            tracing::warn!(target: "hsm_company_automation", "native worker reclaim tick failed: {error}");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                }
            }
        },
    ))
}

/// Recover browser/provider resources left cleanup-pending by a process exit.
/// This is a core supervised lease loop rather than an optional feature toggle:
/// any unavailable schema is surfaced and retried after the migration lands.
pub async fn start_worker_environment_lease_reconciler(
    state: ConsoleState,
) -> Option<tokio::task::JoinHandle<()>> {
    let Some(pool) = state.company_db.clone() else {
        tracing::warn!(
            target: "hsm_company_automation",
            "worker environment lease reconciler not started because Company OS database is disabled"
        );
        return None;
    };
    Some(super::worker_supervisor::spawn_supervised_loop(
        "worker-environment-lease-reconciler",
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    let tick = async {
                        let company_ids: Vec<Uuid> =
                            sqlx::query_scalar("SELECT id FROM companies ORDER BY id")
                                .fetch_all(&pool)
                                .await
                                .map_err(|error| error.to_string())?;
                        for company_id in company_ids {
                            super::worker_environment_lease::reconcile_pending_for_company(
                                &pool, company_id, 20,
                            )
                            .await?;
                        }
                        Ok::<(), String>(())
                    }
                    .await;
                    match tick {
                        Ok(()) => super::worker_supervisor::heartbeat(
                            "worker-environment-lease-reconciler",
                        ),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "worker-environment-lease-reconciler",
                                "worker_environment_cleanup_tick_failed",
                            );
                            tracing::warn!(target: "hsm_company_automation", %error, "worker environment lease cleanup tick failed");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                }
            }
        },
    ))
}

/// Spawn a background task that proactively refreshes OAuth tokens expiring within 10 minutes.
///
/// Runs every 2 minutes. On refresh failure it marks the account `token_refresh_status =
/// 'needs_reconsent'` so the UI can surface a re-auth banner rather than silently failing at
/// next tool call.
pub fn start_oauth_refresh_worker(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !optional_worker_enabled("HSM_OAUTH_REFRESH_WORKER") {
        tracing::info!(target: "hsm_oauth_refresh", "OAuth refresh worker disabled by configuration");
        return None;
    }
    Some(tokio::spawn(async move {
        loop {
            if let Err(e) = oauth_refresh_tick(&pool).await {
                tracing::warn!(target: "hsm_oauth_refresh", "oauth refresh tick failed: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        }
    }))
}

async fn oauth_refresh_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    // Find accounts whose token expires within 10 minutes and have a refresh_token.
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM connector_accounts
           WHERE refresh_token IS NOT NULL
             AND token_expires_at IS NOT NULL
             AND token_expires_at < now() + interval '10 minutes'
             AND token_refresh_status NOT IN ('needs_reconsent', 'refreshing')
           LIMIT 50"#,
    )
    .fetch_all(pool)
    .await?;

    for account_id in ids {
        // Delegate all locking, refresh logic, and error handling to credential_service.
        match crate::company_os::credential_service::force_refresh(pool, account_id).await {
            Ok(()) => tracing::info!(
                target: "hsm_oauth_refresh",
                %account_id,
                "token refreshed"
            ),
            Err(e) => tracing::warn!(
                target: "hsm_oauth_refresh",
                %account_id,
                error = %e,
                "token refresh failed"
            ),
        }
    }
    Ok(())
}

/// Record approaching delegation expiries on every supervised automation tick.
///
/// The SQL routine owns the tenant assertion, authority lock, expiry sweep,
/// append-only alert projection, and idempotent governance receipt.  Keeping
/// the loop here means a failed alert pass is visible through the existing
/// `company-automation` supervisor instead of disappearing in an API-only
/// delegation path.
async fn delegation_expiry_alert_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let company_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut first_error = None;
    for company_id in company_ids {
        let result = async {
            let mut tx =
                company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
            let _: i64 = sqlx::query_scalar("SELECT company_delegation_expiry_alert_sweep($1)")
                .bind(company_id)
                .fetch_one(&mut *tx)
                .await?;
            tx.commit().await
        }
        .await;
        if let Err(error) = result {
            // A broken tenant must not prevent the remaining companies from
            // receiving their warning pass. Preserve the first error so the
            // supervised worker still reports a degraded tick after the scan.
            tracing::warn!(
                target: "hsm_company_automation",
                %company_id,
                %error,
                "delegation expiry alert sweep failed for company"
            );
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Fire-and-forget task event log with monotonic `seq` (google/ax-style catch-up).
pub(crate) async fn emit_task_event(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) {
    execution_log::append_fire_and_forget(pool, task_id, company_id, event_type, actor, payload)
        .await;
}

/// Compute and store goal-coverage KPI for all companies (run hourly, time-gated in tick).
async fn compute_goal_coverage(pool: &PgPool) -> Result<(), sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies")
        .fetch_all(pool)
        .await?;

    for cid in companies {
        let result = sqlx::query_as::<_, (i64, i64)>(
            r#"SELECT COUNT(*)::bigint,
                      COUNT(*) FILTER (WHERE primary_goal_id IS NOT NULL)::bigint
               FROM tasks WHERE company_id=$1
                 AND created_at > now() - interval '7 days'"#,
        )
        .bind(cid)
        .fetch_one(pool)
        .await;

        let (total, with_goal) = match result {
            Ok(counts) => counts,
            Err(error) => {
                tracing::warn!(
                    target: "hsm_company_kpi",
                    company_id = %cid,
                    %error,
                    "goal coverage query failed; skipping snapshot"
                );
                continue;
            }
        };
        let pct = if total > 0 {
            with_goal as f64 / total as f64 * 100.0
        } else {
            0.0
        };

        tracing::info!(
            target: "hsm_company_kpi",
            company_id = %cid,
            coverage_pct = pct,
            total_tasks = total,
            tasks_with_goal = with_goal,
            "goal_coverage"
        );

        if let Err(error) =
            upsert_goal_coverage(pool, cid, total as i32, with_goal as i32, pct).await
        {
            tracing::warn!(
                target: "hsm_company_kpi",
                company_id = %cid,
                %error,
                "goal coverage snapshot insert failed"
            );
        }
    }
    Ok(())
}

/// One live goal-coverage snapshot per company: the KPI tick refreshes the
/// row in place (`uq_goal_coverage_stats_company`) instead of appending — a
/// plain INSERT logged a duplicate-key warning per company on every tick.
pub(crate) async fn upsert_goal_coverage(
    pool: &PgPool,
    company_id: Uuid,
    total_tasks: i32,
    tasks_with_goal: i32,
    coverage_pct: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO goal_coverage_stats
               (company_id, total_tasks, tasks_with_goal, coverage_pct)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT ON CONSTRAINT uq_goal_coverage_stats_company
           DO UPDATE SET total_tasks = EXCLUDED.total_tasks,
                         tasks_with_goal = EXCLUDED.tasks_with_goal,
                         coverage_pct = EXCLUDED.coverage_pct,
                         computed_at = now()"#,
    )
    .bind(company_id)
    .bind(total_tasks)
    .bind(tasks_with_goal)
    .bind(coverage_pct)
    .execute(pool)
    .await?;
    Ok(())
}

async fn automation_tick(pool: &PgPool, state: &ConsoleState) -> Result<(), sqlx::Error> {
    // Fail closed: a failed expiry-alert pass must degrade the supervised
    // automation worker rather than allowing a later successful task to
    // publish a misleading healthy heartbeat.
    delegation_expiry_alert_tick(pool).await?;
    match super::company_resilience::producers::reconcile_threshold_crossings(pool, 1_000).await {
        Ok(0) => {}
        Ok(appended) => tracing::info!(
            target: "hsm.company_resilience",
            appended,
            "authoritative threshold side changes recorded"
        ),
        Err(error) => tracing::warn!(
            target: "hsm.company_resilience",
            %error,
            "threshold crossing reconciliation failed"
        ),
    }
    match super::company_resilience::producers::reconcile_attractor_measurements(pool, 1_000).await
    {
        Ok(0) => {}
        Ok(appended) => tracing::info!(
            target: "hsm.company_resilience",
            appended,
            "company attractor convergence and stability measurements recorded"
        ),
        Err(error) => tracing::warn!(
            target: "hsm.company_resilience",
            %error,
            "attractor measurement reconciliation failed"
        ),
    }
    match super::company_resilience::producers::reconcile_overshoot_observations(pool, 1_000).await
    {
        Ok(0) => {}
        Ok(appended) => tracing::info!(
            target: "hsm.company_resilience",
            appended,
            "approved evidence-only overshoot observations recorded"
        ),
        Err(error) => tracing::warn!(
            target: "hsm.company_resilience",
            %error,
            "overshoot detector reconciliation failed"
        ),
    }
    match super::company_resilience::producers::reconcile_output_lineage(pool, 1_000, 100).await {
        Ok(0) => {}
        Ok(appended) => tracing::info!(
            target: "hsm.company_resilience",
            appended,
            "authoritative per-output resource/value lineage recorded"
        ),
        Err(error) => tracing::warn!(
            target: "hsm.company_resilience",
            %error,
            "output lineage reconciliation failed"
        ),
    }
    if let Err(e) =
        trace_derivation_reconciler::reconcile_published_trace_derivations(pool, 20).await
    {
        tracing::warn!(target: "hsm.trace_derivations", "trace derivation reconciliation failed: {e}");
    }
    if let Err(e) = intelligence_operator::dream_routing_tick(pool).await {
        tracing::warn!(target: "hsm_dream_routing", "dream_routing_tick failed: {e}");
    }
    if let Err(e) = trigger_delivery::trigger_subscription_tick(pool).await {
        tracing::warn!(target: "hsm_trigger_delivery", "trigger_subscription_tick failed: {e}");
    }
    if let Err(e) = super::agent_instance::instance_tick(pool).await {
        tracing::warn!(target: "hsm.agent_instance", "instance_tick failed: {e}");
    }
    if let Err(e) = crate::company_os::cxo_insights::insight_check_tick(pool).await {
        tracing::warn!(target: "hsm_cxo_insights", "insight_check_tick failed: {e}");
    }
    if let Err(e) = trace_router::nightly_export_tick(pool).await {
        tracing::warn!(target: "hsm.trace_router", "nightly_export_tick failed: {e}");
    }
    enqueue_sla_escalation_jobs(pool).await?;
    process_due_automation_jobs(pool).await?;
    run_auto_revert_checks(pool).await?;
    if let Err(e) = reconcile_stale_auto_dispatch_runs(pool).await {
        tracing::warn!(target: "hsm_company_automation", "auto-dispatch reconciliation failed: {e}");
    }
    match super::agent_runs::reconcile_expired_host_runs(pool, 30 * 60, 20).await {
        Ok(0) => {}
        Ok(reconciled) => tracing::warn!(
            target: "hsm_company_automation",
            reconciled,
            "orphaned Zeron desktop or Company OS terminal runs terminally reconciled"
        ),
        Err(e) => tracing::warn!(
            target: "hsm_company_automation",
            "host-run reconciliation failed: {e}"
        ),
    }
    match super::agent_runs::reconcile_leaseless_running_runs(
        pool,
        leaseless_run_stale_seconds(),
        20,
    )
    .await
    {
        Ok(0) => {}
        Ok(reconciled) => tracing::warn!(
            target: "hsm_company_automation",
            reconciled,
            "running rows without lease or heartbeat terminally reconciled"
        ),
        Err(e) => tracing::warn!(
            target: "hsm_company_automation",
            "leaseless-run reconciliation failed: {e}"
        ),
    }
    // Seal ledger rows committed since the last tick onto each company's
    // journal chain and sign checkpoints over the new heads. Fail-soft: pending
    // digests stay queued for the next tick.
    super::company_journal::seal_pending_companies(pool).await;
    match super::interrupted_effects::reconcile_interrupted_prepared_effects(
        pool,
        super::interrupted_effects::INTERRUPTED_EFFECT_STALE_SECONDS,
        20,
    )
    .await
    {
        Ok(0) => {}
        Ok(reconciled) => tracing::warn!(
            target: "hsm_company_automation",
            reconciled,
            "prepared tool effects that never settled were classified for reconciliation"
        ),
        Err(e) => tracing::warn!(
            target: "hsm_company_automation",
            "interrupted-effect reconciliation failed: {e}"
        ),
    }
    match super::subagent_delegation::reconcile_terminal_bound_subagent_spawns(pool, 20).await {
        Ok(0) => {}
        Ok(reconciled) => tracing::warn!(
            target: "hsm_company_automation",
            reconciled,
            "terminal child runs reconciled into subagent settlement receipts"
        ),
        Err(e) => tracing::warn!(
            target: "hsm_company_automation",
            "subagent settlement reconciliation failed: {e}"
        ),
    }
    match super::workflow_state::reconcile_stale_research_workflows(pool).await {
        Ok(0) => {}
        Ok(reconciled) => tracing::warn!(
            target: "hsm_company_automation",
            reconciled,
            "stale research_dag workflows failed closed"
        ),
        Err(e) => tracing::warn!(
            target: "hsm_company_automation",
            "research workflow reconciliation failed: {e}"
        ),
    }
    if let Err(e) = recover_stale_in_progress_tasks(pool).await {
        tracing::warn!(target: "hsm_company_automation", "stale task recovery failed: {e}");
    }
    // Durable multi-day processes: create the current step's task, advance on
    // its terminal state, and alert once when a step runs past its due time.
    match super::process_instances::advance_due_instances(pool).await {
        Ok(0) => {}
        Ok(transitions) => {
            tracing::info!(target: "hsm.process_instances", transitions, "process instances advanced")
        }
        Err(e) => {
            tracing::warn!(target: "hsm.process_instances", "process instance advance failed: {e}")
        }
    }
    canonical_auto_dispatch_eligible_tasks(pool, state).await;
    if let Err(e) = auto_complete_finished_goals(pool).await {
        tracing::warn!(target: "hsm_company_automation", "goal auto-completion failed: {e}");
    }
    // Kill criteria BEFORE the self-improvement cycle: they are the company's
    // pre-registered absolute standard, and a cycle that applies patches while
    // a breach sits unevaluated is deciding against stale state. Until this
    // call existed the only evaluator was a shell script that logged and moved
    // on, so the standard never actually bound anything.
    match super::eval_packs::kill_criteria_tick(pool).await {
        Ok((0, _)) => {}
        Ok((evaluated, with_firing)) => tracing::debug!(
            target: "hsm.eval_packs",
            evaluated,
            with_firing,
            "kill-criteria tick complete"
        ),
        Err(e) => {
            tracing::warn!(target: "hsm.eval_packs", "kill-criteria tick failed: {e}");
        }
    }
    // Self-improvement loop: drain run_failure_events into
    // generate → replay → approval doorbell → effectiveness-sweep every tick.
    // The tick never applies a proposal; an authenticated principal distinct
    // from the proposer applies it via the HTTP route. Effectiveness checks
    // and rollbacks of already-applied fixes do run unattended.
    if let Err(e) = self_improvement::run_self_improvement_cycle(pool).await {
        tracing::warn!(target: "hsm.self_improvement", "auto-cycle failed: {e}");
    }
    if let Err(e) = super::observed_si_cycle::finalize_complete_cycles(pool, 20).await {
        tracing::warn!(target: "hsm.self_improvement", "observed cycle finalization failed: {e}");
    }
    if let Err(e) = self_improvement::maybe_run_weekly_nudges(pool).await {
        tracing::warn!(target: "hsm.self_improvement", "weekly nudge pass failed: {e}");
    }
    // Goal coverage KPI — run hourly, time-gated to avoid redundant writes
    let run_coverage = sqlx::query_scalar::<_, bool>(
        r#"SELECT NOT EXISTS(
               SELECT 1 FROM goal_coverage_stats
               WHERE computed_at > now() - interval '50 minutes'
           )"#,
    )
    .fetch_one(pool)
    .await;
    match run_coverage {
        Ok(true) => {
            if let Err(e) = compute_goal_coverage(pool).await {
                tracing::warn!(target: "hsm_company_kpi", "goal coverage sweep failed: {e}");
            }
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(target: "hsm_company_kpi", "goal coverage schedule check failed: {e}");
        }
    }
    Ok(())
}

/// Reset tasks that are stuck in `in_progress` with no active agent run — e.g. after a
/// server restart mid-dispatch. Without this, those tasks are permanently blocked by the
/// `NOT EXISTS(running agent_run)` guard in the eligibility query and never re-dispatched.
/// A 30-minute window avoids racing long-running legitimate agent executions.
async fn recover_stale_in_progress_tasks(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let recovered = sqlx::query(
        r#"WITH stale AS (
               SELECT t.id
               FROM tasks t
               WHERE t.state = 'in_progress'
                 AND t.updated_at < now() - interval '30 minutes'
                 -- A parked run is live work, so its task is not stuck. Without
                 -- 'deferred' here the reaper would reset the task to 'open'
                 -- and orphan the run waiting on its predicate.
                 AND NOT EXISTS (
                     SELECT 1 FROM agent_runs ar
                     WHERE ar.task_id = t.id AND ar.status IN ('running','deferred')
                 )
               LIMIT 20
           )
           UPDATE tasks SET state = 'open', updated_at = now()
           WHERE id IN (SELECT id FROM stale)"#,
    )
    .execute(pool)
    .await
    .map(|r| r.rows_affected())?;

    if recovered > 0 {
        tracing::info!(
            target: "hsm_company_automation",
            count = recovered,
            "recovered stale in_progress tasks → open"
        );
    }
    Ok(recovered)
}

/// Mark goals as `done` when every non-cancelled task under them is in a terminal state
/// (`done` or `closed`). Requires at least one task to exist — goals with no tasks at all
/// are not auto-completed. Emits a governance event on each transition.
async fn auto_complete_finished_goals(pool: &PgPool) -> Result<(), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct CompletedGoal {
        id: Uuid,
        company_id: Uuid,
    }
    let completed = sqlx::query_as::<_, CompletedGoal>(
        r#"WITH eligible AS (
               SELECT g.id, g.company_id
               FROM goals g
               WHERE g.status = 'active'
                 -- at least one task exists under this goal
                 AND EXISTS (
                     SELECT 1 FROM tasks t WHERE t.primary_goal_id = g.id
                 )
                 -- no task is still in a non-terminal state
                 AND NOT EXISTS (
                     SELECT 1 FROM tasks t
                     WHERE t.primary_goal_id = g.id
                       AND t.state NOT IN ('done', 'closed', 'cancelled')
                 )
                 -- at least one task is done/closed (not all cancelled)
                 AND EXISTS (
                     SELECT 1 FROM tasks t
                     WHERE t.primary_goal_id = g.id
                       AND t.state IN ('done', 'closed')
                 )
           ), completed AS (
               UPDATE goals SET status = 'done', updated_at = now()
               WHERE id IN (SELECT id FROM eligible)
               RETURNING id, company_id
           )
           INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           SELECT company_id, 'automation_worker', 'goal_auto_completed', 'goal', id::text,
                  jsonb_build_object('source', 'auto_complete_finished_goals'), 'info', 'system'
           FROM completed
           RETURNING subject_id::uuid AS id, company_id"#,
    )
    .fetch_all(pool)
    .await?;

    for row in &completed {
        let goal_id = row.id;
        let company_id = row.company_id;
        tracing::info!(
            target: "hsm_company_automation",
            %goal_id,
            %company_id,
            "goal auto-completed: all tasks terminal"
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "http_api/background_scheduler_regression_tests.rs"]
mod background_scheduler_regression_tests;
#[cfg(test)]
#[path = "http_api/background_scheduler_settlement_projection_tests.rs"]
mod background_scheduler_settlement_projection_tests;

async fn finalize_auto_dispatch(
    pool: &PgPool,
    run_id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
    succeeded: bool,
    note: Option<Value>,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    // This is the shared authority fence with native dispatch.  It must be
    // acquired before changing the auto-run status: a direct worker either
    // sees and retires this hsm_auto run, or waits until this terminal outcome
    // has made the task non-runnable.  Without it an auto run could update its
    // status, then race a native worker to the task state transition.
    let task_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await?;
    if task_state.as_deref() != Some("in_progress") {
        return Err(sqlx::Error::RowNotFound);
    }
    let has_linked_bead: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM bead_task_correlations
               WHERE company_id=$1 AND task_id=$2 AND phase='linked'
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    let repair_builder = if succeeded {
        super::world_http::park_repair_builder_tx(&mut tx, company_id, task_id, run_id).await?
    } else {
        false
    };
    let run_status = if succeeded && has_linked_bead && !repair_builder {
        "settlement_pending"
    } else if succeeded {
        "success"
    } else {
        "error"
    };
    // Terminality comes from `RunStatus::is_finished`, not from a second
    // spelling of the rule. Unnameable statuses are not finished, so a status
    // this lane cannot name never stamps `finished_at`.
    use super::run_status::RunStatus;
    let run_finished = RunStatus::parse(run_status).is_some_and(RunStatus::is_finished);
    let run_rows = sqlx::query(
        // `finished_at` is decided by `RunStatus::is_finished` and bound as $5.
        // The SQL deliberately does not know which statuses are terminal.
        r#"UPDATE agent_runs
           SET status=$1,
               finished_at=CASE WHEN $5::boolean THEN now() ELSE NULL END
           WHERE id=$2 AND task_id=$3 AND company_id=$4
             AND external_system='hsm_auto' AND status='running'"#,
    )
    .bind(run_status)
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .bind(run_finished)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if run_rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    if succeeded && has_linked_bead && !repair_builder {
        super::task_terminal_settlement::stage_settlement_pending_snapshot_tx(
            &mut tx, company_id, task_id, run_id, None,
        )
        .await?;
        super::bead_correlation::stamp_linked_successes_tx(
            &mut tx, company_id, task_id, run_id, actor,
        )
        .await?;
    }

    // A linked task cannot become terminal in the same transaction that first
    // makes its run successful: the exact completion receipt and external
    // Beads close necessarily come afterward.  `close_pending` is deliberately
    // non-runnable and nonterminal; the applied close settlement performs the
    // final governed transition.
    let task_state = if repair_builder {
        "blocked"
    } else if succeeded && has_linked_bead {
        "close_pending"
    } else if succeeded {
        "done"
    } else {
        "open"
    };
    let staged_task_state = if succeeded && !has_linked_bead && !repair_builder {
        "in_progress"
    } else {
        task_state
    };
    let task_rows = if let Some(note) = note.filter(|_| !has_linked_bead) {
        sqlx::query(
            r#"UPDATE tasks
               SET state=$1,
                   terminal_run_id=CASE WHEN $1='close_pending' THEN $5 ELSE NULL END,
                   context_notes=context_notes || $2::jsonb,
                   updated_at=now()
               WHERE id=$3 AND company_id=$4 AND state='in_progress'"#,
        )
        .bind(staged_task_state)
        .bind(SqlxJson(note))
        .bind(task_id)
        .bind(company_id)
        .bind(run_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        sqlx::query(
            r#"UPDATE tasks
               SET state=$1,
                   terminal_run_id=CASE WHEN $1='close_pending' THEN $4 ELSE NULL END,
                   updated_at=now()
               WHERE id=$2 AND company_id=$3 AND state='in_progress'"#,
        )
        .bind(staged_task_state)
        .bind(task_id)
        .bind(company_id)
        .bind(run_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
    };
    if task_rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    if succeeded && !has_linked_bead && !repair_builder {
        let terminal = super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx,
            company_id,
            task_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            Some(run_id),
        )
        .await?;
        if let Err(refusal) = terminal {
            return Err(sqlx::Error::Protocol(format!(
                "unlinked auto-dispatch terminal settlement refused: {}",
                refusal.code()
            )));
        }
    }

    let action = if succeeded && has_linked_bead && !repair_builder {
        "task_close_pending"
    } else if succeeded {
        "task_completed"
    } else {
        "task_run_failed"
    };
    let severity = if succeeded { "info" } else { "warn" };
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES($1,$2,$3,'task',$4,$5,$6,'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "source":"auto_dispatch",
        "run_id":run_id,
        "status":run_status,
        "task_state":task_state,
        "external_close_required":succeeded && has_linked_bead,
    })))
    .bind(severity)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

async fn stage_auto_dispatch_outcome(
    pool: &PgPool,
    run_id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    succeeded: bool,
    note: Option<&Value>,
) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        r#"UPDATE agent_runs
           SET meta = jsonb_set(meta, '{auto_dispatch_terminal}', $1::jsonb, true)
           WHERE id=$2 AND task_id=$3 AND company_id=$4
             AND external_system='hsm_auto' AND status='running'"#,
    )
    .bind(SqlxJson(json!({
        "succeeded": succeeded,
        "note": note,
        "recorded_at": Utc::now().to_rfc3339(),
    })))
    .bind(run_id)
    .bind(task_id)
    .bind(company_id)
    .execute(pool)
    .await?
    .rows_affected();
    if rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

/// Complete stale `hsm_auto` runs after a crash or transient terminal-ledger
/// failure. A staged outcome is replayed exactly; a run that crashed before
/// staging an outcome is failed and reopened for a deliberate retry.
/// Age after which a `running` row with no lease and no heartbeat is settled
/// as cancelled by `reconcile_leaseless_running_runs`. Every governed turn is
/// bounded well under this (worker timeout ≤ 3600 s), so the default is a
/// day; `HSM_LEASELESS_RUN_STALE_HOURS` narrows or widens it (min 1 h).
fn leaseless_run_stale_seconds() -> i64 {
    std::env::var("HSM_LEASELESS_RUN_STALE_HOURS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map(|hours| hours.clamp(1, 24 * 30))
        .unwrap_or(24)
        * 3_600
}

async fn reconcile_stale_auto_dispatch_runs(pool: &PgPool) -> Result<u64, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct StaleAutoDispatchRun {
        id: Uuid,
        task_id: Uuid,
        company_id: Uuid,
        meta: SqlxJson<Value>,
    }

    let stale = sqlx::query_as::<_, StaleAutoDispatchRun>(
        r#"SELECT ar.id, ar.task_id, ar.company_id, ar.meta
           FROM agent_runs ar
           JOIN tasks t ON t.id=ar.task_id AND t.company_id=ar.company_id
           WHERE ar.external_system='hsm_auto'
             AND ar.status='running'
             AND ar.started_at < now() - interval '30 minutes'
             AND t.state='in_progress'
           ORDER BY ar.started_at ASC
           LIMIT 20"#,
    )
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    for run in stale {
        let terminal = run.meta.0.get("auto_dispatch_terminal");
        let succeeded = terminal
            .and_then(|value| value.get("succeeded"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let note = terminal
            .and_then(|value| value.get("note"))
            .filter(|value| !value.is_null())
            .cloned()
            .or_else(|| {
                (!succeeded).then(|| {
                    json!([{
                        "text": "Auto-dispatch stopped before recording a terminal outcome. Reopened by stale-run reconciliation.",
                        "actor": "auto_dispatch_reconciler",
                        "at": Utc::now().to_rfc3339(),
                        "auto": true,
                        "error": true,
                    }])
                })
            });
        finalize_auto_dispatch(
            pool,
            run.id,
            run.task_id,
            run.company_id,
            "auto_dispatch_reconciler",
            succeeded,
            note,
        )
        .await?;
        reconciled += 1;
    }

    if reconciled > 0 {
        tracing::info!(
            target: "hsm_company_automation",
            count = reconciled,
            "reconciled stale auto-dispatch runs"
        );
    }
    Ok(reconciled)
}

#[derive(sqlx::FromRow)]
struct CanonicalAutomaticWorkerCandidate {
    task_id: Uuid,
    company_id: Uuid,
    actor: String,
}

/// An expired-lease running native run the reclaimer may re-enter. Distinct
/// from [`CanonicalAutomaticWorkerCandidate`], which the fresh-dispatch scan
/// shares and which has no run yet.
#[derive(sqlx::FromRow)]
struct ExpiredNativeWorkerCandidate {
    task_id: Uuid,
    company_id: Uuid,
    actor: String,
    run_id: Uuid,
    /// The generation observed by the scan. Every write the reclaimer makes
    /// on refusal is fenced on it, so a reclaim that succeeds between the
    /// scan and the write (rotating the generation) is never counted against.
    lease_generation: Uuid,
    reclaim_refusals: i32,
}

/// Consecutive refused reclaims before a run is dead-lettered. Overridable
/// with `HSM_NATIVE_WORKER_RECLAIM_MAX_REFUSALS`; clamped to a sane band.
fn native_worker_reclaim_max_refusals() -> i32 {
    std::env::var("HSM_NATIVE_WORKER_RECLAIM_MAX_REFUSALS")
        .ok()
        .and_then(|value| value.trim().parse::<i32>().ok())
        .map(|value| value.clamp(1, 100))
        .unwrap_or(5)
}

async fn expired_native_worker_candidates(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<ExpiredNativeWorkerCandidate>, sqlx::Error> {
    sqlx::query_as::<_, ExpiredNativeWorkerCandidate>(
        r#"SELECT task.id AS task_id,
                  task.company_id,
                  run.id AS run_id,
                  run.worker_lease_generation AS lease_generation,
                  run.reclaim_refusals,
                  COALESCE(
                    NULLIF(btrim(start_event.actor), ''),
                    NULLIF(btrim(task.checked_out_by), ''),
                    NULLIF(btrim(task.owner_persona), ''),
                    'native-worker-reconciler'
                  ) AS actor
           FROM agent_runs run
           JOIN tasks task
             ON task.id=run.task_id AND task.company_id=run.company_id
           LEFT JOIN LATERAL (
             SELECT event.actor
             FROM task_events event
             WHERE event.company_id=run.company_id
               AND event.task_id=run.task_id
               AND event.event_type='execution_start'
               AND event.payload->>'run_id'=run.id::text
             ORDER BY event.seq ASC
             LIMIT 1
           ) start_event ON TRUE
           WHERE run.external_system='hsm'
             AND run.status='running'
             AND run.worker_lease_generation IS NOT NULL
             AND run.worker_lease_expires_at <= NOW()
             AND task.state='in_progress'
           ORDER BY run.worker_lease_expires_at ASC, run.id ASC
           LIMIT $1"#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Re-enter expired authoritative native runs through the same leased worker
/// entry point used by an operator dispatch. Admission performs the atomic
/// stale-only generation rotation; this scan is advisory and safe to race.
async fn reclaim_expired_native_worker_runs(
    pool: &PgPool,
    state: &ConsoleState,
) -> Result<u64, sqlx::Error> {
    let limit = std::env::var("HSM_NATIVE_WORKER_RECLAIM_MAX")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(1, 32))
        .unwrap_or(8);
    let candidates = expired_native_worker_candidates(pool, limit).await?;

    let mut recovered = 0_u64;
    for candidate in candidates {
        let body = super::http_worker::ExecuteTaskWorkerBody {
            actor: Some(candidate.actor.clone()),
            risk_level: Some("high".to_string()),
            // Unattended work at high risk is exactly the work no human
            // reads before it lands, so it gets the independent review pass.
            ralph_iterations: Some(UNATTENDED_REVIEW_ITERATIONS),
            resume_if_stale: true,
            ..Default::default()
        };
        let authority = super::http_worker::run_authority::RunAuthority::scheduler(
            candidate.company_id,
            candidate.task_id,
            body,
        );
        match super::http_worker::execute_worker_with_authority(state, authority).await {
            Ok(Json(response)) if response["recovered"].as_bool() == Some(true) => {
                recovered += 1;
            }
            Ok(_) => {
                // A heartbeat or another reconciler won the race. The canonical
                // lease transaction decides; the advisory scan does not retry.
            }
            Err((status, Json(error))) => {
                tracing::warn!(
                    target: "hsm_company_automation",
                    task_id = %candidate.task_id,
                    company_id = %candidate.company_id,
                    run_id = %candidate.run_id,
                    actor = %candidate.actor,
                    prior_refusals = candidate.reclaim_refusals,
                    http_status = %status,
                    error = %error,
                    "expired native-worker reclaim was refused"
                );
                let reason = format!("HTTP {status}: {error}");
                match note_native_worker_reclaim_refusal(pool, &candidate, &reason).await {
                    Ok(ReclaimRefusalOutcome::Counted(refusals)) => tracing::info!(
                        target: "hsm_company_automation",
                        run_id = %candidate.run_id,
                        refusals,
                        max_refusals = native_worker_reclaim_max_refusals(),
                        "native-worker reclaim refusal counted"
                    ),
                    Ok(ReclaimRefusalOutcome::DeadLettered) => tracing::warn!(
                        target: "hsm_company_automation",
                        task_id = %candidate.task_id,
                        run_id = %candidate.run_id,
                        "native-worker run dead-lettered after repeated reclaim refusals"
                    ),
                    Ok(ReclaimRefusalOutcome::Fenced) => {}
                    Err(error) => tracing::error!(
                        target: "hsm_company_automation",
                        run_id = %candidate.run_id,
                        %error,
                        "failed to record native-worker reclaim refusal"
                    ),
                }
            }
        }
    }
    if recovered > 0 {
        tracing::info!(
            target: "hsm_company_automation",
            count = recovered,
            "reclaimed expired native-worker runs"
        );
    }
    Ok(recovered)
}

/// Mint the scheduler's execution intent. A normalization failure is logged
/// and yields `None`: the dispatch still proceeds on the legacy path, because
/// refusing to run work over a malformed attribution would turn an
/// observability gap into an availability incident.
fn scheduler_execution_intent(
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    scheduler_ref: &str,
    body: &super::http_worker::ExecuteTaskWorkerBody,
) -> Option<super::execution_intent::NormalizedExecutionIntent> {
    use super::execution_intent::{
        AttestedEntry, BudgetRequest, CorrelationHints, EntryOrigin, ExecutionIntents,
        IntentProposal, IntentTarget, EXECUTE_WORKER_OPERATION,
    };
    let idempotency_key = format!("scheduler:{scheduler_ref}:{task_id}:{}", Uuid::new_v4());
    let payload = json!({
        "skill_slug": body.skill_slug,
        "risk_level": body.risk_level,
        "resume_if_stale": body.resume_if_stale,
    });
    match ExecutionIntents.normalize(
        AttestedEntry::server(
            company_id,
            actor,
            EntryOrigin::Scheduler {
                scheduler_ref: scheduler_ref.to_owned(),
            },
        ),
        IntentProposal {
            operation: &EXECUTE_WORKER_OPERATION,
            target: IntentTarget::Work { work_id: task_id },
            idempotency_key: Some(&idempotency_key),
            correlation: CorrelationHints {
                causation_id: None,
                correlation_id: None,
            },
            actor_claim: Some(actor),
            budget: BudgetRequest::GovernedDefault,
            payload: &payload,
        },
    ) {
        Ok(intent) => Some(intent),
        Err(error) => {
            tracing::warn!(
                target: "hsm_company_automation",
                %task_id,
                %company_id,
                scheduler_ref,
                code = error.code(),
                "scheduler execution intent could not be normalized; dispatching without one"
            );
            None
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ReclaimRefusalOutcome {
    /// Refusal recorded; the run stays eligible for the next tick.
    Counted(i32),
    /// The bound was reached: run settled as `error`, dead-letter row written,
    /// task handed to a human.
    DeadLettered,
    /// Another writer (a successful reclaim, a terminal write) changed the
    /// run under us; nothing recorded.
    Fenced,
}

/// Count one refused reclaim against the run and dead-letter it at the bound.
///
/// Before this the reclaimer retried a refused run every 15 seconds forever
/// and left no record, so a poisoned run was indistinguishable from a slow
/// one. Every write here is fenced on the generation the scan observed and on
/// the lease still being expired, so a reclaim that won in between (rotating
/// the generation and zeroing the counter) is never overwritten.
async fn note_native_worker_reclaim_refusal(
    pool: &PgPool,
    candidate: &ExpiredNativeWorkerCandidate,
    reason: &str,
) -> Result<ReclaimRefusalOutcome, sqlx::Error> {
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, candidate.company_id).await?;
    // Task before run: the lock order every task-bound writer follows.
    super::execution_log::lock_dispatch_task_before_run_tx(
        &mut tx,
        candidate.task_id,
        candidate.company_id,
    )
    .await?;
    let refusals: Option<i32> = sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET reclaim_refusals=reclaim_refusals + 1
           WHERE id=$1
             AND company_id=$2
             AND external_system='hsm'
             AND status='running'
             AND worker_lease_generation=$3
             AND worker_lease_expires_at <= NOW()
           RETURNING reclaim_refusals"#,
    )
    .bind(candidate.run_id)
    .bind(candidate.company_id)
    .bind(candidate.lease_generation)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(refusals) = refusals else {
        tx.rollback().await?;
        return Ok(ReclaimRefusalOutcome::Fenced);
    };
    if refusals < native_worker_reclaim_max_refusals() {
        tx.commit().await?;
        return Ok(ReclaimRefusalOutcome::Counted(refusals));
    }

    let terminal = super::run_status::RunStatus::Error;
    let summary = format!(
        "dead_letter: native-worker reclaim refused {refusals} time(s); last refusal: {reason}"
    );
    let dead_letter = json!({
        "kind": "native_worker_reclaim",
        "run_id": candidate.run_id,
        "task_id": candidate.task_id,
        "dispatch_generation": candidate.lease_generation,
        "refusals": refusals,
        "last_refusal": reason,
        "dead_lettered_at": chrono::Utc::now().to_rfc3339(),
    });
    let settled: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET status=$4,
               summary=$5,
               finished_at=CASE WHEN $6::boolean THEN NOW() ELSE finished_at END,
               meta=jsonb_set(meta, '{dead_letter}', $7::jsonb, true)
           WHERE id=$1
             AND company_id=$2
             AND external_system='hsm'
             AND status='running'
             AND worker_lease_generation=$3
             AND worker_lease_expires_at <= NOW()
           RETURNING id"#,
    )
    .bind(candidate.run_id)
    .bind(candidate.company_id)
    .bind(candidate.lease_generation)
    .bind(terminal.as_str())
    .bind(&summary)
    .bind(terminal.is_finished())
    .bind(SqlxJson(dead_letter.clone()))
    .fetch_optional(&mut *tx)
    .await?;
    if settled != Some(candidate.run_id) {
        tx.rollback().await?;
        return Ok(ReclaimRefusalOutcome::Fenced);
    }
    sqlx::query(
        r#"UPDATE task_run_snapshots
           SET run_status=$4,
               finished_at=CASE WHEN $5::boolean THEN NOW() ELSE finished_at END,
               updated_at=NOW()
           WHERE task_id=$1 AND company_id=$2 AND run_id=$3"#,
    )
    .bind(candidate.task_id)
    .bind(candidate.company_id)
    .bind(candidate.run_id)
    .bind(terminal.as_str())
    .bind(terminal.is_finished())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO automation_dead_letters
           (company_id, job_id, kind, payload, error, attempts)
           VALUES ($1, $2, 'native_worker_reclaim', $3, $4, $5)"#,
    )
    .bind(candidate.company_id)
    .bind(candidate.run_id)
    .bind(SqlxJson(dead_letter.clone()))
    .bind(&summary)
    .bind(refusals)
    .execute(&mut *tx)
    .await?;
    // The task goes to a human. The transition authority refuses anything the
    // table forbids; a task that already left `in_progress` (a concurrent
    // operator move) simply keeps its state and the refusal is logged.
    match super::task_state::transition_tx(
        &mut tx,
        candidate.task_id,
        candidate.company_id,
        Some(super::task_state::TaskState::InProgress),
        super::task_state::TaskState::WaitingAdmin,
        "native-worker-reclaimer",
        &summary,
    )
    .await
    {
        Ok(_) => {}
        Err(super::task_state::TransitionError::Refused(refusal)) => tracing::warn!(
            target: "hsm_company_automation",
            task_id = %candidate.task_id,
            run_id = %candidate.run_id,
            %refusal,
            "dead-lettered run's task was not moved to waiting_admin"
        ),
        Err(super::task_state::TransitionError::Database(error)) => return Err(error),
    }
    super::execution_log::append_tx(
        &mut tx,
        candidate.task_id,
        candidate.company_id,
        "execution_dead_letter",
        "native-worker-reclaimer",
        dead_letter.clone(),
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'native-worker-reclaimer', 'native_worker_dead_letter', 'agent_run', $2, $3, 'warning')"#,
    )
    .bind(candidate.company_id)
    .bind(candidate.run_id.to_string())
    .bind(SqlxJson(dead_letter))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ReclaimRefusalOutcome::DeadLettered)
}

/// Review iterations for scheduler- and recovery-dispatched runs. They are
/// dispatched at `risk_level: "high"` with no human watching, and the request
/// default (`None`) skipped the reviewer entirely.
const UNATTENDED_REVIEW_ITERATIONS: u8 = 1;

/// How many tasks one scheduler tick may dispatch (`HSM_FRONTIER_MAX_DISPATCH`,
/// 0..=32, default 3). Zero turns automatic dispatch off.
pub(crate) fn auto_dispatch_cap() -> i64 {
    std::env::var("HSM_FRONTIER_MAX_DISPATCH")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(0, 32))
        .unwrap_or(3)
}

/// Failed runs after which a task stops being re-dispatched
/// (`HSM_TASK_MAX_ATTEMPTS`, 1..=20, default 3).
pub(crate) fn auto_dispatch_max_attempts() -> i64 {
    std::env::var("HSM_TASK_MAX_ATTEMPTS")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(1, 20))
        .unwrap_or(3)
}

/// Whether this server is configured to dispatch unattended work at all: the
/// automation worker runs and a tick may dispatch at least one task.
pub(crate) fn auto_dispatch_configured() -> bool {
    optional_worker_enabled("HSM_AUTOMATION_WORKER") && auto_dispatch_cap() > 0
}

// The automatic dispatcher's eligibility predicates, shared with readiness
// reports (a Zeron group turn says whether its tasks will be picked up) so the
// two cannot drift. Each expects the scheduler's aliases: `t` is the `tasks`
// row and `assignment.actor` comes from `AUTO_DISPATCH_ASSIGNMENT_SQL`.

/// The task's assignee: its checkout, else its owner persona.
pub(crate) const AUTO_DISPATCH_ASSIGNMENT_SQL: &str = r#"CROSS JOIN LATERAL (
             SELECT COALESCE(
               NULLIF(btrim(t.checked_out_by),''),
               NULLIF(btrim(t.owner_persona),'')
             ) AS actor
           ) assignment"#;

/// Unattended execution cannot inherit an ambient model. Keep unconfigured
/// companies out of the bounded dispatch batch; the canonical worker still
/// validates authority at admission.
pub(crate) const AUTO_DISPATCH_ADOPTED_MODEL_GATE_SQL: &str = r#"EXISTS (
               SELECT 1 FROM company_active_model adopted
                WHERE adopted.company_id=t.company_id
                  AND NULLIF(btrim(adopted.model_id),'') IS NOT NULL
             )"#;

/// The assignee names an active company agent, by name or roster ID.
pub(crate) const AUTO_DISPATCH_ACTIVE_ASSIGNEE_GATE_SQL: &str = r#"EXISTS (
               SELECT 1 FROM company_agents agent
               WHERE agent.company_id=t.company_id
                 AND agent.status='active'
                 AND (
                   lower(agent.name)=lower(assignment.actor)
                   OR agent.id::text=assignment.actor
                 )
             )"#;

/// Every other task-level gate except the 10-second settle delay.
/// `max_attempts_param` is the SQL placeholder bound to
/// [`auto_dispatch_max_attempts`].
pub(crate) fn auto_dispatch_task_gates_sql(max_attempts_param: &str) -> String {
    format!(
        r#"t.state='open'
             AND assignment.actor IS NOT NULL
             -- A selected governed session may create a parent task solely
             -- to anchor its subagents. Reopening that anchor does not opt
             -- it into autonomous execution.
             AND (
               NOT EXISTS (
                 SELECT 1 FROM governance_events created
                  WHERE created.company_id=t.company_id
                    AND created.action='task_created'
                    AND created.subject_type='task'
                    AND created.subject_id=t.id::text
                    AND created.payload->>'schema'=
                        'company_os.governed_parent_task_created.v1'
               )
               OR t.capability_refs @>
                  '[{{"kind":"mode","ref":"unattended"}}]'::jsonb
             )
             AND t.requires_human=false
             AND NOT t.capability_refs @>
                 '[{{"kind":"replanner","ref":"replan_proposal"}}]'::jsonb
             AND (
               NOT EXISTS (
                 SELECT 1 FROM jsonb_array_elements(t.capability_refs) capability
                 WHERE capability->>'kind'='ticket'
               )
               OR t.capability_refs @>
                  '[{{"kind":"mode","ref":"unattended"}}]'::jsonb
             )
             -- 'deferred' counts as a live run here: it is parked on a sensor
             -- predicate and intends to resume. Treating it as absent would
             -- dispatch a second run competing with the parked one.
             AND NOT EXISTS (
               SELECT 1 FROM agent_runs ar
               WHERE ar.company_id=t.company_id AND ar.task_id=t.id
                 AND ar.status IN ('running','deferred')
             )
             AND (
               SELECT count(*) FROM agent_runs failed
               WHERE failed.company_id=t.company_id
                 AND failed.task_id=t.id
                 AND failed.status='error'
             ) < {max_attempts_param}
             AND {dependency_gate}
             AND {external_claim_gate}"#,
        dependency_gate = super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
        external_claim_gate = super::task_admission::EXTERNAL_CLAIM_SETTLED_GATE_SQL,
    )
}

/// Dispatch newly eligible unattended work through the canonical native
/// execute-worker lane. This creates a renewable lease, stable run/session,
/// generation-fenced receipts, and the private recovery journal. Historical
/// `hsm_auto` rows remain reconciled above, but no new row is created here.
async fn canonical_auto_dispatch_eligible_tasks(pool: &PgPool, state: &ConsoleState) {
    let dispatch_cap = auto_dispatch_cap();
    if dispatch_cap == 0 {
        return;
    }
    let max_attempts = auto_dispatch_max_attempts();
    let sql = format!(
        // Fair share: rank eligible tasks within each company, then fill the
        // global batch round-robin by that rank. A single company's
        // high-priority backlog can no longer take every slot on every tick.
        r#"WITH eligible AS (
           SELECT t.id AS task_id,
                  t.company_id,
                  assignment.actor,
                  t.priority,
                  t.updated_at,
                  row_number() OVER (
                    PARTITION BY t.company_id
                    ORDER BY t.priority DESC, t.updated_at ASC, t.id ASC
                  ) AS company_rank
           FROM tasks t
           {assignment}
           WHERE {task_gates}
             AND {adopted_model_gate}
             AND {active_assignee_gate}
             AND t.updated_at < NOW() - INTERVAL '10 seconds'
           )
           SELECT task_id, company_id, actor
           FROM eligible
           ORDER BY company_rank ASC, priority DESC, updated_at ASC, task_id ASC
           LIMIT $1"#,
        assignment = AUTO_DISPATCH_ASSIGNMENT_SQL,
        task_gates = auto_dispatch_task_gates_sql("$2"),
        adopted_model_gate = AUTO_DISPATCH_ADOPTED_MODEL_GATE_SQL,
        active_assignee_gate = AUTO_DISPATCH_ACTIVE_ASSIGNEE_GATE_SQL,
    );
    let candidates = match sqlx::query_as::<_, CanonicalAutomaticWorkerCandidate>(&sql)
        .bind(dispatch_cap)
        .bind(max_attempts)
        .fetch_all(pool)
        .await
    {
        Ok(candidates) => candidates,
        Err(error) => {
            tracing::warn!(target: "hsm_company_automation", %error, "failed to query canonical automatic worker candidates");
            return;
        }
    };

    for candidate in candidates {
        let body = super::http_worker::ExecuteTaskWorkerBody {
            actor: Some(candidate.actor.clone()),
            skill_slug: Some("operator-chat".to_string()),
            risk_level: Some("high".to_string()),
            ralph_iterations: Some(UNATTENDED_REVIEW_ITERATIONS),
            resume_if_stale: false,
            ..Default::default()
        };
        // The scheduler is an entry point like any other: its dispatch gets a
        // server-attested execution intent with lineage, so a run it starts
        // is attributable to "the frontier scheduler, on behalf of this
        // actor" rather than to nothing. The key is unique per dispatch
        // attempt; replay protection for fresh dispatch is the task-state
        // transition itself (open -> in_progress under the task lock).
        let execution_intent = scheduler_execution_intent(
            candidate.company_id,
            candidate.task_id,
            &candidate.actor,
            "frontier_dispatch",
            &body,
        );
        let authority = super::http_worker::run_authority::RunAuthority::scheduler_with_intent(
            candidate.company_id,
            candidate.task_id,
            body,
            execution_intent,
        );
        match super::http_worker::execute_worker_with_authority(state, authority).await {
            Ok(Json(response)) if response["started"].as_bool() == Some(true) => tracing::info!(
                target: "hsm_company_automation",
                task_id = %candidate.task_id,
                company_id = %candidate.company_id,
                actor = %candidate.actor,
                run_id = %response["run_id"],
                "automatically claimed task through leased native worker"
            ),
            Ok(_) => {}
            Err((status, Json(error))) => tracing::warn!(
                target: "hsm_company_automation",
                task_id = %candidate.task_id,
                company_id = %candidate.company_id,
                actor = %candidate.actor,
                http_status = %status,
                error = %error,
                "canonical automatic worker dispatch was refused"
            ),
        }
    }
}

// Historical implementation retained temporarily for source-level comparison
// and old-row reconciliation tests. It is not called by the live scheduler.
#[allow(dead_code)]
async fn auto_dispatch_eligible_tasks_legacy(pool: &PgPool, home: &std::path::Path) {
    #[derive(sqlx::FromRow)]
    struct EligibleTask {
        id: Uuid,
        company_id: Uuid,
    }
    // Frontier cap: how many ready tasks one tick may dispatch (ATG execution
    // engine throttle). Guardrails-tunable via env; default preserves the
    // historical behavior of 3 per 15s tick.
    let dispatch_cap: i64 = std::env::var("HSM_FRONTIER_MAX_DISPATCH")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(|v: i64| v.clamp(0, 32))
        .unwrap_or(3);
    if dispatch_cap == 0 {
        return; // frontier dispatch disabled
    }
    // Failure cap: a task that has already errored this many times stops being
    // re-dispatched. Without this the revert-to-open path below re-runs a
    // permanently-failing task every tick forever (runaway provider spend) and
    // its churning updated_at starves the replanner's quiet-window so no
    // recovery proposal is ever filed. Capping hands the task to the replanner
    // (it stays 'open', stops churning) instead of looping. Env-tunable.
    let max_attempts: i64 = std::env::var("HSM_TASK_MAX_ATTEMPTS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(|v: i64| v.clamp(1, 20))
        .unwrap_or(3);
    let eligible_sql = format!(
        r#"SELECT t.id, t.company_id
           FROM tasks t
           WHERE t.state = 'open'
             -- eligible if assigned via checked_out_by or owner_persona
             AND (t.checked_out_by IS NOT NULL OR t.owner_persona IS NOT NULL)
             AND COALESCE(t.checked_out_by, t.owner_persona) <> ''
             -- must be at least 10 seconds old to avoid racing manual dispatch
             AND t.updated_at < now() - interval '10 seconds'
             -- no running agent_run already in-flight for this task
             AND NOT EXISTS (
                 SELECT 1 FROM agent_runs ar
                 WHERE ar.task_id = t.id AND ar.status = 'running'
             )
             -- skip tasks flagged for human approval
             AND t.requires_human = false
             -- failure cap: stop re-dispatching a task that keeps erroring;
             -- it is left for the replanner to escalate instead of looping.
             AND (SELECT count(*) FROM agent_runs ar3
                  WHERE ar3.task_id = t.id AND ar3.status = 'error') < $2
             -- ATG frontier gate: legacy blocked_by and task_dependencies
             -- edges must all be finished before a task may dispatch, so a
             -- materialized plan drains in dependency order automatically.
             AND {}
           ORDER BY t.priority DESC, t.updated_at ASC
           LIMIT $1"#,
        super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL
    );
    let eligible = sqlx::query_as::<_, EligibleTask>(&eligible_sql)
        .bind(dispatch_cap)
        .bind(max_attempts)
        .fetch_all(pool)
        .await
    .unwrap_or_else(|e| {
        tracing::warn!(target: "hsm_company_automation", error = %e, "failed to query eligible tasks");
        vec![]
    });

    for task_meta in eligible {
        let task_id = task_meta.id;
        let coaching = match super::coaching_context::promoted_feedback(
            pool,
            task_meta.company_id,
            task_id,
        )
        .await
        {
            Ok(context) => context,
            Err(error) => {
                tracing::error!(target: "hsm_company_automation", %task_id, %error, "cannot load promoted feedback before claiming task");
                continue;
            }
        };
        let claim = match claim_auto_dispatch(pool, task_id, task_meta.company_id).await {
            Ok(Some(claim)) => claim,
            Ok(None) => continue,
            Err(error) => {
                tracing::error!(target: "hsm_company_automation", %task_id, %error, "auto-dispatch claim ledger transaction failed");
                continue;
            }
        };
        let run_id = claim.run_id;
        let actor = claim.actor;
        let task_row = claim.task;

        tracing::info!(
            target: "hsm_company_automation",
            task_id = %task_id,
            actor = %actor,
            title = %task_row.title,
            "auto-dispatching eligible task"
        );

        // Skill-based routing: if the task declares required skills, warn when the
        // assigned agent has no matching entries in company_skills. We don't block
        // dispatch (to avoid starving tasks) but the log makes mismatches visible.
        if task_row
            .capability_refs
            .as_array()
            .is_some_and(|refs| !refs.is_empty())
        {
            let match_count: i64 = sqlx::query_scalar(
                r#"SELECT COUNT(*)::bigint
                   FROM company_skills cs
                   WHERE cs.company_id = $1
                     AND cs.slug IS NOT NULL
                     AND EXISTS (
                         SELECT 1 FROM tasks t
                         WHERE t.id = $2
                           AND t.capability_refs @> jsonb_build_array(
                                 jsonb_build_object('kind','skill','ref',cs.slug)
                               )
                     )"#,
            )
            .bind(task_meta.company_id)
            .bind(task_id)
            .fetch_one(pool)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(target: "hsm_company_dispatch", task_id = %task_id, error = %e, "skill match query failed");
                0
            });

            if match_count == 0 {
                tracing::warn!(
                    target: "hsm_company_dispatch",
                    task_id = %task_id,
                    actor = %actor,
                    "task has capability_refs but assigned agent has no matching skills"
                );
            } else {
                tracing::debug!(
                    target: "hsm_company_dispatch",
                    task_id = %task_id,
                    actor = %actor,
                    matching_skills = match_count,
                    "skill match verified for task dispatch"
                );
            }
        }

        let context_prefix = coaching + &build_worker_context_prefix(pool, &task_row, &actor).await;
        let context_digest = format!("sha256:{:x}", Sha256::digest(context_prefix.as_bytes()));
        let base_task = format!(
            "Execute this task with real tools and return what was done.\n\nTitle: {}\n\nSpecification:\n{}",
            task_row.title,
            task_row
                .specification
                .as_deref()
                .unwrap_or("(no specification)")
        );
        let exec_identity = company_worker_exec_identity_markdown(
            &actor,
            task_meta.company_id,
            task_id,
            run_id,
            &context_digest,
        );
        let prompt_raw = if context_prefix.is_empty() {
            format!("/agent {exec_identity}\n---\n\n## Your task\n\n{base_task}")
        } else {
            format!("/agent {context_prefix}{exec_identity}\n---\n\n## Your task\n\n{base_task}")
        };
        let (prompt, controller_stats) = apply_typed_combinator_controller(&prompt_raw);
        tracing::info!(
            target: "hsm_typed_controller",
            company_id = %task_meta.company_id,
            task_id = %task_id,
            run_id = %run_id,
            actor = %actor,
            applied = controller_stats.applied,
            original_chars = controller_stats.original_chars,
            reduced_chars = controller_stats.reduced_chars,
            chunk_count = controller_stats.chunk_count,
            kept_chunks = controller_stats.kept_chunks,
            "{}", controller_stats.summary()
        );
        let controller_summary = controller_stats.summary();

        let pool_bg = pool.clone();
        let home_bg = home.to_path_buf();
        let actor_bg = actor.clone();
        let company_id_bg = task_meta.company_id;
        let context_digest_bg = context_digest.clone();

        tokio::spawn(async move {
            // ── SFT capture setup ─────────────────────────────────────────────
            let sft_capture = if crate::sft::capture_enabled() {
                let cap = crate::sft::SftCapture::new(&actor_bg);
                cap.0.lock().await.task_id = Some(task_id.to_string());
                cap.0.lock().await.run_id = Some(run_id.to_string());
                cap.0.lock().await.company_id = Some(company_id_bg.to_string());
                Some(cap)
            } else {
                None
            };

            let init_result = EnhancedPersonalAgent::initialize_for_company(&home_bg).await;
            let (mut run_status, agent_reply) = match init_result {
                Ok(mut agent) => {
                    // Attach capture handle before execution
                    agent.sft_capture = sft_capture.clone();

                    // Auto-dispatch is a Company task turn too. Give its
                    // EnhancedPersonalAgent the same private provider/tool
                    // journal used by leased workers so a reclaimed run can
                    // replay completed operations and reconcile ambiguous
                    // provider effects instead of starting a fresh loop.
                    agent.tool_registry.set_private_tool_cycle_journal_scope(
                        super::tool_cycle_journal::ToolCycleJournalRunScope::new(
                            pool_bg.clone(),
                            company_id_bg,
                            Some(task_id),
                            run_id,
                            run_id.to_string(),
                        )
                        .expect("auto-dispatch run identity is a valid private journal scope"),
                    );

                    let spill_governance = json!({
                        "schema": "company_os.auto_dispatch_spill_governance.v1",
                        "identity": {"kind": "auto_dispatch", "actor": actor_bg},
                        "auth_mode": "admitted_auto_dispatch",
                        "company_id": company_id_bg,
                        "task_id": task_id,
                        "run_id": run_id,
                    });
                    if let Err(error) = super::agent_transport_adapter::install_governed_spill_store(
                        &mut agent.tool_registry,
                        pool_bg.clone(),
                        company_id_bg,
                        run_id,
                        Some(task_id),
                        None,
                        actor_bg.clone(),
                        spill_governance,
                        format!("auto-dispatch-{task_id}-{run_id}"),
                    ) {
                        tracing::error!(
                            target: "hsm_company_automation",
                            %task_id,
                            %run_id,
                            %error,
                            "governed tool-result spill configuration failed"
                        );
                        ("error".to_string(), None)
                    } else {
                        // Choice: route the run to the company's adopted model (the
                        // one that passed the swap-parity gate). Opt-in so existing
                        // deploys keep their env default until they adopt.
                        if std::env::var("HSM_USE_COMPANY_ACTIVE_MODEL")
                            .map(|v| v.trim() != "0")
                            .unwrap_or(false)
                        {
                            if let Ok(Some(m)) = super::model_governance::resolve_runtime_model(
                                &pool_bg,
                                company_id_bg,
                            )
                            .await
                            {
                                agent.llm.set_model(m);
                            }
                        }

                        let msg = Message {
                            id: format!("auto-{task_id}"),
                            platform: Platform::Web,
                            channel_id: "company-os-auto".to_string(),
                            channel_name: Some("company-os-auto".to_string()),
                            user_id: actor_bg.clone(),
                            user_name: actor_bg.clone(),
                            content: prompt,
                            timestamp: Utc::now(),
                            attachments: Vec::new(),
                            reply_to: None,
                            thread_workspace_root: std::env::current_dir()
                                .ok()
                                .map(|p| p.to_string_lossy().to_string()),
                        };
                        match super::native_runtime_adapter::run_native_worker_turn(
                            agent,
                            super::native_runtime_adapter::NativeRuntimeTurnContext::new(
                                hsm_agent_runtime::RuntimeSurface::NativeWorker,
                                run_id.to_string(),
                                format!("auto-dispatch-{task_id}-{run_id}"),
                                company_id_bg.to_string(),
                                task_id.to_string(),
                                std::time::Duration::from_secs(operator_worker_timeout_secs()),
                            ),
                            msg,
                        )
                        .await
                        {
                            Ok(reply) => ("success".to_string(), Some(reply)),
                            Err(e) => {
                                tracing::warn!(target: "hsm_company_automation",
                                        "auto-dispatch task {task_id} agent error: {e}");
                                ("error".to_string(), None)
                            }
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(target: "hsm_company_automation",
                            "auto-dispatch task {task_id} agent init failed: {e}");
                    ("error".to_string(), None)
                }
            };

            if run_status == "success" {
                if let Err(failure) = super::grounded_answer::verify_high_risk_answer(
                    agent_reply.as_deref().unwrap_or(""),
                    run_id,
                    &[],
                    &context_digest_bg,
                    &context_prefix,
                ) {
                    run_status = "error".to_string();
                    if let Err(error) = sqlx::query(
                        r#"INSERT INTO governance_events
                           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                           VALUES($1,$2,'grounded_answer_refused','agent_run',$3,$4,'warning','system')"#,
                    )
                    .bind(company_id_bg)
                    .bind(&actor_bg)
                    .bind(run_id.to_string())
                    .bind(SqlxJson(json!({
                        "schema":"company_os.grounded_answer_refusal.v1",
                        "task_id":task_id,
                        "run_id":run_id,
                        "execution_mode":"auto_dispatch",
                        "reason":failure.reason,
                        "invalid_refs":failure.invalid_refs,
                        "recorded_tool_calls":0,
                    })))
                    .execute(&pool_bg)
                    .await
                    {
                        tracing::error!(target: "hsm.grounded_answer", %task_id, %run_id, %error, "failed to persist auto-dispatch grounding refusal");
                    }
                }
            }

            let has_linked_bead: bool = match sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM bead_task_correlations
                       WHERE company_id=$1 AND task_id=$2 AND phase='linked'
                   )"#,
            )
            .bind(company_id_bg)
            .bind(task_id)
            .fetch_one(&pool_bg)
            .await
            {
                Ok(value) => value,
                Err(error) => {
                    tracing::error!(target: "hsm_company_automation", %task_id, %run_id, %error, "failed to resolve linked settlement before auto-dispatch projection");
                    return;
                }
            };
            let projected_run_status = if run_status == "success" && has_linked_bead {
                "settlement_pending"
            } else {
                run_status.as_str()
            };

            // ── SFT capture teardown — write trace before DB updates ──────────
            if projected_run_status != "settlement_pending" {
                if let Some(cap) = sft_capture {
                    let trace = cap.finish(projected_run_status).await;
                    let trace_path = home_bg.join("memory/sft_traces.jsonl");
                    if let Err(e) = crate::sft::write_trace(&trace_path, &trace).await {
                        tracing::warn!(target: "hsm_sft", "failed to write sft trace: {e}");
                    } else {
                        tracing::debug!(target: "hsm_sft",
                        trace_id = %trace.id,
                        tool_calls = trace.tool_calls_count,
                        outcome = %trace.outcome,
                        "sft trace written");
                    }
                }
            }

            let succeeded = run_status == "success";
            let terminal_note = if succeeded && !has_linked_bead {
                agent_reply.map(|reply| {
                    let summary = truncate_worker_log(
                        &reply,
                        super::http_worker::WORKER_STIGMERGIC_NOTE_MAX_CHARS,
                    );
                    let note = serde_json::json!({
                        "text": summary,
                        "actor": actor_bg,
                        "at": Utc::now().to_rfc3339(),
                        "auto": true,
                        "typed_controller": {
                            "summary": controller_summary,
                            "applied": controller_stats.applied,
                            "original_chars": controller_stats.original_chars,
                            "reduced_chars": controller_stats.reduced_chars,
                            "chunk_count": controller_stats.chunk_count,
                            "kept_chunks": controller_stats.kept_chunks,
                        }
                    });
                    serde_json::json!([note])
                })
            } else if succeeded {
                None
            } else {
                // Revert to open so it can be retried; leave a stigmergic note so the
                // next agent knows what was attempted and why it failed.
                let failure_note = serde_json::json!({
                    "text": "Agent run failed — no output produced. Will retry on next dispatch cycle.",
                    "actor": actor_bg,
                    "at": Utc::now().to_rfc3339(),
                    "auto": true,
                    "error": true,
                });
                Some(serde_json::json!([failure_note]))
            };
            if let Err(error) = stage_auto_dispatch_outcome(
                &pool_bg,
                run_id,
                task_id,
                company_id_bg,
                succeeded,
                terminal_note.as_ref(),
            )
            .await
            {
                tracing::error!(target: "hsm_company_automation", %task_id, %run_id, %error, "failed to stage auto-dispatch outcome before terminal finalization");
            }
            if let Err(error) = finalize_auto_dispatch(
                &pool_bg,
                run_id,
                task_id,
                company_id_bg,
                &actor_bg,
                succeeded,
                terminal_note,
            )
            .await
            {
                tracing::error!(target: "hsm_company_automation", %task_id, %run_id, %error, "auto-dispatch terminal ledger transaction failed; reconciliation required");
            }
        });
    }
}

async fn enqueue_sla_escalation_jobs(pool: &PgPool) -> Result<(), sqlx::Error> {
    let rows = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"SELECT id, company_id
           FROM tasks
           WHERE escalate_after IS NOT NULL
             AND escalate_after <= NOW()
             AND state NOT IN ('done','closed','cancelled')
           ORDER BY escalate_after ASC
           LIMIT 50"#,
    )
    .fetch_all(pool)
    .await?;
    for (task_id, company_id) in rows {
        let idem = format!("sla-escalation:{task_id}");
        sqlx::query(
            r#"INSERT INTO automation_jobs
               (company_id, kind, status, payload, idempotency_key, max_attempts, next_run_at)
               VALUES ($1,'sla_escalation','pending',$2,$3,5,NOW())
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({ "task_id": task_id })))
        .bind(idem)
        .execute(pool)
        .await?;
    }
    Ok(())
}

async fn mark_automation_job_done(pool: &PgPool, job_id: Uuid) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        "UPDATE automation_jobs SET status='done', updated_at=NOW() WHERE id=$1 AND status='running'",
    )
    .bind(job_id)
    .execute(pool)
    .await?
    .rows_affected();
    if rows == 1 {
        Ok(())
    } else {
        Err(sqlx::Error::RowNotFound)
    }
}

fn automation_job_retry_decision(
    attempts_completed: i32,
    max_attempts: i32,
) -> company_os_core::step_policy::AttemptDecision {
    use company_os_core::step_policy::{FailureClass, RetryPolicy};

    // Preserve the existing automation ledger schedule: after attempt 1 the
    // first retry waits 2 seconds, then 4, 8, ... capped at 300 seconds. The
    // important change is ownership, not timing: attempt ceiling and backoff
    // now come from the same serializable policy used by authored steps.
    let policy = RetryPolicy {
        max_attempts: max_attempts.max(1) as u32,
        initial_backoff_ms: 2_000,
        max_backoff_ms: 300_000,
        backoff_multiplier: 2.0,
        // The existing ledger retries every job error until the ceiling. Keep
        // that behavior explicit rather than inferring a new classification
        // from free-form error strings in this migration.
        retryable: Some(vec![FailureClass::Transient]),
    };
    policy.decide(
        attempts_completed.max(1) as u32,
        FailureClass::Transient,
        None,
    )
}

#[cfg(test)]
mod automation_job_retry_policy_tests {
    use company_os_core::step_policy::{AttemptDecision, GiveUpReason};

    use super::automation_job_retry_decision;

    #[test]
    fn declared_policy_preserves_the_job_ledger_schedule_and_ceiling() {
        for (attempt, expected_next, expected_backoff_ms) in [
            (1, 2, 2_000),
            (2, 3, 4_000),
            (3, 4, 8_000),
            (9, 10, 300_000),
        ] {
            assert_eq!(
                automation_job_retry_decision(attempt, 20),
                AttemptDecision::Retry {
                    next_attempt: expected_next,
                    backoff_ms: expected_backoff_ms,
                }
            );
        }
        assert_eq!(
            automation_job_retry_decision(5, 5),
            AttemptDecision::GiveUp {
                reason: GiveUpReason::AttemptsExhausted,
            }
        );
    }
}

async fn record_automation_job_failure(
    pool: &PgPool,
    job_id: Uuid,
    company_id: Uuid,
    kind: &str,
    payload: &Value,
    next_attempt: i32,
    max_attempts: i32,
    error: &str,
) -> Result<(), sqlx::Error> {
    use company_os_core::step_policy::AttemptDecision;

    let mut tx = pool.begin().await?;
    let rows = match automation_job_retry_decision(next_attempt, max_attempts) {
        AttemptDecision::GiveUp { .. } => {
            sqlx::query(
                r#"INSERT INTO automation_dead_letters
                   (company_id, job_id, kind, payload, error, attempts)
                   VALUES($1,$2,$3,$4,$5,$6)"#,
            )
            .bind(company_id)
            .bind(job_id)
            .bind(kind)
            .bind(SqlxJson(payload.clone()))
            .bind(error)
            .bind(next_attempt)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"UPDATE automation_jobs
                   SET status='dead_letter', attempts=$2, last_error=$3, updated_at=NOW()
                   WHERE id=$1 AND status='running'"#,
            )
            .bind(job_id)
            .bind(next_attempt)
            .bind(error)
            .execute(&mut *tx)
            .await?
            .rows_affected()
        }
        AttemptDecision::Retry { backoff_ms, .. } => sqlx::query(
            r#"UPDATE automation_jobs
                   SET status='pending', attempts=$2, last_error=$3,
                       next_run_at=NOW()+($4::bigint * INTERVAL '1 millisecond'), updated_at=NOW()
                   WHERE id=$1 AND status='running'"#,
        )
        .bind(job_id)
        .bind(next_attempt)
        .bind(error)
        .bind(backoff_ms as i64)
        .execute(&mut *tx)
        .await?
        .rows_affected(),
    };
    if rows != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    tx.commit().await
}

/// Age after which a claimed automation job that never settled is reclaimed.
///
/// A claim is `pending -> running` with no lease, and only the claiming tick
/// moves a job out of `running`. A crash mid-job therefore left it `running`
/// forever, and its unique idempotency key blocked re-enqueueing it, so an
/// SLA escalation could silently never fire (2026-09-30 teardown, S-4). Ticks
/// run one at a time per process, so a process never reclaims its own live
/// job; the window only has to outlast a job on another replica.
const AUTOMATION_JOB_RUNNING_STALE_SECONDS: i64 = 2 * 3_600;

/// Return automation jobs stuck in `running` past the stale window to the
/// normal failure path: a retry with backoff, or a dead letter once attempts
/// are exhausted. The interrupted run counts as an attempt, so a job that
/// crashes the process every time still ends in the dead-letter table.
async fn reclaim_stale_automation_jobs(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let stale = sqlx::query_as::<_, (Uuid, Uuid, String, SqlxJson<Value>, i32, i32)>(
        r#"SELECT id, company_id, kind, payload, attempts, max_attempts
           FROM automation_jobs
           WHERE status = 'running'
             AND updated_at + make_interval(secs => $1::double precision) < NOW()
           ORDER BY updated_at ASC
           LIMIT 20"#,
    )
    .bind(AUTOMATION_JOB_RUNNING_STALE_SECONDS)
    .fetch_all(pool)
    .await?;
    let mut reclaimed = 0_u64;
    for (job_id, company_id, kind, payload, attempts, max_attempts) in stale {
        match record_automation_job_failure(
            pool,
            job_id,
            company_id,
            &kind,
            &payload.0,
            attempts + 1,
            max_attempts,
            "automation job stopped while running and was reclaimed",
        )
        .await
        {
            Ok(()) => reclaimed += 1,
            // Settled between the scan and the write.
            Err(sqlx::Error::RowNotFound) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(reclaimed)
}

async fn process_due_automation_jobs(pool: &PgPool) -> Result<(), sqlx::Error> {
    match reclaim_stale_automation_jobs(pool).await {
        Ok(0) => {}
        Ok(reclaimed) => tracing::warn!(
            target: "hsm_company_automation",
            reclaimed,
            "automation jobs stuck in running were reclaimed"
        ),
        Err(error) => tracing::warn!(
            target: "hsm_company_automation",
            "automation job reclaim failed: {error}"
        ),
    }
    let jobs = sqlx::query_as::<_, (Uuid, Uuid, String, SqlxJson<Value>, i32, i32)>(
        r#"SELECT id, company_id, kind, payload, attempts, max_attempts
           FROM automation_jobs
           WHERE status = 'pending' AND next_run_at <= NOW()
           ORDER BY next_run_at ASC
           LIMIT 20"#,
    )
    .fetch_all(pool)
    .await?;

    for (job_id, company_id, kind, payload, attempts, max_attempts) in jobs {
        let claimed: Option<bool> = sqlx::query_scalar(
            "UPDATE automation_jobs SET status = 'running', updated_at = NOW() WHERE id = $1 AND status = 'pending' RETURNING true",
        )
        .bind(job_id)
        .fetch_optional(pool)
        .await?;
        if claimed != Some(true) {
            continue;
        }

        let run_res = match kind.as_str() {
            "sla_escalation" => run_sla_escalation_job(pool, company_id, &payload.0).await,
            "trace_router_train" => run_trace_router_train_job(pool, company_id, &payload.0).await,
            _ => Err(format!("unknown automation job kind: {kind}")),
        };

        match run_res {
            Ok(_) => {
                if let Err(error) = mark_automation_job_done(pool, job_id).await {
                    tracing::error!(
                        target: "hsm_company_automation",
                        %job_id,
                        %company_id,
                        %error,
                        "failed to mark automation job done after successful run; job will remain 'running'"
                    );
                }
            }
            Err(e) => {
                let next_attempt = attempts + 1;
                if let Err(error) = record_automation_job_failure(
                    pool,
                    job_id,
                    company_id,
                    &kind,
                    &payload.0,
                    next_attempt,
                    max_attempts,
                    &e,
                )
                .await
                {
                    tracing::error!(
                        target: "hsm_company_automation",
                        %job_id,
                        %company_id,
                        %error,
                        "failed to record automation job failure; job will remain 'running'"
                    );
                }
            }
        }
    }
    Ok(())
}

/// The SLA deadline escalation, as one named seam so the production path and
/// its test raise the identical envelope (bead
/// hsm-doctrine-escalation-envelope-66ki).
///
/// Carries no streak: an elapsed deadline is a single fact, not a run of
/// them, and the envelope constructor refuses a streak on a non-streak
/// reason rather than storing a number that means nothing.
pub(crate) fn sla_escalation_envelope(
    task_id: Uuid,
) -> Result<
    company_os_core::escalation::EscalationEnvelope,
    company_os_core::escalation::EscalationRejection,
> {
    company_os_core::escalation::EscalationEnvelope::new(
        company_os_core::escalation::EscalationSource::TaskSla,
        company_os_core::escalation::EscalationScope::Task,
        &task_id.to_string(),
        company_os_core::escalation::EscalationReason::SlaDeadlineElapsed,
        None,
        None,
        &format!("task:{task_id}"),
        company_os_core::escalation::RequestedAuthority::Pause,
    )
}

async fn run_sla_escalation_job(
    pool: &PgPool,
    company_id: Uuid,
    payload: &Value,
) -> Result<(), String> {
    let Some(task_id) = payload
        .get("task_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return Err("payload.task_id missing".to_string());
    };
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let rows = sqlx::query(
        r#"UPDATE tasks
           SET state = CASE WHEN state = 'open' THEN 'waiting_admin' ELSE state END,
               status_reason = COALESCE(status_reason, 'auto:sla_escalation'),
               updated_at = NOW()
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?
    .rows_affected();
    if rows != 1 {
        return Err("SLA task not found".to_string());
    }
    // The SLA path raises the shared escalation envelope instead of the
    // scheduler-private `{"source":"scheduler"}` payload nothing consumed.
    let payload = sla_escalation_envelope(task_id)
        .map_err(|rejection| rejection.to_string())?
        .to_json();
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1,'automation_worker','sla_escalation','task',$2,$3,'warn','system')"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

async fn run_trace_router_train_job(
    pool: &PgPool,
    company_id: Uuid,
    payload: &Value,
) -> Result<(), String> {
    let export_path = payload
        .get("export_path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "payload.export_path missing".to_string())?;
    let path = std::path::Path::new(export_path);
    if !path.exists() {
        return Err(format!("export file not found: {export_path}"));
    }
    let _version_id =
        trace_router::train_and_propose_from_export(pool, company_id, export_path).await?;
    Ok(())
}

async fn run_auto_revert_checks(pool: &PgPool) -> Result<(), sqlx::Error> {
    let rows = sqlx::query_as::<_, (Uuid, Uuid, Option<f64>, SqlxJson<Value>)>(
        r#"SELECT id, company_id, max_regression_pct::float8 as max_regression_pct, metrics_meta
           FROM improvement_runs
           WHERE status = 'promoted'
           ORDER BY updated_at DESC
           LIMIT 50"#,
    )
    .fetch_all(pool)
    .await?;
    for (run_id, company_id, max_regression, metrics) in rows {
        let threshold = max_regression.unwrap_or(5.0);
        let Some(reason) = promotion_gates::should_auto_revert(&metrics.0, threshold) else {
            continue;
        };
        let mut tx = pool.begin().await?;
        let rows = sqlx::query(
            r#"UPDATE improvement_runs
               SET status = 'reverted', decision_reason = $3, decided_by = 'automation_worker', decided_at = NOW(), updated_at = NOW()
               WHERE id = $1 AND company_id = $2 AND status = 'promoted'"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if rows == 0 {
            // Another reviewer or worker changed the run after the snapshot;
            // do not emit a revert receipt for a transition that did not occur.
            tx.rollback().await?;
            continue;
        }
        sqlx::query(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, decision, severity)
               VALUES ($1,'automation_worker','improvement_auto_revert','improvement_run',$2,$3,'reverted','warn')"#,
        )
        .bind(company_id)
        .bind(run_id.to_string())
        .bind(SqlxJson(json!({
            "reason": reason,
            "metrics": metrics.0,
            "threshold_pct": threshold,
        })))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn get_runtime_activity() -> Json<Value> {
    let snap = crate::runtime_control::activity_snapshot();
    Json(json!({
        "activity": snap,
        "idle_for_ms": crate::runtime_control::idle_for_ms(),
    }))
}

// ── Company dashboard ─────────────────────────────────────────────────────────

pub(super) async fn get_company_dashboard(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let running: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM tasks WHERE company_id=$1 AND state='in_progress'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let stuck: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks t
           WHERE t.company_id=$1 AND t.state='in_progress'
             AND t.updated_at < now() - interval '2 hours'
             AND NOT EXISTS (
                 SELECT 1 FROM agent_runs ar
                 WHERE ar.task_id = t.id AND ar.status = 'running'
             )"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let completed_24h: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks
           WHERE company_id=$1 AND state IN ('done','closed')
             AND updated_at > now() - interval '24 hours'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let needs_human: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks
           WHERE company_id=$1 AND requires_human=true
             AND state NOT IN ('done','closed','cancelled')"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    // Latest goal coverage snapshot
    #[derive(sqlx::FromRow)]
    struct CoverageRow {
        total_tasks: i32,
        tasks_with_goal: i32,
        coverage_pct: f64,
    }
    let coverage = sqlx::query_as::<_, CoverageRow>(
        r#"SELECT total_tasks, tasks_with_goal, coverage_pct::float8
           FROM goal_coverage_stats
           WHERE company_id=$1
           ORDER BY computed_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err_json)?;

    let active_agents: Vec<String> = sqlx::query_scalar::<_, String>(
        r#"SELECT DISTINCT ar.actor FROM agent_runs ar
           WHERE ar.company_id=$1 AND ar.status='running'"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    #[derive(sqlx::FromRow)]
    struct RecentTask {
        id: Uuid,
        title: String,
        state: String,
        updated_at: chrono::DateTime<chrono::Utc>,
    }
    // Same definition as completed_last_24h above: cancellations are not completions.
    let recent = sqlx::query_as::<_, RecentTask>(
        r#"SELECT id, title, state, updated_at
           FROM tasks
           WHERE company_id=$1 AND state IN ('done','closed')
           ORDER BY updated_at DESC LIMIT 5"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    // Tasks overdue (due_at in the past and not done)
    let overdue: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM tasks
           WHERE company_id=$1
             AND due_at IS NOT NULL AND due_at < now()
             AND state NOT IN ('done','closed','cancelled')"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let risk_posture = super::risk_posture::company_posture(pool, company_id)
        .await
        .map(super::risk_posture::RiskPosture::slug)
        .unwrap_or("unknown");

    Ok(Json(json!({
        "service": "company-os",
        "company_id": company_id,
        "risk_posture": risk_posture,
        "running_tasks": running,
        "stuck_tasks": stuck,
        "overdue_tasks": overdue,
        "needs_human": needs_human,
        "completed_last_24h": completed_24h,
        "active_agents": active_agents,
        "goal_coverage": coverage.as_ref().map(|c| json!({
            "total_tasks": c.total_tasks,
            "tasks_with_goal": c.tasks_with_goal,
            "coverage_pct": c.coverage_pct,
        })).unwrap_or(json!(null)),
        "recent_completions": recent.iter().map(|t| json!({
            "id": t.id,
            "title": t.title,
            "state": t.state,
            "updated_at": t.updated_at,
        })).collect::<Vec<_>>(),
        "generated_at": Utc::now(),
    })))
}

/// SSE stream of task events — polls the DB every 2 s and emits new rows.
pub(super) async fn stream_task_events(
    Path(task_id): Path<Uuid>,
    State(st): State<ConsoleState>,
) -> impl IntoResponse {
    use futures_util::stream;
    let pool = match st.company_db.clone() {
        Some(p) => p,
        None => {
            return Sse::new(stream::iter(
                Vec::<Result<Event, std::convert::Infallible>>::new(),
            ))
            .into_response();
        }
    };

    // Each tick emits one SSE event: a JSON array of new rows (or a keep-alive comment).
    let out = stream::unfold(
        (pool, task_id, 0i64),
        |(pool, task_id, after_seq)| async move {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;

            let rows = execution_log::list_after_seq(&pool, task_id, after_seq, 100)
                .await
                .unwrap_or_default();

            let new_after = rows.last().map(|r| r.seq).unwrap_or(after_seq);
            let evt: Result<Event, std::convert::Infallible> = if rows.is_empty() {
                Ok(Event::default().comment("ping"))
            } else {
                let batch: Vec<Value> = rows.iter().map(execution_log::row_to_json).collect();
                let s = serde_json::to_string(&batch).unwrap_or_else(|_| "[]".to_string());
                Ok(Event::default().data(s))
            };
            Some((evt, (pool, task_id, new_after)))
        },
    );

    Sse::new(out)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// Live runtime events for one company. The read principal must belong to
/// `company_id`, and only events stamped with that company at publication
/// are delivered, so one tenant never observes another's tool arguments or
/// model output.
async fn stream_company_runtime_events(
    Path(company_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
) -> Result<
    Sse<impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>>>,
    (StatusCode, Json<Value>),
> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    require_company_read_principal(pool, company_id, &headers).await?;
    let rx = crate::runtime_control::subscribe_completions();
    let out = stream::unfold(rx, move |mut rx| async move {
        let evt = loop {
            match rx.recv().await {
                Ok(evt) if evt.company_id == Some(company_id) => break evt,
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    let mut lagged = crate::runtime_control::CompletionEvent::background_completion(
                        "",
                        false,
                        format!("runtime event stream lagged; {skipped} events were dropped"),
                    );
                    lagged.event_type = "lagged".to_string();
                    lagged.task_key = None;
                    lagged.company_id = Some(company_id);
                    break lagged;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        };
        let json = serde_json::to_string(&evt).unwrap_or_else(|_| "{}".to_string());
        Some((Ok(Event::default().data(json)), rx))
    });
    Ok(Sse::new(out).keep_alive(KeepAlive::default()))
}

async fn runtime_portability_matrix() -> Json<Value> {
    Json(json!({
        "backends": [
            {
                "key": "local",
                "status": "available",
                "isolation": "host process",
                "hibernation": "manual",
                "notes": "Best for local iteration and debugging."
            },
            {
                "key": "docker",
                "status": "available",
                "isolation": "container",
                "hibernation": "manual",
                "notes": "Strong baseline isolation for tenant boundaries."
            },
            {
                "key": "ssh",
                "status": "available",
                "isolation": "remote host",
                "hibernation": "host-managed",
                "notes": "Good for low-cost VPS deployment."
            },
            {
                "key": "daytona",
                "status": "integratable",
                "isolation": "workspace runtime",
                "hibernation": "native",
                "notes": "Supports near-idle cost profile with resume semantics."
            },
            {
                "key": "modal",
                "status": "integratable",
                "isolation": "serverless runtime",
                "hibernation": "native",
                "notes": "Good fit for burst compute and idle-to-zero economics."
            },
            {
                "key": "singularity",
                "status": "integratable",
                "isolation": "containerized runtime",
                "hibernation": "host-managed",
                "notes": "Useful for HPC and controlled enterprise environments."
            }
        ],
        "positioning": {
            "one_person_company": "Prioritize ssh/daytona/modal to keep idle cost low.",
            "enterprise": "Prefer docker/singularity with strict policy and audit controls."
        }
    }))
}

#[derive(sqlx::FromRow, Serialize)]
struct ImprovementRunRow {
    id: Uuid,
    company_id: Uuid,
    title: String,
    scope: String,
    baseline_meta: SqlxJson<Value>,
    candidate_meta: SqlxJson<Value>,
    gate_contract: SqlxJson<Value>,
    metrics_meta: SqlxJson<Value>,
    status: String,
    decision_reason: Option<String>,
    decided_by: Option<String>,
    decided_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct CreateImprovementRunBody {
    title: String,
    scope: String,
    #[serde(default)]
    baseline_meta: Value,
    #[serde(default)]
    candidate_meta: Value,
    #[serde(default)]
    gate_contract: Value,
    #[serde(default)]
    metrics_meta: Value,
}

async fn list_improvement_runs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ImprovementRunRow>(
        r#"SELECT id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                  decision_reason, decided_by, decided_at, created_at::text, updated_at::text
           FROM improvement_runs WHERE company_id = $1 ORDER BY created_at DESC LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(json!({ "runs": rows })))
}

async fn create_improvement_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(company_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateImprovementRunBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.title.trim().is_empty() || body.scope.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"title and scope required"})),
        ));
    }
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("create improvement run", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let row = sqlx::query_as::<_, ImprovementRunRow>(
        r#"INSERT INTO improvement_runs
           (company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status)
           VALUES ($1,$2,$3,$4,$5,$6,$7,'proposed')
           RETURNING id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                     decision_reason, decided_by, decided_at, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.title.trim())
    .bind(body.scope.trim())
    .bind(SqlxJson(body.baseline_meta))
    .bind(SqlxJson(body.candidate_meta))
    .bind(SqlxJson(body.gate_contract))
    .bind(SqlxJson(body.metrics_meta))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "improvement_run_created",
        "improvement_run",
        &row.id.to_string(),
        json!({"title": &row.title, "scope": &row.scope, "status": &row.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("create improvement run", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "run": row }))))
}

#[derive(Deserialize)]
struct DecideImprovementRunBody {
    decision: String,
    #[serde(default, rename = "actor")]
    _actor: String,
    #[serde(default)]
    reason: String,
}

async fn decide_improvement_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(run_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<DecideImprovementRunBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let decision = body.decision.trim().to_ascii_lowercase();
    let next = match decision.as_str() {
        "promote" | "promoted" => "promoted",
        "revert" | "reverted" => "reverted",
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"decision must be promote|revert"})),
            ));
        }
    };
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM improvement_runs WHERE id=$1")
            .bind(run_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"improvement run not found"})),
                )
            })?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("decide improvement run", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| db_err("improvement run human decider lookup failed", error))?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "improvement_decision_refused",
            "improvement_run",
            run_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    let current = sqlx::query_as::<_, ImprovementRunRow>(
        r#"SELECT id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                  decision_reason, decided_by, decided_at, created_at::text, updated_at::text
           FROM improvement_runs WHERE id = $1 AND company_id=$2 FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"improvement run not found"})),
        )
    })?;
    if let Some(k) = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let payload = json!({ "run_id": run_id, "decision": next, "actor": actor });
        let ok = register_idempotency_tx(
            &mut tx,
            current.company_id,
            "improvement_decision",
            k,
            &payload,
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
        if !ok {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"duplicate idempotency key"})),
            ));
        }
    }
    if next == "promoted" {
        let gate = &current.gate_contract.0;
        let metrics = &current.metrics_meta.0;
        let min_samples = gate
            .get("min_eval_samples")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let eval_samples = metrics
            .get("eval_samples")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if eval_samples < min_samples {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: min_eval_samples"})),
            ));
        }
        let max_reg = gate
            .get("max_regression_pct")
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let regression = metrics
            .get("current_regression_pct")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if regression > max_reg {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: regression threshold"})),
            ));
        }
        let requires_reviewer = gate
            .get("high_risk_requires_reviewer")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let risk = current
            .candidate_meta
            .0
            .get("risk_level")
            .and_then(|v| v.as_str())
            .unwrap_or("low")
            .to_ascii_lowercase();
        if requires_reviewer && (risk == "high" || risk == "critical") && actor.trim().is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: reviewer required for high risk"})),
            ));
        }
        if actor.trim().is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"promotion gate failed: actor (verifier) required"})),
            ));
        }
        // The absolute half of the gate. Everything above this point compares
        // the candidate against numbers the proposer supplied — `baseline_meta`
        // at run creation, `metrics.improved` at decision time. The ratchet is
        // the one term in the comparison that the proposer cannot restate.
        let primary_metric =
            promotion_gates::primary_metric_key(&current.gate_contract.0).to_string();
        let ratchet_verdict = match current
            .candidate_meta
            .0
            .get(&primary_metric)
            .and_then(|v| v.as_f64())
        {
            Some(value) => {
                let instrument = quality_ratchet::instrument_for_tx(
                    &mut tx,
                    current.company_id,
                    quality_ratchet::METRIC_IMPROVEMENT_RUN,
                )
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": e.to_string()})),
                    )
                })?;
                quality_ratchet::evaluate_tx(
                    &mut tx,
                    current.company_id,
                    quality_ratchet::METRIC_IMPROVEMENT_RUN,
                    &primary_metric,
                    &instrument,
                    // The relative gate already reads this metric as
                    // higher-is-better (`candidate > baseline` promotes), so the
                    // ratchet must read it the same way or the two disagree.
                    true,
                    value,
                    quality_ratchet::default_tolerance(),
                )
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": e.to_string()})),
                    )
                })?
            }
            None => quality_ratchet::BoundVerdict::Unbounded,
        };
        promotion_gates::require_promotion_evidence(
            &current.baseline_meta.0,
            &current.candidate_meta.0,
            &current.metrics_meta.0,
            &current.gate_contract.0,
            &ratchet_verdict,
        )?;
        if let Some(proposer) = separate_verifier::proposer_from_meta(&current.candidate_meta.0)
            .or_else(|| separate_verifier::proposer_from_meta(&current.metrics_meta.0))
        {
            separate_verifier::require_distinct_verifier(
                actor.trim(),
                &proposer,
                "improvement_run_promote",
            )?;
        }
    }
    let rationale = if body.reason.trim().is_empty() {
        if next == "promoted" {
            format!("Promoted run '{}' after gates passed.", current.title)
        } else {
            format!(
                "Reverted run '{}' due to risk/performance decision.",
                current.title
            )
        }
    } else {
        body.reason.trim().to_string()
    };
    let row = sqlx::query_as::<_, ImprovementRunRow>(
        r#"UPDATE improvement_runs
           SET status = $2, decision_reason = $3, decided_by = $4, decided_at = NOW(), updated_at = NOW()
           WHERE id = $1 AND company_id=$5
           RETURNING id, company_id, title, scope, baseline_meta, candidate_meta, gate_contract, metrics_meta, status,
                     decision_reason, decided_by, decided_at, created_at::text, updated_at::text"#,
    )
    .bind(run_id)
    .bind(next)
    .bind(rationale)
    .bind(&actor)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(run) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"improvement run not found"})),
        ));
    };
    let receipt_payload = super::work_package_governance::with_governance(
        json!({
            "status": &run.status,
            "reason": &run.decision_reason,
            "human_authority": {
                "principal_token_id":human_authority.token_id,
                "membership_id":human_authority.membership_id,
                "human_identity_id":human_authority.human_identity_id,
                "role":human_authority.role,
            },
        }),
        &governance,
    );
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, decision, severity, origin)
           VALUES ($1,$2,'improvement_decision','improvement_run',$3,$4,$5,'info','system')"#,
    )
    .bind(run.company_id)
    .bind(&actor)
    .bind(run.id.to_string())
    .bind(SqlxJson(receipt_payload))
    .bind(run.status.clone())
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("improvement decision receipt", e))?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("improvement decision was ambiguous: {error}") })),
        )
    })?;
    // A promoted candidate is a demonstrated level, so it sets the bar the next
    // promotion has to clear. `observe` only ever moves the bound toward better.
    if run.status == "promoted" {
        let primary_metric = promotion_gates::primary_metric_key(&run.gate_contract.0).to_string();
        if let Some(value) = run
            .candidate_meta
            .0
            .get(&primary_metric)
            .and_then(|v| v.as_f64())
        {
            if let Err(e) = quality_ratchet::observe(
                pool,
                run.company_id,
                quality_ratchet::METRIC_IMPROVEMENT_RUN,
                &primary_metric,
                true,
                value,
                None,
                json!({ "source": "improvement_run", "run_id": run.id }),
            )
            .await
            {
                tracing::warn!(
                    target: "hsm.quality_ratchet",
                    run_id = %run.id, error = %e,
                    "failed to record promoted candidate as a demonstrated level"
                );
            }
        }
    }
    Ok(Json(json!({ "run": run })))
}

#[derive(sqlx::FromRow, Serialize)]
struct ContractVersionRow {
    id: Uuid,
    contract_id: String,
    version: String,
    status: String,
    schema: SqlxJson<Value>,
    created_at: String,
}

#[derive(Deserialize)]
struct CreateContractVersionBody {
    contract_id: String,
    version: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    schema: Value,
}

#[derive(Deserialize)]
struct PatchContractVersionStatusBody {
    status: String,
}

async fn list_contract_versions(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ContractVersionRow>(
        r#"SELECT id, contract_id, version, status, schema, created_at::text
           FROM onboarding_contract_versions
           ORDER BY contract_id, created_at DESC"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({ "versions": rows })))
}

async fn create_contract_version(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CreateContractVersionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let cid = body.contract_id.trim();
    let ver = body.version.trim();
    if cid.is_empty() || ver.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"contract_id and version required"})),
        ));
    }
    let status = body
        .status
        .as_deref()
        .unwrap_or("active")
        .trim()
        .to_ascii_lowercase();
    if !matches!(status.as_str(), "active" | "deprecated" | "sunset") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"status must be active|deprecated|sunset"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("create global contract version", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row = sqlx::query_as::<_, ContractVersionRow>(
        r#"INSERT INTO onboarding_contract_versions (contract_id, version, status, schema)
           VALUES ($1,$2,$3,$4)
           RETURNING id, contract_id, version, status, schema, created_at::text"#,
    )
    .bind(cid)
    .bind(ver)
    .bind(status)
    .bind(SqlxJson(body.schema))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        admission.company_id,
        &actor,
        "global_contract_version_created",
        "onboarding_contract_version",
        &row.id.to_string(),
        json!({"contract_id": &row.contract_id, "version": &row.version, "status": &row.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("create global contract version", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "version": row }))))
}

async fn patch_contract_version_status(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(version_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PatchContractVersionStatusBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let next = body.status.trim().to_ascii_lowercase();
    if !matches!(next.as_str(), "active" | "deprecated" | "sunset") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"status must be active|deprecated|sunset"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("update global contract version", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row = sqlx::query_as::<_, ContractVersionRow>(
        r#"UPDATE onboarding_contract_versions
           SET status = $2
           WHERE id = $1
           RETURNING id, contract_id, version, status, schema, created_at::text"#,
    )
    .bind(version_id)
    .bind(next)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let Some(v) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"contract version not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        admission.company_id,
        &actor,
        "global_contract_version_status_updated",
        "onboarding_contract_version",
        &v.id.to_string(),
        json!({"contract_id": &v.contract_id, "version": &v.version, "status": &v.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("update global contract version", e))?;
    Ok(Json(json!({ "version": v })))
}

#[derive(sqlx::FromRow, Serialize)]
struct ConnectorPresetRow {
    id: Uuid,
    vertical: String,
    connector_provider: String,
    allowed_actions: SqlxJson<Value>,
    blocked_actions: SqlxJson<Value>,
    created_at: String,
}

#[derive(Deserialize)]
struct UpsertConnectorPresetBody {
    vertical: String,
    connector_provider: String,
    #[serde(default)]
    allowed_actions: Value,
    #[serde(default)]
    blocked_actions: Value,
}

async fn list_connector_presets(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ConnectorPresetRow>(
        r#"SELECT id, vertical, connector_provider, allowed_actions, blocked_actions, created_at::text
           FROM connector_permission_presets
           ORDER BY vertical, connector_provider"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(json!({ "presets": rows })))
}

async fn upsert_connector_preset(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<UpsertConnectorPresetBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let vertical = body.vertical.trim().to_ascii_lowercase();
    let provider = body.connector_provider.trim().to_ascii_lowercase();
    if vertical.is_empty() || provider.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"vertical and connector_provider required"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("upsert global connector preset", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_ANY,
    )
    .await?;
    let row = sqlx::query_as::<_, ConnectorPresetRow>(
        r#"INSERT INTO connector_permission_presets (vertical, connector_provider, allowed_actions, blocked_actions)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (vertical, connector_provider) DO UPDATE
           SET allowed_actions = EXCLUDED.allowed_actions,
               blocked_actions = EXCLUDED.blocked_actions
           RETURNING id, vertical, connector_provider, allowed_actions, blocked_actions, created_at::text"#,
    )
    .bind(vertical)
    .bind(provider)
    .bind(SqlxJson(body.allowed_actions))
    .bind(SqlxJson(body.blocked_actions))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        admission.company_id,
        &actor,
        "global_connector_preset_upserted",
        "connector_permission_preset",
        &row.id.to_string(),
        json!({"vertical": &row.vertical, "connector_provider": &row.connector_provider}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("upsert global connector preset", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "preset": row }))))
}

#[derive(sqlx::FromRow, Serialize)]
struct GoLiveChecklistRow {
    id: Uuid,
    company_id: Uuid,
    item_key: String,
    item_label: String,
    required: bool,
    completed: bool,
    completed_by: Option<String>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
    notes: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct PostGoLiveChecklistBody {
    item_key: String,
    item_label: String,
    #[serde(default)]
    required: Option<bool>,
    #[serde(default)]
    notes: Option<String>,
}

async fn list_go_live_checklist(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"SELECT id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                  created_at::text, updated_at::text
           FROM company_go_live_checklists
           WHERE company_id = $1
           ORDER BY required DESC, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(json!({ "checklist": rows })))
}

async fn post_go_live_checklist_item(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PostGoLiveChecklistBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.item_key.trim().is_empty() || body.item_label.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"item_key and item_label required"})),
        ));
    }
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let row = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"INSERT INTO company_go_live_checklists
           (company_id, item_key, item_label, required, notes)
           VALUES ($1,$2,$3,$4,$5)
           ON CONFLICT (company_id, item_key) DO UPDATE
           SET item_label = EXCLUDED.item_label,
               required = EXCLUDED.required,
               notes = EXCLUDED.notes,
               updated_at = NOW()
           RETURNING id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.item_key.trim())
    .bind(body.item_label.trim())
    .bind(body.required.unwrap_or(true))
    .bind(body.notes.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "go_live_checklist_item_upserted",
        "go_live_checklist",
        &row.id.to_string(),
        json!({
            "item_key": &row.item_key,
            "item_label": &row.item_label,
            "required": row.required,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "item": row }))))
}

#[derive(Deserialize)]
struct CompleteGoLiveChecklistBody {
    #[serde(default, rename = "actor")]
    _actor: String,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
struct SeedGoLiveChecklistBody {
    vertical: String,
    #[serde(default, rename = "actor")]
    _actor: String,
}

async fn complete_go_live_checklist_item(
    State(st): State<ConsoleState>,
    Path(item_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CompleteGoLiveChecklistBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM company_go_live_checklists WHERE id=$1")
            .bind(item_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"checklist item not found"})),
                )
            })?;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
    })?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_POLICY).await?;
    let row = sqlx::query_as::<_, GoLiveChecklistRow>(
        r#"UPDATE company_go_live_checklists
           SET completed = true,
               completed_by = $2,
               completed_at = NOW(),
               notes = CASE WHEN $3 = '' THEN notes ELSE $3 END,
               updated_at = NOW()
           WHERE id = $1 AND company_id=$4
           RETURNING id, company_id, item_key, item_label, required, completed, completed_by, completed_at, notes,
                     created_at::text, updated_at::text"#,
    )
    .bind(item_id)
    .bind(&actor)
    .bind(body.notes.trim())
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(item) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"checklist item not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "go_live_checklist_item_completed",
        "go_live_checklist",
        &item.id.to_string(),
        json!({
            "item_key": &item.item_key,
            "completed": item.completed,
            "notes": &item.notes,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("checklist completion was ambiguous: {error}")})),
        )
    })?;
    Ok(Json(json!({ "item": item })))
}

fn go_live_template(vertical: &str) -> Vec<(&'static str, &'static str)> {
    match vertical.trim().to_ascii_lowercase().as_str() {
        "ecommerce" => vec![
            (
                "contracts_signed",
                "Customer terms and refund policy approved",
            ),
            (
                "refund_guardrail",
                "Refund thresholds and approvers configured",
            ),
            (
                "channel_integrations",
                "Shopify/helpdesk/email connectors verified",
            ),
            ("handoff_queue_ready", "Handoff review queue staffed"),
        ],
        "property_management" => vec![
            (
                "legal_escalation",
                "Legal/fair-housing escalation path approved",
            ),
            (
                "maintenance_sla",
                "Emergency/standard maintenance SLA configured",
            ),
            (
                "tenant_comms_policy",
                "Tenant communication templates approved",
            ),
            (
                "incident_runbook",
                "Incident and escalation runbook reviewed",
            ),
        ],
        _ => vec![
            (
                "owner_signoff",
                "Owner sign-off on policy and risk settings",
            ),
            ("approval_matrix", "Approval matrix configured and tested"),
            ("connector_smoke_test", "Core connectors smoke-tested"),
            (
                "ops_oncall",
                "Admin on-call and escalation contact assigned",
            ),
        ],
    }
}

async fn seed_go_live_checklist(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(company_id): Path<Uuid>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SeedGoLiveChecklistBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("seed go-live checklist", e))?;
    lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let items = go_live_template(&body.vertical);
    for (key, label) in items {
        sqlx::query(
            r#"INSERT INTO company_go_live_checklists (company_id, item_key, item_label, required)
               VALUES ($1,$2,$3,true)
               ON CONFLICT (company_id, item_key) DO NOTHING"#,
        )
        .bind(company_id)
        .bind(key)
        .bind(label)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("seed go-live checklist", e))?;
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "go_live_checklist_seed",
        "company",
        &company_id.to_string(),
        json!({ "vertical": body.vertical }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("seed go-live checklist", e))?;
    list_go_live_checklist(State(st), Path(company_id)).await
}

/// Single read model for workspace Intelligence: Postgres company_os only (goals + tasks + spend + workforce + workflow signals).
pub(super) fn db_err_json(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

pub(super) struct LoadedOpsOverview {
    pub(super) path: Option<String>,
    pub(super) error: Option<String>,
    pub(super) summary: Value,
    pub(super) org: Value,
    pub(super) heartbeats: Value,
    pub(super) tickets: Value,
    pub(super) config: Option<crate::personal::ops_config::OperationsConfig>,
    /// True only when a config file was found but failed to parse or
    /// validate (as opposed to no hsmii_home / no config file at all, which
    /// is a legitimate "no budget policy configured" state). Callers that
    /// gate hard-stop enforcement on `config` must fail closed on this flag
    /// instead of silently treating a broken config the same as "no config".
    pub(super) config_load_failed: bool,
}

pub(super) fn load_company_ops_overview(hsmii_home: Option<&str>) -> LoadedOpsOverview {
    let Some(home_str) = hsmii_home.map(str::trim).filter(|s| !s.is_empty()) else {
        return LoadedOpsOverview {
            path: None,
            error: Some("company has no hsmii_home configured".to_string()),
            summary: Value::Null,
            org: Value::Null,
            heartbeats: Value::Null,
            tickets: Value::Null,
            config: None,
            config_load_failed: false,
        };
    };
    let home = StdPath::new(home_str);
    let path = resolve_ops_config_path(home);
    let path_string = path.display().to_string();
    if !path.is_file() {
        return LoadedOpsOverview {
            path: Some(path_string),
            error: Some("operations config not found".to_string()),
            summary: Value::Null,
            org: Value::Null,
            heartbeats: Value::Null,
            tickets: Value::Null,
            config: None,
            config_load_failed: false,
        };
    }
    match load_ops_config(&path).and_then(|cfg| {
        cfg.validate()?;
        Ok(cfg)
    }) {
        Ok(cfg) => LoadedOpsOverview {
            path: Some(path_string),
            error: None,
            summary: cfg.summary_without_tickets(),
            org: serde_json::to_value(&cfg.org).unwrap_or(Value::Null),
            heartbeats: serde_json::to_value(&cfg.heartbeats).unwrap_or(Value::Null),
            tickets: serde_json::to_value(&cfg.tickets).unwrap_or(Value::Null),
            config: Some(cfg),
            config_load_failed: false,
        },
        Err(e) => LoadedOpsOverview {
            path: Some(path_string),
            error: Some(e.to_string()),
            summary: Value::Null,
            org: Value::Null,
            heartbeats: Value::Null,
            tickets: Value::Null,
            config: None,
            config_load_failed: true,
        },
    }
}

pub(crate) async fn enforce_runtime_budget_stop(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<super::spend_identity::ResolvedSpendAgent, (StatusCode, Json<Value>)> {
    let resolved = super::spend_identity::resolve_active_spend_agent(pool, company_id, agent_ref)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
    let Some(identity) = resolved else {
        super::control_liveness::stamp_fire_and_forget(
            pool,
            company_id,
            super::control_liveness::CONTROL_ACTOR_IDENTITY_GATE,
        )
        .await;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "active company agent identity is required for hard budget admission",
                "code": "active_agent_identity_required",
                "agent_ref": agent_ref,
            })),
        ));
    };
    paperclip_parity::enforce_resolved_agent_monthly_budget(pool, company_id, &identity).await?;

    let company_home: Option<String> =
        sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
            .flatten();
    let ops = load_company_ops_overview(company_home.as_deref());
    if ops.config_load_failed {
        tracing::error!(
            target: "hsm_company_budget",
            %company_id,
            error = ops.error.as_deref().unwrap_or("unknown"),
            "operations budget config failed to load or validate; hard-stop enforcement blocked"
        );
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "operations budget config invalid; execution blocked" })),
        ));
    }
    let Some(cfg) = ops.config else {
        return Ok(identity);
    };
    if cfg.budgets.is_empty() {
        return Ok(identity);
    }
    let (spend_total, spend_by_role, unresolved_agent_spend_events) =
        runtime_budget_usage(pool, company_id)
            .await
            .map_err(|error| {
                tracing::error!(
                    target: "hsm_company_budget",
                    %company_id,
                    %error,
                    "hard-stop budget usage query failed"
                );
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "budget usage unavailable; execution blocked" })),
                )
            })?;
    if unresolved_agent_spend_events > 0
        && cfg.budgets.iter().any(|budget| {
            budget.hard_stop
                && budget.cap_monthly > 0.0
                && matches!(budget.scope, BudgetScope::Role)
                && budget.role_id.as_deref() == Some(identity.role.as_str())
        })
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "agent budget identity is unresolved; governed reconciliation required",
                "code": "agent_spend_identity_unresolved",
                "company_agent_id": identity.id,
                "agent_ref": identity.name,
                "unresolved_events": unresolved_agent_spend_events,
            })),
        ));
    }
    for budget in cfg.budgets {
        if !budget.hard_stop || budget.cap_monthly <= 0.0 {
            continue;
        }
        let usage = match budget.scope {
            BudgetScope::Company => Some(spend_total),
            BudgetScope::Role => budget.role_id.as_ref().and_then(|rid| {
                if rid == &identity.role {
                    spend_by_role.iter().find_map(|(role_id, amount)| {
                        (role_id == &identity.role).then_some(*amount)
                    })
                } else {
                    None
                }
            }),
        };
        if let Some(used) = usage {
            if used >= budget.cap_monthly {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "hard_stop budget exceeded",
                        "budget_id": budget.id,
                        "scope": budget.scope,
                        "role_id": budget.role_id,
                        "usage_usd": used,
                        "cap_monthly_usd": budget.cap_monthly,
                        "company_agent_id": identity.id,
                        "agent_ref": identity.name,
                    })),
                ));
            }
        }
    }
    Ok(identity)
}

async fn runtime_budget_usage(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(f64, Vec<(String, f64)>, i64), sqlx::Error> {
    let spend_total: f64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(amount), 0)::float8
           FROM spend_events
           WHERE company_id = $1
             AND created_at >= date_trunc('month', now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let spend_by_role: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT agent.role, COALESCE(SUM(event.amount), 0)::float8
           FROM spend_events event
           JOIN company_agents agent
             ON agent.company_id=event.company_id AND agent.id=event.company_agent_id
           WHERE event.company_id = $1
             AND event.created_at >= date_trunc('month', now())
           GROUP BY agent.role
           ORDER BY agent.role"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let unresolved_agent_spend_events: i64 = sqlx::query_scalar(
        r#"SELECT count(*)::bigint
           FROM spend_events
           WHERE company_id=$1 AND company_agent_id IS NULL
             AND agent_ref IS NOT NULL AND btrim(agent_ref)<>''
             AND created_at >= date_trunc('month',now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    Ok((spend_total, spend_by_role, unresolved_agent_spend_events))
}

pub(super) struct AuditSummary {
    pub(super) available: bool,
    pub(super) payload: Value,
}

/// Company audit summary read from Company OS records only.
///
/// It used to aggregate `<hsmii_home>/memory/task_trail.jsonl`, a file the
/// agent home shares across every company. Company turns are recorded per run
/// in Postgres (`agent_runs`, `task_events` tool receipts), so the summary is
/// computed there and never mixes in another company's or a personal turn.
pub(super) async fn load_company_audit_summary(pool: &PgPool, company_id: Uuid) -> AuditSummary {
    let row: Result<(i64, i64, i64), sqlx::Error> = sqlx::query_as(
        r#"SELECT
             (SELECT count(*)::bigint FROM agent_runs
               WHERE company_id = $1 AND started_at >= now() - interval '30 days'),
             (SELECT count(*)::bigint FROM task_events
               WHERE company_id = $1 AND event_type = 'tool_complete'
                 AND created_at >= now() - interval '30 days'),
             (SELECT count(*)::bigint FROM task_events
               WHERE company_id = $1 AND event_type = 'tool_complete'
                 AND payload->>'success' = 'false'
                 AND created_at >= now() - interval '30 days')"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await;
    match row {
        Ok((runs, tool_calls, failed_tool_calls)) => AuditSummary {
            available: true,
            payload: json!({
                "source": "company_os",
                "window_days": 30,
                "runs": runs,
                "tool_calls": tool_calls,
                "failed_tool_calls": failed_tool_calls,
            }),
        },
        Err(error) => AuditSummary {
            available: false,
            payload: json!({ "source": "company_os", "error": error.to_string() }),
        },
    }
}

#[cfg(test)]
mod company_health_supervision_tests {
    use super::super::http_companies::company_health;
    use super::*;

    #[tokio::test]
    async fn company_health_exposes_worker_supervision_without_postgres() {
        let home = tempfile::tempdir().expect("health test home");
        let state = ConsoleState::new(home.path().to_path_buf(), None);
        let (status, Json(health)) = company_health(State(state)).await;
        // No ledger means the probe must fail, whatever the body says.
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(health["probe_ok"], false);
        assert_eq!(health["postgres_configured"], false);
        assert_eq!(
            health["worker_supervision"]["schema"],
            "hsm.worker_supervision.v3"
        );
        assert!(health["worker_supervision"]["observed_at"].is_string());
        assert!(health["worker_supervision"]["status"].is_string());
        assert!(health["worker_supervision"]["healthy"].is_boolean());
        assert_eq!(
            health["worker_supervision"]["policy"]["schema"],
            "hsm.worker_supervision.policy.v1"
        );
        assert!(health["worker_supervision"]["failing_workers"].is_array());
        assert!(health["worker_supervision"]["reasons"].is_array());
        assert!(health["worker_supervision"]["workers"].is_object());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_audit_counts_only_that_companys_run_records(pool: PgPool) {
        let mut seeded = Vec::new();
        for slug in ["audit-scope-a", "audit-scope-b"] {
            let company_id: Uuid = sqlx::query_scalar(
                "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
            )
            .bind(slug)
            .fetch_one(&pool)
            .await
            .expect("seed company");
            let task_id: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Audit','in_progress',1) RETURNING id",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("seed task");
            seeded.push((company_id, task_id));
        }
        let (company_a, task_a) = seeded[0];
        let (company_b, task_b) = seeded[1];
        let mut tx = pool.begin().await.expect("begin");
        for (company_id, task_id, success) in [
            (company_a, task_a, true),
            (company_a, task_a, false),
            (company_b, task_b, true),
            (company_b, task_b, true),
            (company_b, task_b, false),
        ] {
            crate::company_os::execution_log::append_tx(
                &mut tx,
                task_id,
                company_id,
                "tool_complete",
                "worker-test",
                json!({ "tool_name": "read", "success": success }),
            )
            .await
            .expect("seed tool receipt");
        }
        tx.commit().await.expect("commit receipts");

        let audit = load_company_audit_summary(&pool, company_a).await;
        assert!(audit.available, "{}", audit.payload);
        assert_eq!(audit.payload["source"], "company_os");
        assert_eq!(
            audit.payload["tool_calls"], 2,
            "company B's receipts never count toward company A: {}",
            audit.payload
        );
        assert_eq!(audit.payload["failed_tool_calls"], 1, "{}", audit.payload);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn native_reclaimer_selects_only_expired_leased_native_runs(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('native-reclaimer-selection','Native reclaimer') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let expired_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Expired','in_progress',1,'original-worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed expired task");
        let live_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Live','in_progress',2,'live-worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed live task");
        for (task_id, session, lease_offset) in [
            (expired_task_id, "expired-session", "-1 second"),
            (live_task_id, "live-session", "5 minutes"),
        ] {
            let generation = Uuid::new_v4();
            sqlx::query(
                r#"INSERT INTO agent_runs(
                     company_id,task_id,external_system,status,meta,native_session_id,
                     worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at)
                   VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3::text),
                          $4,$3,now()+$5::interval,now())"#,
            )
            .bind(company_id)
            .bind(task_id)
            .bind(generation)
            .bind(session)
            .bind(lease_offset)
            .execute(&pool)
            .await
            .expect("seed leased run");
        }

        let candidates = expired_native_worker_candidates(&pool, 8)
            .await
            .expect("scan expired native workers");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].task_id, expired_task_id);
        assert_eq!(candidates[0].company_id, company_id);
        assert_eq!(candidates[0].actor, "original-worker");
    }
}

#[cfg(test)]
mod verified_turn_context_tests {
    use super::*;
    use crate::company_os::work_package_governance::{governance_context_tx, SCOPE_TOOLS};

    #[test]
    fn owner_context_gets_known_scopes_without_wildcard() {
        let context = verified_turn_context_from_governance(
            "owner",
            &json!({
                "identity": {"role": "owner", "status": "active", "model_backed": false},
                "delegation": {"mode": "unscoped_bearer"},
                "principal_token_id": "token-1"
            }),
            false,
            true,
        );
        assert!(context
            .principal
            .scopes
            .contains(&"company_os:tasks".to_string()));
        assert!(!context.principal.scopes.contains(&"*".to_string()));
        assert_eq!(context.principal.token_id.as_deref(), Some("token-1"));
        assert!(context.principal.on_behalf_of.is_none());
    }

    #[test]
    fn owner_admin_scopes_require_an_active_human_backed_identity() {
        for (label, identity) in [
            (
                "model-backed admin",
                json!({"role": "admin", "status": "active", "model_backed": true}),
            ),
            (
                "paused owner",
                json!({"role": "owner", "status": "paused", "model_backed": false}),
            ),
            (
                "projection without model_backed",
                json!({"role": "owner", "status": "active"}),
            ),
        ] {
            let context = verified_turn_context_from_governance(
                "agent",
                &json!({"identity": identity, "delegation": {"mode": "unscoped_bearer"}}),
                false,
                true,
            );
            assert!(
                context.principal.scopes.is_empty(),
                "{label} must not receive the owner/admin scope catalog, got {:?}",
                context.principal.scopes
            );
        }
    }

    /// AG-3 through the real projection: the identity `governance_context_tx`
    /// stamps for a model-backed admin yields no scopes, and the same agent
    /// with its adapter cleared receives the owner/admin catalog.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn model_backed_admin_turn_context_gets_no_owner_admin_scopes(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ag3-turn-context','AG-3 turn context') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'model-admin','admin','active','claude_code')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed model-backed admin");

        async fn scopes_for(pool: &sqlx::PgPool, company_id: Uuid) -> (Value, Vec<String>) {
            let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
                .await
                .expect("tenant transaction");
            let governance =
                governance_context_tx(&mut tx, company_id, "model-admin", SCOPE_TOOLS, None)
                    .await
                    .expect("governance projection");
            tx.rollback().await.expect("rollback projection");
            let context =
                verified_turn_context_from_governance("model-admin", &governance, false, true);
            (governance, context.principal.scopes)
        }

        let (governance, scopes) = scopes_for(&pool, company_id).await;
        assert_eq!(governance["identity"]["role"], json!("admin"));
        assert_eq!(governance["identity"]["model_backed"], json!(true));
        assert!(
            scopes.is_empty(),
            "a model-backed admin must not receive owner/admin scopes, got {scopes:?}"
        );

        // Positive control: the same row, human-backed, passes the gate.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND name='model-admin'")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("clear adapter");
        let (governance, scopes) = scopes_for(&pool, company_id).await;
        assert_eq!(governance["identity"]["model_backed"], json!(false));
        assert!(
            scopes.contains(&SCOPE_TOOLS.to_string()),
            "a human-backed admin receives the owner/admin catalog, got {scopes:?}"
        );
    }

    #[test]
    fn delegated_context_is_narrow_and_stamps_grantor() {
        let context = verified_turn_context_from_governance(
            "worker",
            &json!({
                "identity": {"role": "worker"},
                "delegation": {
                    "mode": "delegated",
                    "action_scope": "company_os:memory",
                    "grantor": "owner"
                }
            }),
            false,
            true,
        );
        assert_eq!(
            context.principal.scopes,
            vec!["company_os:memory".to_string()]
        );
        assert_eq!(context.principal.on_behalf_of.as_deref(), Some("owner"));
    }
}

#[cfg(test)]
mod goal_coverage_tests {
    use super::upsert_goal_coverage;
    use sqlx::PgPool;
    use uuid::Uuid;

    /// Repeated KPI ticks refresh ONE row per company instead of appending or
    /// warning on the unique constraint.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn kpi_tick_refreshes_a_single_snapshot_row(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'KPI Co', '/tmp/kpi', '{}')
               RETURNING id"#,
        )
        .bind(format!("kpi-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .expect("company");

        upsert_goal_coverage(&pool, company_id, 10, 4, 40.0)
            .await
            .expect("first tick");
        upsert_goal_coverage(&pool, company_id, 12, 9, 75.0)
            .await
            .expect("second tick refreshes in place");

        let (rows, total, pct): (i64, i32, f64) = sqlx::query_as(
            r#"SELECT COUNT(*), MAX(total_tasks), MAX(coverage_pct::float8)
               FROM goal_coverage_stats WHERE company_id = $1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("snapshot row");
        assert_eq!(rows, 1, "exactly one live snapshot per company");
        assert_eq!(total, 12);
        assert!((pct - 75.0).abs() < f64::EPSILON);
    }
}

#[cfg(test)]
pub(super) mod centralized_mutation_admission_tests {
    #[cfg(all(feature = "self-improvement", feature = "decision-calibration"))]
    pub(in crate::company_os) mod training_dataset_http_tests {
        include!("training_datasets/http_test.rs");
    }

    use super::super::work_package_governance::{
        hash_principal_token, PRINCIPAL_TOKEN_HEADER, SCOPE_MEMORY,
    };
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    pub(in crate::company_os) async fn seed_company(
        pool: &PgPool,
        slug: &str,
    ) -> (Uuid, String, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .unwrap();
        let token = bootstrap["principal_token"].as_str().unwrap().to_string();
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, token, owner_id)
    }

    fn principal_headers(token: &str, company_id: Option<Uuid>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        if let Some(company_id) = company_id {
            headers.insert(
                PRINCIPAL_COMPANY_HEADER,
                company_id.to_string().parse().unwrap(),
            );
        }
        headers
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn sensitive_reads_require_company_identity_or_verified_platform(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        let bearer = "market-review-transport-bearer";
        let platform_token = "market-review-platform-principal-token-32";
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", bearer);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        std::env::set_var(PLATFORM_PRINCIPAL_TOKEN_ENV, platform_token);
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "market-review-platform");
        let (company_id, owner_token, _) = seed_company(&pool, "sensitive-read-owner").await;
        let (_, foreign_token, _) = seed_company(&pool, "sensitive-read-foreign").await;
        let state = ConsoleState::new(std::path::PathBuf::from("/tmp/sensitive-read"), Some(pool));
        for suffix in ["goals", "memory", "memory/export.md", "gateway/outbox"] {
            for (token, expected) in [
                (None, StatusCode::UNAUTHORIZED),
                (Some(owner_token.as_str()), StatusCode::OK),
                (Some(foreign_token.as_str()), StatusCode::UNAUTHORIZED),
                (Some(platform_token), StatusCode::OK),
            ] {
                let mut request = Request::builder()
                    .uri(format!("/api/company/companies/{company_id}/{suffix}"))
                    .header("authorization", format!("Bearer {bearer}"));
                if let Some(token) = token {
                    request = request.header(PRINCIPAL_TOKEN_HEADER, token);
                }
                let response = crate::console::console_router(state.clone())
                    .oneshot(request.body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    expected,
                    "{suffix}: company read authorization"
                );
            }
        }
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn companion_history_admits_tools_only_delegation(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "companion-test-transport");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, _, owner_id) = seed_company(&pool, "companion-tools-only").await;
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'companion-worker','worker','active') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsmp_companion_tools_only_worker_token";
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'companion-worker',$2,'owner','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(token)).bind(worker_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_delegations (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'owner','companion-worker',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id).bind(super::super::work_package_governance::SCOPE_TOOLS)
            .bind(owner_id).bind(worker_id).execute(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/companion-tools-only"),
            Some(pool),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/companion-history"
                    ))
                    .header("authorization", "Bearer companion-test-transport")
                    .header(PRINCIPAL_TOKEN_HEADER, token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"operation":"load", "companion_agent_id":worker_id}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "tools-only grant must open companion history without wildcard authority"
        );
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn centralized_admission_binds_token_company_and_scope_without_preflight_receipt(
        pool: PgPool,
    ) {
        let (company_id, owner_token, owner_id) = seed_company(&pool, "central-admission").await;
        let (foreign_id, _, _) = seed_company(&pool, "central-admission-foreign").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let task_path = format!("/api/company/companies/{company_id}/tasks/example");

        let missing = admit_company_mutation(&state, &HeaderMap::new(), &Method::PATCH, &task_path)
            .await
            .unwrap_err();
        assert_eq!(missing.0, StatusCode::UNAUTHORIZED);

        let foreign_path = format!("/api/company/companies/{foreign_id}/tasks/example");
        let foreign = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(company_id)),
            &Method::PATCH,
            &foreign_path,
        )
        .await
        .unwrap_err();
        assert_eq!(foreign.0, StatusCode::FORBIDDEN);
        let mismatched_binding = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(foreign_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap_err();
        assert_eq!(mismatched_binding.0, StatusCode::FORBIDDEN);

        let owner_admission = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(company_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(owner_admission.company_id, company_id);

        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'scoped-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_token = "hsmp_central_admission_worker_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'scoped-worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(worker_token))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','scoped-worker',$2,now()+interval '1 hour',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(SCOPE_MEMORY)
        .bind(owner_id)
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let wrong_scope = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap_err();
        assert_eq!(wrong_scope.0, StatusCode::FORBIDDEN);
        let memory_path = format!("/api/company/companies/{company_id}/memory/items");
        let memory_admission = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::POST,
            &memory_path,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(memory_admission.company_id, company_id);

        sqlx::query(
            "UPDATE company_delegations SET action_scope=$2 WHERE company_id=$1 AND grantee='scoped-worker'",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .execute(&pool)
        .await
        .unwrap();
        let agent_path = format!("/api/company/companies/{company_id}/agents/{worker_id}");
        assert_eq!(
            mutation_scope(&agent_path),
            super::super::work_package_governance::SCOPE_POLICY,
            "workforce role mutations require policy authority"
        );
        // Snapshot every governance event for this company, not one action name. The previous
        // assertion counted `mutation_admission_granted`, which nothing in the tree writes, so it
        // could not have detected the preflight starting to emit a receipt under any name.
        let events_before: i64 =
            sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let role_escalation = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::PATCH,
            &agent_path,
        )
        .await
        .unwrap_err();
        assert_eq!(role_escalation.0, StatusCode::FORBIDDEN);
        let task_admission = admit_company_mutation(
            &state,
            &principal_headers(worker_token, Some(company_id)),
            &Method::PATCH,
            &task_path,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(task_admission.company_id, company_id);

        let events_after: i64 =
            sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            events_after, events_before,
            "admission preflight must record no governance event, under any action name"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn global_control_plane_requires_configured_platform_principal(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        let (company_id, owner_token, _) = seed_company(&pool, "central-global-authority").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );

        // An untouched fresh tenant owner has every tenant scope but no
        // authority over non-tenant control-plane objects.
        let denied = admit_company_mutation(
            &state,
            &principal_headers(&owner_token, Some(company_id)),
            &Method::POST,
            "/api/company/connectors/presets",
        )
        .await
        .unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);

        let shared_token = "hsmp_shared_transport_platform_token_32_chars";
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", shared_token);
        std::env::set_var(PLATFORM_PRINCIPAL_TOKEN_ENV, shared_token);
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "platform-security-operator");
        let collision = admit_company_mutation(
            &state,
            &principal_headers(shared_token, Some(company_id)),
            &Method::POST,
            "/api/company/connectors/presets",
        )
        .await
        .unwrap_err();
        assert_eq!(collision.0, StatusCode::UNAUTHORIZED);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");

        std::env::set_var(
            PLATFORM_PRINCIPAL_TOKEN_ENV,
            "hsmp_configured_platform_principal",
        );
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "platform-security-operator");
        let headers = principal_headers("hsmp_configured_platform_principal", Some(company_id));
        let platform = admit_company_mutation(
            &state,
            &headers,
            &Method::POST,
            "/api/company/connectors/presets",
        )
        .await
        .unwrap()
        .unwrap();
        assert!(platform.platform_authority);
        assert_eq!(platform.actor, "platform-security-operator");
        let mut tx = pool.begin().await.unwrap();
        let (actor, governance) = revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &platform,
            super::super::work_package_governance::SCOPE_ANY,
        )
        .await
        .unwrap();
        assert_eq!(actor, "platform-security-operator");
        assert_eq!(governance["auth_mode"], "platform_principal_token");
        assert_eq!(governance["delegation"]["mode"], "platform_authority");
        let bound_company: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
            .fetch_one(&mut *tx)
            .await
            .expect("platform revalidation tenant context");
        assert_eq!(
            bound_company,
            Some(company_id),
            "platform authority must bind the signed tenant in its handler transaction"
        );
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    /// Pin the process-global transport credential state for tests that drive the full router.
    /// Other tests in this module set `HSM_COMPANY_API_BEARER_TOKEN`, and without this lock a
    /// concurrent test turns these mutations into 401 depending purely on ordering.
    const TEST_TRANSPORT_BEARER: &str = "bounded-pool-transport-bearer";

    pub(in crate::company_os) async fn pinned_transport_env() -> tokio::sync::MutexGuard<'static, ()>
    {
        let guard = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TEST_TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        guard
    }

    /// hsm-cjq0. The console router registers its own mutations BEFORE merging this
    /// module's router, and `require_company_api_auth` is layered *inside* that merged
    /// router — so it never reached them. The admission layer above skipped them too,
    /// because `is_company_mutation` requires an `/api/company/` prefix. The result was
    /// three POST routes on the operator's listener with no authentication at all, and
    /// no gate could see them because the inventory only walked `src/company_os`.
    ///
    /// This asserts the property the layering must keep: an unauthenticated or
    /// wrongly-authenticated console mutation is refused BEFORE its handler runs. It is
    /// deliberately a 401-only assertion — the authenticated path would build a real
    /// agent and call a model, which is not this test's business.
    #[tokio::test]
    async fn console_mutations_refuse_an_unauthenticated_caller() {
        let _transport = pinned_transport_env().await;
        let state = ConsoleState::new(std::path::PathBuf::from("/tmp/hsm-console-auth"), None);
        for path in [
            "/api/console/email-draft",
            "/api/console/anti-sycophancy",
            "/api/console/council-socratic",
        ] {
            for (label, bearer) in [("absent", None), ("wrong", Some("not-the-transport-token"))] {
                let mut request = Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("content-type", "application/json");
                if let Some(bearer) = bearer {
                    request = request.header("authorization", format!("Bearer {bearer}"));
                }
                let response = crate::console::console_router(state.clone())
                    .oneshot(
                        request
                            .body(Body::from(json!({ "text": "probe" }).to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    StatusCode::UNAUTHORIZED,
                    "{path} accepted a request whose transport credential was {label}; \
                     the console's own mutations must sit behind the transport bearer",
                );
            }
        }
    }

    fn improvement_run_body() -> Body {
        Body::from(
            serde_json::to_vec(&json!({
                "title": "bounded pool probe",
                "scope": "admission",
            }))
            .unwrap(),
        )
    }

    /// `POST /api/company/companies/:id/improvement-runs` is a handler-owned admission route: it
    /// takes the canonical authority lock and revalidates inside the same transaction as its DML,
    /// so the central guard releases its connection before the handler runs.
    ///
    /// Before that migration the guard kept its advisory-lock transaction open across `next.run`
    /// while the handler asked the same pool for a second connection. Under `max_connections=2`
    /// two concurrent mutations deadlocked: both connections were held by guards that could not
    /// commit until handlers that could not get a connection finished.
    /// A route can carry `principal_guard` because it resolves a principal itself rather than by
    /// calling `revalidate_mutation_admission_tx`, and such a route is not in the handler-owned
    /// registry. The central guard therefore still holds a connection and the company lock across
    /// it, while `resolve_actor` opens its own transaction for a second connection.
    ///
    /// No longer ignored. The route this drives — `POST /agent-channels` — was the first of that
    /// family to migrate (hsm-20f): `post_channel` now takes the authority lock, revalidates,
    /// resolves its principal and runs `ensure_channel_tx` in ONE transaction, and the route is
    /// registered in `HANDLER_OWNED_ADMISSION_ROUTES` so the guard commits before the handler
    /// runs. Before that it failed here in ~6.2s with a 500 as the 5s acquire timeout fired.
    ///
    /// The family is not finished — `guard_held_across_handler` is still 102, and the remaining
    /// routes resolve principals the same way `post_channel` used to. This test now guards the
    /// migrated route against regression rather than documenting the gap; the ratchet in
    /// `config/company-os-mutation-auth-classifications.json` tracks the rest.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_self_resolving_principal_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, owner_token, _) = seed_company(&pool, "self-resolving-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/self-resolving-starvation"),
            Some(pool.clone()),
        );
        let request = |name: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/agent-channels"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "kind": "named", "name": name }).to_string(),
                ))
                .unwrap()
        };
        let first =
            tokio::spawn(crate::console::console_router(state.clone()).oneshot(request("probe-a")));
        let second =
            tokio::spawn(crate::console::console_router(state).oneshot(request("probe-b")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a request into {}",
                response.status(),
            );
        }
    }

    /// hsm-self-resolving-principal-admission-zwzy: the HITL preference family
    /// owns its admission in one transaction (canonical lock -> revalidation
    /// -> DML -> governed receipt -> commit) and is registered handler-owned,
    /// so the central guard hands its connection back before the handler runs.
    /// Two concurrent preference writes on a two-connection pool must both
    /// finish instead of starving each other.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_hitl_preference_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, owner_token, _) = seed_company(&pool, "hitl-preference-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hitl-preference-starvation"),
            Some(pool.clone()),
        );
        let request = |kind: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/company/hitl/preferences")
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "company_id": company_id,
                        "user_ref": "probe",
                        "action_kind": kind,
                        "mode": "ask"
                    })
                    .to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(
            crate::console::console_router(state.clone()).oneshot(request("tool_execution")),
        );
        let second =
            tokio::spawn(crate::console::console_router(state).oneshot(request("memory_write")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a request into {}",
                response.status(),
            );
        }
    }

    /// The same bounded-pool deadlock reached routes the guard kept holding across `next.run`,
    /// which after the handler-owned migration meant every classified exception. A route in
    /// NON_MUTATING_ADMISSION_ROUTES has no mutation for the guard's lock to serialize, so the
    /// guard hands its connection back first; without that, these two requests starve exactly the
    /// way two mutations did, because `evaluate_policy` reads the database itself.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_non_mutating_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, owner_token, _) = seed_company(&pool, "non-mutating-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/non-mutating-starvation"),
            Some(pool.clone()),
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/policies/evaluate"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "action_type": "spend", "risk_level": "low" }).to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(crate::console::console_router(state.clone()).oneshot(request()));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request()));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "a bounded pool must not turn a valid non-mutating request into {}",
                response.status(),
            );
        }
    }

    /// The memory mutation family (company_memory.rs) releases the central guard early and
    /// revalidates through `memory_mutation_guard_tx` on its own transaction, so two concurrent
    /// same-company memory writes on a two-connection pool must both complete and commit their
    /// admitted DML. Agent-authored assertions remain quarantined until human review; neither
    /// request's guard may hold a connection the handler transaction still needs.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_memory_mutations_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, _, owner_id) = seed_company(&pool, "memory-starvation").await;
        let worker_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'memory-starvation-worker','worker','active') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let owner_token = "hsmp_memory_starvation_worker_token";
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'memory-starvation-worker',$2,'owner','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(owner_token)).bind(worker_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'owner','memory-starvation-worker',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id).bind(SCOPE_MEMORY).bind(owner_id).bind(worker_id).execute(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/memory-starvation"),
            Some(pool.clone()),
        );
        let request = |slug: &str| {
            Request::builder()
                .method("POST")
                .uri(format!("/api/company/companies/{company_id}/memory"))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "scope": "shared",
                        "title": format!("bounded pool regression entry {slug}"),
                        "body": format!("distinct starvation-regression body {slug}"),
                        "tags": []
                    })
                    .to_string(),
                ))
                .unwrap()
        };
        let first =
            tokio::spawn(crate::console::console_router(state.clone()).oneshot(request("a")));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request("b")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool memory writes must finish instead of deadlocking the pool");
        let mut candidate_ids = Vec::new();
        for response in [first, second] {
            assert_eq!(
                response.status(),
                StatusCode::ACCEPTED,
                "delegated agent memory must be retained for review",
            );
            let body: Value = serde_json::from_slice(
                &to_bytes(response.into_body(), 1024 * 1024)
                    .await
                    .expect("read candidate response"),
            )
            .expect("candidate response JSON");
            assert_eq!(body["evidence_state"], "candidate");
            candidate_ids.push(
                Uuid::parse_str(body["candidate_id"].as_str().expect("candidate id"))
                    .expect("candidate UUID"),
            );
        }
        candidate_ids.sort_unstable();
        candidate_ids.dedup();
        assert_eq!(candidate_ids.len(), 2, "both writes commit distinct DML");

        let retained: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_memory_quarantine \
             WHERE company_id=$1 AND candidate_id=ANY($2) AND review_state='pending'",
        )
        .bind(company_id)
        .bind(&candidate_ids)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(retained, 2, "both candidates must be durably reviewable");

        let published: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            published, 0,
            "agent assertions stay unpublished before review"
        );
    }

    /// The validation-claim family releases the central guard early and revalidates through
    /// `authorize_validation_tx` on its own transaction, so two concurrent same-company claim
    /// acquisitions (distinct proof keys) on a two-connection pool must both complete and
    /// commit their claims.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_validation_claim_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, owner_token, _) = seed_company(&pool, "validation-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/validation-starvation"),
            Some(pool.clone()),
        );
        let request = |slug: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/validation/claims"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "proof_key": format!("starvation-{slug}"),
                        "identity": {
                            "schema_version": "v1",
                            "validation_kind": "test",
                            "argv": ["true"],
                            "command_class": "test",
                            "cwd": ".",
                            "git_head": "0000000000000000000000000000000000000000",
                            "workspace_fingerprint": format!("ws-{slug}"),
                            "dependency_fingerprint": "deps",
                            "toolchain_fingerprint": "toolchain",
                            "feature_flags": [],
                            "environment": {},
                            "policy_fingerprint": "policy",
                            "validator_version": "v1",
                            "external_snapshot_fingerprints": {},
                            "artifact_schema": null,
                            "artifact_hash": null
                        }
                    })
                    .to_string(),
                ))
                .unwrap()
        };
        let first =
            tokio::spawn(crate::console::console_router(state.clone()).oneshot(request("a")));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request("b")));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool claim acquisitions must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert_eq!(
                response.status(),
                StatusCode::CREATED,
                "a bounded pool must not keep a fresh claim from being acquired",
            );
        }
        let claimed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_validation_keys WHERE company_id=$1 AND status='claimed'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(claimed, 2, "both claims must actually commit");
    }

    /// `specialized_auth` is the third way a classified exception escapes the guard, and it is
    /// the least visible: these routes never reach `require_company_mutation_admission`'s guard
    /// at all, because `specialized_or_bootstrap_mutation` returns `Ok(None)` before one is
    /// built. Nothing in Rust pinned that. The bypass is a path-shaped predicate, so renaming a
    /// route or adding a sibling silently drops it back under the guard, and the failure is a
    /// pool deadlock under load rather than a test failure.
    ///
    /// `heartbeat_daemon` is the representative: it authenticates on a company-bound daemon
    /// credential and then does a keyed `UPDATE runtime_daemons` on `company_db` — the same pool
    /// the guard would hold. Two concurrent calls on a two-connection pool are exactly the shape
    /// that starves if the guard is reinstated.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_specialized_auth_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, _owner_token, _) =
            seed_company(&pool, "specialized-auth-starvation").await;
        let minted = crate::company_os::daemon_auth::mint_daemon_credential(
            &pool,
            company_id,
            "starvation-device",
            "starvation-agent",
            None,
            false,
        )
        .await
        .expect("mint daemon credential");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/specialized-auth-starvation"),
            Some(pool.clone()),
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/runtime/daemons/starvation-device/heartbeat"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(
                    crate::company_os::daemon_auth::DAEMON_CREDENTIAL_HEADER,
                    &minted.token,
                )
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "agent_ref": "starvation-agent", "status": "idle", "metadata": {} })
                        .to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(crate::console::console_router(state.clone()).oneshot(request()));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request()));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        // The daemon row may or may not exist, so a 4xx is a legitimate outcome. What must never
        // happen is a 5xx or a timeout, which is what pool starvation produces.
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a specialized-auth request into {}",
                response.status(),
            );
        }
    }

    /// `transport_bootstrap` is the fourth, and it bypasses for a different reason: these routes
    /// run before a company principal exists, so there is no company whose authority lock the
    /// guard could take. `create_company` is the representative — it writes the company itself on
    /// `company_db`, so if the bypass were lost it would starve the same way, while the guard sat
    /// on a lock for a company that does not exist yet.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_transport_bootstrap_routes_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/transport-bootstrap-starvation"),
            Some(pool.clone()),
        );
        // Distinct slugs so neither request is merely losing a uniqueness race: both should do
        // real work concurrently on a two-connection pool.
        let request = |slug: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/company/companies")
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "slug": slug, "display_name": slug }).to_string(),
                ))
                .unwrap()
        };
        let first = tokio::spawn(
            crate::console::console_router(state.clone()).oneshot(request("bootstrap-starve-a")),
        );
        let second = tokio::spawn(
            crate::console::console_router(state).oneshot(request("bootstrap-starve-b")),
        );
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool requests must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success() || response.status().is_client_error(),
                "a bounded pool must not turn a transport-bootstrap request into {}",
                response.status(),
            );
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_same_company_mutations_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (company_id, owner_token, _) =
            seed_company(&pool, "central-admission-starvation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission-starvation"),
            Some(pool.clone()),
        );
        let request = || {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/improvement-runs"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(improvement_run_body())
                .unwrap()
        };
        let first = tokio::spawn(crate::console::console_router(state.clone()).oneshot(request()));
        let second = tokio::spawn(crate::console::console_router(state).oneshot(request()));
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("both bounded-pool mutations must finish instead of deadlocking the pool");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "a bounded pool must not turn a valid mutation into {}",
                response.status(),
            );
        }
        let created: i64 =
            sqlx::query_scalar("SELECT count(*) FROM improvement_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(created, 2, "both mutations must actually commit their DML");
    }

    /// The same capacity property across tenants: two companies mutate concurrently on a bounded
    /// pool, so neither guard may hold a connection its own handler still needs.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bounded_pool_cross_company_mutations_do_not_starve(
        pool_options: sqlx::postgres::PgPoolOptions,
        connect_options: sqlx::postgres::PgConnectOptions,
    ) {
        let pool = pool_options
            .max_connections(2)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_with(connect_options)
            .await
            .expect("bounded pool");
        let _transport = pinned_transport_env().await;
        let (first_company, first_token, _) =
            seed_company(&pool, "cross-company-starvation-a").await;
        let (second_company, second_token, _) =
            seed_company(&pool, "cross-company-starvation-b").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/cross-company-starvation"),
            Some(pool.clone()),
        );
        let request = |company_id: Uuid, token: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/improvement-runs"
                ))
                .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, token)
                .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                .header("content-type", "application/json")
                .body(improvement_run_body())
                .unwrap()
        };
        let first = tokio::spawn(
            crate::console::console_router(state.clone())
                .oneshot(request(first_company, &first_token)),
        );
        let second = tokio::spawn(
            crate::console::console_router(state).oneshot(request(second_company, &second_token)),
        );
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            (
                first.await.unwrap().unwrap(),
                second.await.unwrap().unwrap(),
            )
        })
        .await
        .expect("cross-company mutations must not starve the pool of handler connections");
        for response in [first, second] {
            assert!(
                response.status().is_success(),
                "cross-company contention must not turn a valid mutation into {}",
                response.status(),
            );
        }
    }

    /// Releasing the central guard must MOVE serialization into the handler, not remove it.
    ///
    /// This tests [`lock_mutation_authority_tx`] directly rather than through a route. An
    /// end-to-end "does the request block" test cannot isolate the handler, because the guard's
    /// own precheck takes the same company lock before releasing it — such a test passes even
    /// when the handler takes no lock at all, which makes it worthless as a security assertion.
    /// The route-to-lock binding is instead enforced mechanically by the mutation-auth inventory,
    /// which requires every handler-owned route's handler to call this function.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn canonical_authority_lock_serializes_company_and_global_scope(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('authority-lock','authority-lock') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut holder = pool.begin().await.unwrap();
        lock_mutation_authority_tx(
            &mut holder,
            company_id,
            super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
        )
        .await
        .unwrap();

        // A second transaction must not obtain the same company authority lock.
        let mut contender = pool.begin().await.unwrap();
        let blocked = lock_mutation_authority_tx(
            &mut contender,
            company_id,
            super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
        );
        tokio::pin!(blocked);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut blocked)
                .await
                .is_err(),
            "the company authority lock must serialize concurrent holders",
        );

        // A different company is independent and must not be blocked by it.
        let other_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('authority-lock-other','other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut independent = pool.begin().await.unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            lock_mutation_authority_tx(
                &mut independent,
                other_company,
                super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
            ),
        )
        .await
        .expect("a distinct company must not contend for another company's authority lock")
        .unwrap();
        independent.rollback().await.unwrap();

        holder.rollback().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), blocked)
            .await
            .expect("the contender must proceed once the holder releases")
            .unwrap();
        // `contender` rolls back on drop; the pinned future still borrows it here.
    }

    /// Global scope additionally takes the single platform lock, so two different companies
    /// performing global mutations still serialize against each other.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn canonical_authority_lock_serializes_global_scope_across_companies(pool: PgPool) {
        let first: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('global-lock-a','a') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let second: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('global-lock-b','b') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut holder = pool.begin().await.unwrap();
        lock_mutation_authority_tx(
            &mut holder,
            first,
            super::work_package_governance::SCOPE_ANY,
        )
        .await
        .unwrap();

        let mut contender = pool.begin().await.unwrap();
        let blocked = lock_mutation_authority_tx(
            &mut contender,
            second,
            super::work_package_governance::SCOPE_ANY,
        );
        tokio::pin!(blocked);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut blocked)
                .await
                .is_err(),
            "global scope must serialize across companies on the platform lock",
        );
        holder.rollback().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), blocked)
            .await
            .expect("the global contender must proceed once the holder releases")
            .unwrap();
        // `contender` rolls back on drop; the pinned future still borrows it here.
    }

    /// A route that is NOT in the handler-owned registry must keep the central guard, so removing
    /// the guard for migrated routes cannot silently drop serialization everywhere else.
    ///
    /// The registry's criterion is that the handler OWNS its admission — it takes
    /// `lock_mutation_authority_tx` in its own transaction. That is not the same as calling
    /// `revalidate_mutation_admission_tx`, and this test used to conflate the two (hsm-5w6j).
    #[test]
    fn handler_owned_registry_excludes_routes_that_do_not_own_their_admission() {
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/11111111-1111-1111-1111-111111111111/improvement-runs"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/connectors/presets"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/contracts/versions/22222222-2222-2222-2222-222222222222/status"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/66666666-6666-6666-6666-666666666666/runtime-policy/versions/77777777-7777-7777-7777-777777777777/rollback"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/88888888-8888-8888-8888-888888888888/agent-runs/99999999-9999-9999-9999-999999999999/feedback"
        ));

        assert!(handler_owns_admission(
            "POST",
            "/api/company/improvement-runs/33333333-3333-3333-3333-333333333333/decision"
        ));
        for action in ["fork", "ingest", "rewind"] {
            assert!(handler_owns_admission(
                "POST",
                &format!(
                    "/api/company/companies/33333333-3333-3333-3333-333333333333/dialogue/sessions/session-a/{action}"
                )
            ));
        }
        assert!(handler_owns_admission(
            "DELETE",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/workspace/file"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/workspace/file/delete"
        ));
        assert!(handler_owns_admission(
            "PUT",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/workspace/file"
        ));
        for suffix in [
            "workspace/file/trash",
            "workspace/mkdir",
            "workspace/upload",
        ] {
            assert!(handler_owns_admission(
                "POST",
                &format!("/api/company/companies/33333333-3333-3333-3333-333333333333/{suffix}")
            ));
        }
        assert!(handler_owns_admission(
            "PUT",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/connector-accounts"
        ));
        assert!(handler_owns_admission(
            "PUT",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/connector-session-templates/operator"
        ));
        assert!(handler_owns_admission(
            "PUT",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/connector-sessions/session-a"
        ));
        for suffix in [
            "connector-sessions/apply-role-template",
            "trigger-subscriptions",
        ] {
            assert!(handler_owns_admission(
                "POST",
                &format!("/api/company/companies/33333333-3333-3333-3333-333333333333/{suffix}")
            ));
        }
        for suffix in [
            "flywheel/bead-evidence",
            "flywheel/claim-offers",
            "flywheel/projection-reconciliation-events",
            "flywheel/selection-decisions",
            "flywheel/selection-decisions/decision-a/prepare-claim",
        ] {
            assert!(handler_owns_admission(
                "POST",
                &format!("/api/company/companies/33333333-3333-3333-3333-333333333333/{suffix}")
            ));
        }
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/33333333-3333-3333-3333-333333333333/runs/55555555-5555-5555-5555-555555555555/steer"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/go-live-checklist/55555555-5555-5555-5555-555555555555/complete"
        ));
        // The task-mutation family joined the registry as a family: every one of these reaches
        // `task_mutation_guard_tx`, which takes the authority lock and revalidates identity,
        // scope and delegation in the caller's transaction.
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/44444444-4444-4444-4444-444444444444/tasks/t1"
        ));
        assert!(handler_owns_admission(
            "POST",
            "/api/company/tasks/44444444-4444-4444-4444-444444444444/state"
        ));
        // Agent-channel creation was the bounded-pool worked example for self-resolving
        // principals. It now takes the authority lock and revalidates the admitted principal in
        // its own transaction, so it must remain registered; putting it back behind the central
        // guard deterministically reintroduces the two-connection starvation regression.
        assert!(handler_owns_admission(
            "POST",
            "/api/company/companies/44444444-4444-4444-4444-444444444444/agent-channels"
        ));
        // Every route ending in `/rollback` that exists today owns its admission. The registry
        // still matches whole templates rather than the `/rollback` suffix — proven by the
        // unregistered path below, not by this list.
        for owned_rollback in [
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/context-repo/rollback",
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/self-improvement/patch-versions/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb/rollback",
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/promotion-experiments/cccccccc-cccc-cccc-cccc-cccccccccccc/rollback",
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/runtime-policy/versions/dddddddd-dddd-dddd-dddd-dddddddddddd/rollback",
            // hsm-5w6j: this one is handler-owned too. `rollback_override` takes
            // `lock_mutation_authority_tx` itself (admission_control.rs:1415), as do its two
            // admin-only siblings. It does NOT call `revalidate_mutation_admission_tx` — admin
            // authority is the model there, not delegation scope — and this test previously read
            // that absence as "centrally guarded" and asserted the opposite of the registry.
            // Leaving it to the central guard makes the guard take a lock the handler already
            // holds, which is the deadlock the assertion below warns about.
            "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/admission-control/overrides/rollback",
        ] {
            assert!(
                handler_owns_admission("POST", owned_rollback),
                "{owned_rollback} owns its admission and must be registered, or the guard deadlocks it"
            );
        }
        // The registry keys on whole templates, so an unregistered route does not become
        // handler-owned merely by ending in `/rollback`.
        assert!(
            !handler_owns_admission(
                "POST",
                "/api/company/companies/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa/context-repo/nested/rollback"
            ),
            "an unregistered /rollback path must keep the central guard"
        );
        // A `*` stands for exactly one segment and must not swallow a longer path.
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/companies/dddddddd-dddd-dddd-dddd-dddddddddddd/nested/improvement-runs"
        ));
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/companies//improvement-runs"
        ));
        // Method-restricted entries (D5): the context-policy :id routes are
        // handler-owned for exactly PUT and DELETE. The read-only POST
        // evaluate sibling shares the shape `/context-policies/*` and must
        // stay OUT of the handler-owned registry — it is classified
        // non-mutating instead, and a method-blind template here would
        // silently un-guard it.
        assert!(handler_owns_admission(
            "PUT",
            "/api/company/context-policies/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee"
        ));
        assert!(handler_owns_admission(
            "DELETE",
            "/api/company/context-policies/eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee"
        ));
        assert!(!handler_owns_admission(
            "POST",
            "/api/company/context-policies/evaluate"
        ));
        // The POST evaluate sibling releases early through the non-mutating
        // registry, not the handler-owned one.
        assert!(route_performs_no_mutation(
            "POST",
            "/api/company/context-policies/evaluate"
        ));
    }

    #[test]
    fn tool_reconciliation_uses_tenant_tools_handler_owned_admission() {
        let path = "/api/company/companies/11111111-1111-1111-1111-111111111111/tools/executions/22222222-2222-2222-2222-222222222222/reconcile";

        assert_eq!(mutation_scope(path), SCOPE_TOOLS);
        assert!(handler_owns_admission("POST", path));
    }

    #[test]
    fn application_requests_require_tools_without_relaxing_extension_policy() {
        let root = "/api/company/companies/11111111-1111-1111-1111-111111111111/extensions";
        assert_eq!(mutation_scope(&format!("{root}/applications")), SCOPE_TOOLS);
        for suffix in [
            "applications/trust",
            "applications-extra",
            "admissions",
            "runtime/safe-mode",
            "example/lifecycle",
            "example/capabilities",
        ] {
            let path = format!("{root}/{suffix}");
            assert_eq!(
                mutation_scope(&path),
                SCOPE_POLICY,
                "extension governance changed for {path}"
            );
        }
    }

    #[test]
    fn company_skill_routes_use_tenant_tools_admission() {
        let company_id = "11111111-1111-1111-1111-111111111111";
        let collection = format!("/api/company/companies/{company_id}/company-skills");
        let validation = format!("{collection}/validate");

        assert_eq!(mutation_scope(&collection), SCOPE_TOOLS);
        assert_eq!(mutation_scope(&validation), SCOPE_TOOLS);
        assert!(handler_owns_admission("PUT", &collection));
        assert!(!handler_owns_admission("POST", &validation));
        assert!(handler_owns_admission(
            "POST",
            &format!("{collection}/browser-verification-loop/lifecycle")
        ));
        assert!(route_performs_no_mutation(
            "POST",
            &format!("{collection}/recommend")
        ));
    }

    #[test]
    fn reviewed_enterprise_optimizer_and_telemetry_routes_release_the_right_guard() {
        let company = "/api/company/companies/11111111-1111-1111-1111-111111111111";
        for suffix in [
            "snapshots",
            "lineage",
            "mappings",
            "metrics",
            "reconciliations",
            "access-policies",
        ] {
            let path = format!("{company}/intelligence/enterprise-context/{suffix}");
            assert_eq!(mutation_scope(&path), SCOPE_VALIDATION);
            assert!(
                handler_owns_admission("POST", &path),
                "{path} owns its mutation transaction"
            );
        }

        let optimizer = format!("{company}/optimizers/gepa/optimize");
        assert_eq!(mutation_scope(&optimizer), SCOPE_VALIDATION);
        assert!(route_performs_no_mutation("POST", &optimizer));

        assert_eq!(
            mutation_scope("/api/company/telemetry/v1/ingest"),
            SCOPE_ANY
        );
        assert!(specialized_or_bootstrap_mutation(
            "/api/company/telemetry/v1/ingest"
        ));
    }

    #[test]
    fn training_and_curation_proposals_require_validation_and_reviews_require_humans() {
        for (suffix, scope) in [
            ("decision-episodes/e/curations", SCOPE_VALIDATION),
            ("model-training/datasets", SCOPE_VALIDATION),
            ("decision-curations/c/review", HUMAN_APPROVAL_SCOPE),
            ("decision-curations/c/promote", HUMAN_APPROVAL_SCOPE),
            ("model-training/datasets/d/review", HUMAN_APPROVAL_SCOPE),
            ("model-training/releases", SCOPE_VALIDATION),
            ("model-training/releases/r/activate", HUMAN_APPROVAL_SCOPE),
            ("model-training/releases/r/rollback", HUMAN_APPROVAL_SCOPE),
            ("model-training/inference", SCOPE_TASKS),
        ] {
            let path = format!("/api/company/companies/company/{suffix}");
            assert_eq!(mutation_scope(&path), scope, "{path}");
            assert!(handler_owns_admission("POST", &path), "{path}");
            assert!(!member_may_decide(&path), "{path}");
        }
    }

    #[test]
    fn living_world_routes_use_tools_scope_and_the_human_lane_for_decisions() {
        let base = "/api/company/companies/11111111-1111-1111-1111-111111111111/world";
        for route in ["definitions", "calls", "requests"] {
            let path = format!("{base}/{route}");
            assert_eq!(mutation_scope(&path), SCOPE_TOOLS, "{path}");
            assert!(handler_owns_admission("POST", &path), "{path}");
            assert!(!human_approval_mutation_path(&path), "{path}");
        }
        let decision = format!("{base}/definitions/22222222-2222-4222-8222-222222222222/decision");
        // A definition name is caller-chosen; `tasks` must not select the tasks scope.
        let rollback = format!("{base}/heads/tasks/rollback");
        let retire = format!("{base}/heads/tool-call-approvals/retire");
        let grant = format!("{base}/grants");
        let revoke = format!("{base}/grants/22222222-2222-4222-8222-222222222222/revoke");
        let undo = format!("{base}/calls/22222222-2222-4222-8222-222222222222/undo");
        for path in [&decision, &rollback, &retire, &grant, &revoke, &undo] {
            assert_eq!(mutation_scope(path), HUMAN_APPROVAL_SCOPE, "{path}");
            assert!(handler_owns_admission("POST", path), "{path}");
            assert!(!member_may_decide(path), "{path}");
        }
        assert_eq!(
            mutation_scope(&format!("{base}/heads/tasks/rename")),
            SCOPE_TOOLS,
            "an unknown world route still stays in the world's scope"
        );
    }

    #[test]
    fn document_profile_routes_use_tenant_policy_admission() {
        let path = "/api/company/companies/11111111-1111-1111-1111-111111111111/document-profile";

        assert_eq!(mutation_scope(path), SCOPE_POLICY);
    }

    #[test]
    fn resilience_approval_decisions_use_handler_owned_policy_admission() {
        let path = "/api/company/companies/11111111-1111-1111-1111-111111111111/approval-requests/22222222-2222-4222-8222-222222222222/decision";

        assert_eq!(mutation_scope(path), HUMAN_APPROVAL_SCOPE);
        assert!(handler_owns_admission("POST", path));
        assert!(!handler_owns_admission("GET", path));
    }

    #[test]
    fn hire_pack_route_uses_tenant_policy_admission() {
        let path = "/api/company/companies/11111111-1111-1111-1111-111111111111/hire-pack";

        assert_eq!(mutation_scope(path), SCOPE_POLICY);
        assert!(handler_owns_admission("POST", path));
    }

    /// Before this lane, the route fell to `/agent-runs` → SCOPE_TASKS, which CLI
    /// sessions and task agents hold, and was released as non-mutating.
    #[test]
    fn executor_elicitation_responses_use_the_human_approval_lane() {
        let path = "/api/company/companies/11111111-1111-1111-1111-111111111111/agent-runs/22222222-2222-4222-8222-222222222222/interactions/exec-a/respond";

        assert_eq!(mutation_scope(path), HUMAN_APPROVAL_SCOPE);
        assert!(handler_owns_admission("POST", path));
        assert!(!route_performs_no_mutation("POST", path));
        assert!(!member_may_decide(path));
        // A resume token spelling another route's suffix cannot widen the lane.
        let decoy = "/api/company/companies/11111111-1111-1111-1111-111111111111/agent-runs/22222222-2222-4222-8222-222222222222/interactions/exec-a/respond/extra";
        assert!(!human_approval_mutation_path(decoy));
    }

    #[test]
    fn outcome_radar_decisions_use_the_human_approval_lane() {
        let path = "/api/company/companies/11111111-1111-1111-1111-111111111111/intelligence/outcome-radar/signal%3A22222222-2222-4222-8222-222222222222/decision";

        assert_eq!(mutation_scope(path), HUMAN_APPROVAL_SCOPE);
        assert!(handler_owns_admission("POST", path));
        assert!(!member_may_decide(path));
    }

    #[test]
    fn human_approval_lane_matches_only_exact_decision_routes() {
        let company = "11111111-1111-1111-1111-111111111111";
        for path in [
            format!("/api/company/companies/{company}/tool-call-approvals/decision"),
            format!("/api/company/companies/{company}/native-action-approvals/a1/decision"),
            format!("/api/company/companies/{company}/dsh-adaptations/a1/promote"),
            format!("/api/company/companies/{company}/hitl/preferences/p1/learned-flip/decision"),
            "/api/company/tasks/t1/decision".to_string(),
            "/api/company/email/operator-queue/i1/decision".to_string(),
        ] {
            assert!(human_approval_mutation_path(&path), "{path}");
        }
        for decoy in [
            // A caller-chosen segment that spells another route's suffix.
            format!("/api/company/companies/{company}/connectors/registry/dsh-adaptations/tools/x/promote"),
            format!("/api/company/companies/{company}/external-records/tool-call-approvals/decision"),
            format!("/api/company/companies/{company}/tasks/t1/notes/decision"),
            "/api/company/tasks/t1/subtasks/t2/decision".to_string(),
            "/api/company/tasks//decision".to_string(),
            format!("/api/company/companies/{company}/dsh-adaptations/a1/prepare"),
            format!("/api/company/companies/{company}/native-action-approvals/a1/decision/extra"),
        ] {
            assert!(!human_approval_mutation_path(&decoy), "{decoy}");
            assert_ne!(mutation_scope(&decoy), HUMAN_APPROVAL_SCOPE, "{decoy}");
        }
    }

    #[test]
    fn members_decide_only_tool_and_their_own_preference_approvals() {
        let company = "11111111-1111-1111-1111-111111111111";
        assert!(member_may_decide(&format!(
            "/api/company/companies/{company}/tool-call-approvals/decision"
        )));
        assert!(member_may_decide(&format!(
            "/api/company/companies/{company}/hitl/preferences/p1/learned-flip/decision"
        )));
        for path in [
            format!("/api/company/companies/{company}/runtime-policy/deltas/d1/activate"),
            format!("/api/company/companies/{company}/context-map-proposals/c1/verify"),
            format!("/api/company/companies/{company}/approval-requests/a1/decision"),
            "/api/company/tasks/t1/decision".to_string(),
        ] {
            assert!(!member_may_decide(&path), "{path}");
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn mutation_guard_serializes_same_company_until_handler_finishes(pool: PgPool) {
        let (company_id, owner_token, _) = seed_company(&pool, "central-admission-lease").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool),
        );
        let path = format!("/api/company/companies/{company_id}/tasks/example");
        let headers = principal_headers(&owner_token, Some(company_id));
        let (_, first_guard) =
            admit_company_mutation_guard(&state, &headers, &Method::PATCH, &path)
                .await
                .unwrap()
                .unwrap();

        let second = admit_company_mutation_guard(&state, &headers, &Method::PATCH, &path);
        tokio::pin!(second);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut second)
                .await
                .is_err(),
            "a second same-company mutation must wait for the first handler boundary"
        );
        first_guard.commit().await.unwrap();
        let (_, second_guard) = tokio::time::timeout(std::time::Duration::from_secs(2), second)
            .await
            .expect("second mutation should proceed after the first response boundary")
            .unwrap()
            .unwrap();
        second_guard.commit().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn transport_rejection_precedes_principal_dml(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "expected-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "transport-before-principal").await;
        let token_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_principal_tokens WHERE company_id=$1 AND principal='owner'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let used_before: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_used_at FROM company_principal_tokens WHERE id=$1")
                .bind(token_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/improvement-runs"
                    ))
                    .header("authorization", "Bearer invalid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"title":"candidate","scope":"test"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let used_after: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_used_at FROM company_principal_tokens WHERE id=$1")
                .bind(token_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        // Same correction as below: count the receipt this route really writes, not an action no
        // production code emits.
        let receipts = improvement_run_receipts(&pool, company_id).await;
        assert_eq!(used_after, used_before);
        assert_eq!(receipts, 0);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_handler_does_not_leave_success_admission_receipt(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "valid-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "failed-handler-admission").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/improvement-runs"
                    ))
                    .header("authorization", "Bearer valid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"title":"","scope":""}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        // This asserted on `mutation_admission_granted`, which no production code has ever
        // written, so it held no matter what the runtime did. The receipt this route actually
        // commits is `improvement_run_created`, recorded by `record_governed_receipt_tx` inside
        // the same transaction as the DML — which is the atomicity the assertion is meant to pin.
        let receipts = improvement_run_receipts(&pool, company_id).await;
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM improvement_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            receipts, 0,
            "a refused handler must leave no success receipt"
        );
        assert_eq!(rows, 0, "a refused handler must leave no row either");
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    /// Counts the receipt the improvement-run route actually commits. Kept next to the tests that
    /// use it so a future rename of the action cannot leave them silently asserting nothing.
    async fn improvement_run_receipts(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='improvement_run_created'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The companion the suite lacked: without it, "a failure writes no receipt" is satisfied just
    /// as well by a runtime that never writes one. This proves the count can reach 1, so the
    /// assertion above is discriminating rather than vacuous.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn successful_handler_commits_its_receipt_with_its_dml(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "valid-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "receipt-atomicity").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/improvement-runs"
                    ))
                    .header("authorization", "Bearer valid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"title":"receipt probe","scope":"company_os:self_improvement"})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM improvement_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 1);
        assert_eq!(
            improvement_run_receipts(&pool, company_id).await,
            1,
            "a committed mutation must carry exactly one receipt from the same transaction"
        );
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn checklist_seed_receipt_uses_verified_actor(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "valid-transport-bearer");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let (company_id, owner_token, _) = seed_company(&pool, "seed-checklist-actor").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/go-live-checklist/seed"
                    ))
                    .header("authorization", "Bearer valid-transport-bearer")
                    .header(PRINCIPAL_TOKEN_HEADER, &owner_token)
                    .header(PRINCIPAL_COMPANY_HEADER, company_id.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"vertical":"default","actor":"forged-admin"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let actor: String = sqlx::query_scalar(
            "SELECT actor FROM governance_events WHERE company_id=$1 AND action='go_live_checklist_seed' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(actor, "owner");
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn centralized_admission_rejects_expired_and_revoked_tokens_but_preserves_specialized_lanes(
        pool: PgPool,
    ) {
        let (company_id, _, owner_id) = seed_company(&pool, "central-admission-lifecycle").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/central-admission"),
            Some(pool.clone()),
        );
        let path = format!("/api/company/companies/{company_id}/tasks/example");
        for (token, status, expires) in [
            ("hsmp_central_expired", "active", "now()-interval '1 hour'"),
            ("hsmp_central_revoked", "revoked", "now()+interval '1 hour'"),
        ] {
            let query = format!(
                "INSERT INTO company_principal_tokens(company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'{status}',{expires},'owner','company_agent',$3)"
            );
            sqlx::query(&query)
                .bind(company_id)
                .bind(hash_principal_token(token))
                .bind(owner_id)
                .execute(&pool)
                .await
                .unwrap();
            let denied = admit_company_mutation(
                &state,
                &principal_headers(token, Some(company_id)),
                &Method::POST,
                &path,
            )
            .await
            .unwrap_err();
            assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
        }

        for specialized in [
            "/api/company/companies",
            "/api/company/import",
            "/api/company/onboarding/apply",
            "/api/company/task-handoffs/actions/verify",
            "/api/company/webhooks/triggers/00000000-0000-0000-0000-000000000001",
            "/api/company/companies/00000000-0000-0000-0000-000000000001/runtime/daemons/register",
            "/api/company/companies/00000000-0000-0000-0000-000000000001/beads/outbox/00000000-0000-0000-0000-000000000002/begin",
        ] {
            assert!(
                admit_company_mutation(&state, &HeaderMap::new(), &Method::POST, specialized)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn object_id_handlers_reject_cross_tenant_targets_and_ignore_forged_actor(pool: PgPool) {
        let (company_id, _, _) = seed_company(&pool, "object-admission").await;
        let human = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool, company_id, "owner", "owner",
        )
        .await;
        let owner_token = human.principal_token;
        let (foreign_id, _, _) = seed_company(&pool, "object-admission-foreign").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/object-admission"),
            Some(pool.clone()),
        );
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "owner".to_string(),
            platform_authority: false,
        };
        let foreign_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO improvement_runs
               (company_id,title,scope,baseline_meta,candidate_meta,gate_contract,metrics_meta,status)
               VALUES($1,'foreign run','test','{}','{}','{}','{}','proposed') RETURNING id"#,
        )
        .bind(foreign_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let denied = decide_improvement_run(
            State(state.clone()),
            HeaderMap::new(),
            Path(foreign_run),
            Extension(admission.clone()),
            Json(DecideImprovementRunBody {
                decision: "revert".to_string(),
                _actor: "forged-admin".to_string(),
                reason: "cross tenant".to_string(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        let run_status: String =
            sqlx::query_scalar("SELECT status FROM improvement_runs WHERE id=$1")
                .bind(foreign_run)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(run_status, "proposed");

        let own_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO improvement_runs
               (company_id,title,scope,baseline_meta,candidate_meta,gate_contract,metrics_meta,status)
               VALUES($1,'own run','test','{}','{}','{}','{}','proposed') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let _ = decide_improvement_run(
            State(state.clone()),
            principal_headers(&owner_token, Some(company_id)),
            Path(own_run),
            Extension(admission.clone()),
            Json(DecideImprovementRunBody {
                decision: "revert".to_string(),
                _actor: "forged-admin".to_string(),
                reason: "verified decision".to_string(),
            }),
        )
        .await
        .unwrap();
        let (own_status, decided_by): (String, String) =
            sqlx::query_as("SELECT status, decided_by FROM improvement_runs WHERE id=$1")
                .bind(own_run)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(own_status, "reverted");
        assert_eq!(decided_by, "owner");
        let (receipt_actor, verified_identity): (String, bool) = sqlx::query_as(
            r#"SELECT actor, COALESCE(
                   payload->'governance'->>'auth_mode' = 'principal_token'
                   AND payload->'governance'->>'authenticated_principal' = actor
                   AND payload->'governance'->'identity'->>'actor' = actor,
                   false)
               FROM governance_events
               WHERE company_id=$1 AND action='improvement_decision' AND subject_id=$2
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(own_run.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipt_actor, "owner");
        assert!(
            verified_identity,
            "decision receipt must bind verified identity"
        );

        let own_item: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_go_live_checklists
               (company_id,item_key,item_label,required) VALUES($1,'proof','Proof',true) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let refused = complete_go_live_checklist_item(
            State(state.clone()),
            Path(own_item),
            HeaderMap::new(),
            Extension(admission.clone()),
            Json(CompleteGoLiveChecklistBody {
                _actor: "forged-admin".to_string(),
                notes: "must not commit".to_string(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::UNAUTHORIZED);
        let completed: bool =
            sqlx::query_scalar("SELECT completed FROM company_go_live_checklists WHERE id=$1")
                .bind(own_item)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            !completed,
            "failed revalidation must leave the item unchanged"
        );
        let _ = complete_go_live_checklist_item(
            State(state),
            Path(own_item),
            principal_headers(&owner_token, Some(company_id)),
            Extension(admission),
            Json(CompleteGoLiveChecklistBody {
                _actor: "forged-admin".to_string(),
                notes: "verified".to_string(),
            }),
        )
        .await
        .unwrap();
        let completed_by: String =
            sqlx::query_scalar("SELECT completed_by FROM company_go_live_checklists WHERE id=$1")
                .bind(own_item)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(completed_by, "owner");
    }
    /// A handler-owned mutation that rolls back leaves no success receipt.
    ///
    /// Bead `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.4`
    /// requires that "failed or rolled-back handlers leave no success
    /// receipt". Every other clause of that bead has a validator — the
    /// receipt-coverage ratchet, the guard_held ratchet — but this one had
    /// neither a validator nor a test, because a ratchet can only see that a
    /// route *carries* a receipt, never that the receipt shares the DML's
    /// transaction fate.
    ///
    /// This is the bead's own Steps-to-Reproduce shape, exercised at the layer
    /// where it is decidable: take the canonical authority lock, revalidate
    /// admission, write the authorization receipt, then fail the way a handler
    /// fails — and prove the receipt did not survive. If someone later moves a
    /// receipt write onto its own connection or an autocommit path, the DML
    /// and its evidence stop sharing a fate and this test fails.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_rolled_back_handler_leaves_no_authorization_receipt(pool: PgPool) {
        let (company_id, owner_token, _owner_id) = seed_company(&pool, "receipt-atomicity").await;
        let headers = principal_headers(&owner_token, Some(company_id));
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "owner".to_string(),
            platform_authority: false,
        };

        // The handler-owned contract: lock, revalidate, receipt, DML — all in
        // one transaction the handler owns.
        let mut tx = pool.begin().await.unwrap();
        lock_mutation_authority_tx(&mut tx, company_id, SCOPE_MEMORY)
            .await
            .expect("authority lock");
        let (actor, governance) =
            revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_MEMORY)
                .await
                .expect("revalidation");
        sqlx::query(
            r#"INSERT INTO governance_events
                   (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
               VALUES ($1, $2, 'receipt_atomicity_probe', 'test', $3, $4, 'info', 'system')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(company_id.to_string())
        .bind(sqlx::types::Json(json!({ "governance": governance })))
        .execute(&mut *tx)
        .await
        .expect("authorization receipt");

        // The receipt is visible inside the transaction that wrote it...
        let inside: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='receipt_atomicity_probe'",
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(inside, 1, "the receipt must exist before the rollback");

        // ...and the handler then fails, exactly as a constraint violation or a
        // downstream error would make it fail.
        tx.rollback().await.unwrap();

        let survived: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='receipt_atomicity_probe'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            survived, 0,
            "a rolled-back handler must leave no authorization receipt behind"
        );
    }

    /// Auto-suspension at the principal-token boundary: a model-backed
    /// principal takes no mutation while its company has no human owner, the
    /// refusal is receipted, and restoring an owner restores the principal.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_suspended_model_principal_is_refused_before_its_handler(pool: PgPool) {
        let _transport = pinned_transport_env().await;
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('oversight-admission','oversight-admission') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        // Isolate the oversight gate from the earlier delegation boundary.
        sqlx::query("UPDATE companies SET metadata=jsonb_build_object('work_package_policy',jsonb_build_object('enforce_delegation',false)) WHERE id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'model-worker','worker','active','claude_code') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_oversight_admission_model_worker";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'model-worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(token))
        .bind(agent_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/oversight-admission"),
            Some(pool.clone()),
        );
        let handled = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let call = || {
            let handled = handled.clone();
            Router::new()
                .route(
                    "/api/company/companies/:company_id/tasks/oversight-probe",
                    axum::routing::post(move || async move {
                        handled.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        StatusCode::OK
                    }),
                )
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    require_company_mutation_admission,
                ))
                .with_state(state.clone())
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!(
                            "/api/company/companies/{company_id}/tasks/oversight-probe"
                        ))
                        .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"))
                        .header(PRINCIPAL_TOKEN_HEADER, token)
                        .body(Body::empty())
                        .unwrap(),
                )
        };

        let refused = call().await.unwrap();
        assert_eq!(refused.status(), StatusCode::LOCKED);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 0);
        let receipt: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='company_mutation_refused' AND actor='model-worker'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("suspension refusal receipt");
        assert_eq!(receipt.0["reason"], "agent_suspended");
        assert_eq!(receipt.0["detail"]["reason_code"], "oversight_vacant");

        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let admitted = call().await.unwrap();
        assert_eq!(admitted.status(), StatusCode::OK);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A device-authorized human membership token for `company_id` with `role`,
    /// approved by the company's bootstrap owner agent `owner_id`.
    pub(in crate::company_os) async fn human_membership_token(
        pool: &PgPool,
        company_id: Uuid,
        owner_id: Uuid,
        role: &str,
    ) -> String {
        let tag = Uuid::new_v4().simple().to_string();
        let human_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name) VALUES($1) RETURNING id",
        )
        .bind(format!("human {tag}"))
        .fetch_one(pool)
        .await
        .expect("human identity");
        let device_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
               VALUES($1,$2,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$3) RETURNING id"#,
        )
        .bind(human_id)
        .bind(format!("device {tag}"))
        .bind(hash_principal_token(&format!("{tag}-device")))
        .fetch_one(pool)
        .await
        .expect("human device");
        let membership_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_human_memberships(
                   company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
               ) VALUES($1,$2,$3,'company_agent',$4) RETURNING id"#,
        )
        .bind(company_id)
        .bind(human_id)
        .bind(role)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("human membership");
        let authorization_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_device_authorizations(
                   company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source
               ) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device_id)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("device authorization");
        let token = format!("hsmp_human_{tag}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(
                   company_id,principal,token_hash,status,expires_at,created_by,
                   principal_kind,principal_id,device_authorization_id,authorization_version
               ) VALUES($1,$2,$3,'active',clock_timestamp()+interval '15 minutes',
                   'test','human_membership',$4,$5,1)"#,
        )
        .bind(company_id)
        .bind(format!("human-membership:{membership_id}"))
        .bind(hash_principal_token(&token))
        .bind(membership_id)
        .bind(authorization_id)
        .execute(pool)
        .await
        .expect("human principal token");
        token
    }

    /// One GET through the full console router with the pinned transport bearer.
    async fn routed_read(
        pool: &PgPool,
        uri: &str,
        token: Option<&str>,
        bound_company: Option<Uuid>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header("authorization", format!("Bearer {TEST_TRANSPORT_BEARER}"));
        if let Some(token) = token {
            request = request.header(PRINCIPAL_TOKEN_HEADER, token);
        }
        if let Some(company) = bound_company {
            request = request.header(PRINCIPAL_COMPANY_HEADER, company.to_string());
        }
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-tenant-read-boundary-tests"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
        (status, body)
    }

    const TEST_PLATFORM_TOKEN: &str = "hsmp_tenant_read_boundary_platform_principal_0001";

    /// Audit F (9b946c71): any company principal could make the host run
    /// `cargo metadata`, `ps` and four filesystem walks and read host storage.
    /// The inventory is reserved to human owners/admins and the platform
    /// operator; company agents, even an owner-role agent, are refused.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rust_space_inventory_is_reserved_to_human_owners_and_admins(pool: PgPool) {
        let _env = pinned_transport_env().await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        let (company_id, agent_token, owner_id) = seed_company(&pool, "rust-space-gate").await;
        let member = human_membership_token(&pool, company_id, owner_id, "member").await;
        let viewer = human_membership_token(&pool, company_id, owner_id, "viewer").await;
        let owner = human_membership_token(&pool, company_id, owner_id, "owner").await;
        let admin = human_membership_token(&pool, company_id, owner_id, "admin").await;
        let uri = format!("/api/company/companies/{company_id}/runtime/rust-space");

        let (status, body) = routed_read(&pool, &uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "bare bearer: {body}");
        for (label, token) in [
            ("owner-role company agent", agent_token.as_str()),
            ("member", member.as_str()),
            ("viewer", viewer.as_str()),
        ] {
            let (status, body) = routed_read(&pool, &uri, Some(token), Some(company_id)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{label}: {body}");
            assert_eq!(
                body["code"], "human_owner_or_admin_required",
                "{label}: {body}"
            );
        }

        // Owners, admins and the platform operator pass the gate. They are
        // checked at the gate itself so the test does not walk the host's
        // Cargo directories.
        for token in [owner.as_str(), admin.as_str()] {
            require_company_human_owner_admin_read(
                &pool,
                company_id,
                &principal_headers(token, Some(company_id)),
                "test",
            )
            .await
            .expect("a device-authorized human owner/admin passes");
        }
        let error = require_company_human_owner_admin_read(
            &pool,
            company_id,
            &principal_headers("hsmp_not_a_token", Some(company_id)),
            "test",
        )
        .await
        .expect_err("an unknown token is refused");
        assert_eq!(error.0, StatusCode::UNAUTHORIZED);
        std::env::set_var(PLATFORM_PRINCIPAL_TOKEN_ENV, TEST_PLATFORM_TOKEN);
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "rust-space-platform-operator");
        let platform = require_company_human_owner_admin_read(
            &pool,
            company_id,
            &principal_headers(TEST_PLATFORM_TOKEN, None),
            "test",
        )
        .await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        assert_eq!(
            platform.expect("the platform operator passes"),
            "rust-space-platform-operator"
        );
    }

    /// Trusting a registered MCP server is a person's judgement, so the people
    /// who may trust it (human owners and admins) must be able to read the
    /// registry they review, even where delegation is enforced: a person can
    /// only ever hold a `company_os:tools` delegation, and owners/admins skip
    /// the delegation requirement on writes already. Plain members and viewers
    /// stay refused, and the company's own owner agent keeps its read.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn mcp_registry_list_admits_human_owners_and_admins(pool: PgPool) {
        let _env = pinned_transport_env().await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        let (company_id, agent_token, owner_id) = seed_company(&pool, "mcp-registry-read").await;
        sqlx::query(
            r#"UPDATE companies SET metadata=COALESCE(metadata,'{}'::jsonb) || jsonb_build_object(
                   'work_package_policy',jsonb_build_object(
                       'require_principal_token',true,'enforce_delegation',true))
                WHERE id=$1"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("enforce delegation");
        let member = human_membership_token(&pool, company_id, owner_id, "member").await;
        let viewer = human_membership_token(&pool, company_id, owner_id, "viewer").await;
        let owner = human_membership_token(&pool, company_id, owner_id, "owner").await;
        let admin = human_membership_token(&pool, company_id, owner_id, "admin").await;
        let uri = format!("/api/company/companies/{company_id}/connectors/registry");

        let (status, body) = routed_read(&pool, &uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "bare bearer: {body}");
        for (label, token) in [("member", member.as_str()), ("viewer", viewer.as_str())] {
            let (status, body) = routed_read(&pool, &uri, Some(token), Some(company_id)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{label}: {body}");
        }
        for (label, token) in [
            ("human owner", owner.as_str()),
            ("human admin", admin.as_str()),
            ("company agent", agent_token.as_str()),
        ] {
            let (status, body) = routed_read(&pool, &uri, Some(token), Some(company_id)).await;
            assert_eq!(status, StatusCode::OK, "{label}: {body}");
            assert!(body["connectors"].is_array(), "{label}: {body}");
        }
    }

    async fn shared_memory(pool: &PgPool, company_id: Uuid, title: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared',$2,'tenant-private body') RETURNING id",
        )
        .bind(company_id)
        .bind(title)
        .fetch_one(pool)
        .await
        .expect("seed shared memory")
    }

    fn company_read_paths(company_id: Uuid, memory_id: Uuid) -> Vec<String> {
        let memory = format!("/api/company/companies/{company_id}/memory");
        vec![
            format!("/api/company/companies/{company_id}"),
            memory.clone(),
            format!("{memory}/export.md"),
            format!("{memory}/{memory_id}"),
            format!("{memory}/{memory_id}/edges"),
            format!("{memory}/{memory_id}/lineage"),
            format!("{memory}/{memory_id}/neighborhood"),
            format!("{memory}/{memory_id}/export-jsonld"),
        ]
    }

    fn listed_company_ids(body: &Value) -> Vec<String> {
        body["companies"]
            .as_array()
            .expect("companies")
            .iter()
            .filter_map(|company| company["id"].as_str().map(str::to_owned))
            .collect()
    }

    /// Review R1: company list/get and shared-memory reads answered any holder
    /// of the transport bearer, for any company. A principal bound to its
    /// company must still be able to list exactly that company.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_and_memory_reads_are_bound_to_the_presented_principal(pool: PgPool) {
        let _env = pinned_transport_env().await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        let (alpha, alpha_token, alpha_owner) = seed_company(&pool, "r1-alpha").await;
        let (beta, _, _) = seed_company(&pool, "r1-beta").await;
        let alpha_memory = shared_memory(&pool, alpha, "alpha tenant note").await;
        let beta_memory = shared_memory(&pool, beta, "beta tenant note").await;

        // The transport bearer alone reads nothing.
        let (status, body) = routed_read(&pool, "/api/company/companies", None, None).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "bare bearer company list: {body}"
        );
        for path in company_read_paths(alpha, alpha_memory) {
            let (status, body) = routed_read(&pool, &path, None, None).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "bare bearer read of {path}: {body}"
            );
        }

        // Alpha's principal reads alpha, never beta.
        for path in company_read_paths(alpha, alpha_memory) {
            let (status, body) = routed_read(&pool, &path, Some(&alpha_token), Some(alpha)).await;
            assert!(
                status.is_success(),
                "alpha principal read of {path}: {status} {body}"
            );
        }
        let (_, listed) = routed_read(
            &pool,
            &format!("/api/company/companies/{alpha}/memory"),
            Some(&alpha_token),
            Some(alpha),
        )
        .await;
        let titles = listed["entries"]
            .as_array()
            .expect("memory entries")
            .iter()
            .filter_map(|entry| entry["title"].as_str())
            .collect::<Vec<_>>();
        assert!(titles.contains(&"alpha tenant note"), "{listed}");
        assert!(!titles.contains(&"beta tenant note"), "{listed}");
        for path in company_read_paths(beta, beta_memory) {
            for bound in [None, Some(alpha), Some(beta)] {
                let (status, body) = routed_read(&pool, &path, Some(&alpha_token), bound).await;
                assert!(
                    matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                    "alpha principal read of beta {path} (bound {bound:?}): {status} {body}"
                );
            }
        }

        // A bound principal lists exactly its own company; naming another
        // company authenticates the token against that company and fails.
        let (status, body) = routed_read(
            &pool,
            "/api/company/companies",
            Some(&alpha_token),
            Some(alpha),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "bound company list: {body}");
        assert_eq!(listed_company_ids(&body), vec![alpha.to_string()], "{body}");
        let (status, body) = routed_read(
            &pool,
            "/api/company/companies",
            Some(&alpha_token),
            Some(beta),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        let (status, body) =
            routed_read(&pool, "/api/company/companies", Some(&alpha_token), None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "unbound company list: {body}"
        );
        assert_eq!(body["code"], "principal_tenant_listing_refused", "{body}");

        // A device-authorized member of alpha reads alpha's record and memory
        // and lists alpha.
        let human = human_membership_token(&pool, alpha, alpha_owner, "member").await;
        for path in company_read_paths(alpha, alpha_memory) {
            let (status, body) = routed_read(&pool, &path, Some(&human), Some(alpha)).await;
            assert!(
                status.is_success(),
                "member read of {path}: {status} {body}"
            );
        }
        let (status, body) =
            routed_read(&pool, "/api/company/companies", Some(&human), Some(alpha)).await;
        assert_eq!(status, StatusCode::OK, "member company list: {body}");
        assert_eq!(listed_company_ids(&body), vec![alpha.to_string()], "{body}");

        // The host platform principal lists every company.
        std::env::set_var(PLATFORM_PRINCIPAL_TOKEN_ENV, TEST_PLATFORM_TOKEN);
        std::env::set_var(PLATFORM_PRINCIPAL_ENV, "r1-platform-operator");
        let (status, body) = routed_read(
            &pool,
            "/api/company/companies?include_fixtures=true",
            Some(TEST_PLATFORM_TOKEN),
            None,
        )
        .await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        assert_eq!(status, StatusCode::OK, "platform company list: {body}");
        let ids = listed_company_ids(&body);
        assert!(
            ids.contains(&alpha.to_string()) && ids.contains(&beta.to_string()),
            "{body}"
        );
    }

    /// Review R9: llm-context is addressed by task id only, so it must bind
    /// the read to the task's company. The agent-only boundary also refused
    /// the company's own owners and admins, whose Console task rail and
    /// AgentChat read it under a human session; plain members and viewers
    /// stay refused.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn task_llm_context_is_bound_to_the_tasks_company_and_open_to_its_agents_owners_and_admins(
        pool: PgPool,
    ) {
        let _env = pinned_transport_env().await;
        std::env::remove_var(PLATFORM_PRINCIPAL_TOKEN_ENV);
        std::env::remove_var(PLATFORM_PRINCIPAL_ENV);
        let (alpha, alpha_token, alpha_owner) = seed_company(&pool, "llm-alpha").await;
        let (beta, beta_token, _) = seed_company(&pool, "llm-beta").await;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'alpha private task',1) RETURNING id",
        )
        .bind(alpha)
        .fetch_one(&pool)
        .await
        .unwrap();
        let uri = format!("/api/company/tasks/{task_id}/llm-context");

        let (status, body) = routed_read(&pool, &uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "bare bearer: {body}");
        for bound in [None, Some(beta)] {
            let (status, body) = routed_read(&pool, &uri, Some(&beta_token), bound).await;
            assert!(
                matches!(
                    status,
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
                ),
                "another company's principal (bound {bound:?}): {status} {body}"
            );
            assert!(!body.to_string().contains("alpha private task"), "{body}");
        }

        let (status, body) = routed_read(&pool, &uri, Some(&alpha_token), Some(alpha)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the company's agent principal: {body}"
        );
        for role in ["owner", "admin"] {
            let human = human_membership_token(&pool, alpha, alpha_owner, role).await;
            let (status, body) = routed_read(&pool, &uri, Some(&human), Some(alpha)).await;
            assert_eq!(status, StatusCode::OK, "a device-authorized {role}: {body}");
        }
        for role in ["member", "viewer"] {
            let human = human_membership_token(&pool, alpha, alpha_owner, role).await;
            let (status, body) = routed_read(&pool, &uri, Some(&human), Some(alpha)).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "a device-authorized {role}: {body}"
            );
            assert!(!body.to_string().contains("alpha private task"), "{body}");
        }
    }
}

#[cfg(test)]
mod agent_chat_authorization_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use sqlx::PgPool;
    use tower::ServiceExt;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn agent_chat_requires_verified_principal_before_thread_or_tool_access(pool: PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        const TRANSPORT_BEARER: &str = "agent-chat-auth-transport-bearer";
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('agent-chat-auth','agent-chat-auth',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-agent-chat-auth"),
            Some(pool.clone()),
        );
        // `/agent-chat` is registered by `http_companies::router`, not by this
        // module's. Against `http_ops::router()` the request 404s before it can
        // reach any authorization code, so the 401 this test exists to prove
        // was never actually exercised.
        //
        // The handler also takes `Extension<VerifiedMutationAdmission>`, which
        // only `require_company_mutation_admission` supplies; without it axum
        // answers 500 for a missing extension. Layer the real middleware rather
        // than injecting an admission by hand: this test is specifically about
        // an *unauthenticated* caller, and the middleware refusing before the
        // handler runs is exactly the behaviour under test. It is viable here
        // because this module already pins `HSM_COMPANY_API_BEARER_TOKEN`, so
        // the transport check passes and the 401 comes from the principal
        // check, not from the transport gate.
        let response = super::super::http_companies::router()
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                require_company_mutation_admission,
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/company/companies/{company_id}/agent-chat"))
                    .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"message":"create a task","actor":"forged-owner"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let thread_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM chat_threads WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            thread_count, 0,
            "authorization must precede thread mutation"
        );

        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'chat-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_agent_chat_scope_test_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'chat-worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let delegation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','chat-worker','company_os:memory',now()+interval '1 hour',
                      'company_agent',$2,'company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let foreign_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('agent-chat-auth-foreign','foreign') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let foreign_thread_id: Uuid = sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id,actor) VALUES($1,'foreign') RETURNING id",
        )
        .bind(foreign_company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        async fn chat_status(
            state: ConsoleState,
            company_id: Uuid,
            thread_id: Uuid,
            token: &str,
        ) -> StatusCode {
            super::super::http_companies::router()
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    require_company_mutation_admission,
                ))
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/company/companies/{company_id}/agent-chat"))
                        .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                        .header("content-type", "application/json")
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .body(Body::from(
                            json!({
                                "message":"create a task",
                                "actor":"forged-owner",
                                "thread_id":thread_id,
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }

        assert_eq!(
            chat_status(state.clone(), company_id, foreign_thread_id, token).await,
            StatusCode::FORBIDDEN
        );
        sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
            .bind(delegation_id)
            .bind(super::super::work_package_governance::SCOPE_TOOLS)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            chat_status(state, company_id, foreign_thread_id, token).await,
            StatusCode::NOT_FOUND
        );
        let admission_actor: String = sqlx::query_scalar(
            "SELECT actor FROM governance_events WHERE company_id=$1 AND action='agent_chat_admitted' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(admission_actor, "chat-worker");
        let foreign_messages: i64 =
            sqlx::query_scalar("SELECT count(*) FROM chat_thread_messages WHERE thread_id=$1")
                .bind(foreign_thread_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(foreign_messages, 0);
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }
}
