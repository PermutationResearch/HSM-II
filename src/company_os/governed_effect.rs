//! One Company OS authority boundary for catalog-backed tool effects.
//!
//! A prepared effect is a durable, immutable authorization claim. The claim is
//! committed only after tenant binding, the canonical company-authority lock,
//! principal/delegation revalidation, and an active-catalog re-read have all
//! succeeded in one transaction. External or native execution starts only
//! after that commit. Revocation therefore prevents new claims without making
//! an already-dispatched external effect unknowable or unsafe to reconcile.

use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::http_api::VerifiedMutationAdmission;

pub(crate) type HttpError = (StatusCode, Json<Value>);

const EXTERNAL_MUTATION: &str = "external_mutation";
const EXTERNAL_EFFECT_APPROVAL_SCHEMA: &str = "hsm.company_os.external_effect_approval.v1";
const APPROVAL_SUMMARY_ARGS_CHARS: usize = 600;

enum ExternalEffectApproval {
    Granted(Value),
    Refused(HttpError),
}

/// Approval identity for one exact external effect. `input_digest` already
/// binds the company, tool, arguments, effect class and catalog/descriptor
/// digests, so a grant authorizes exactly this call once. The caller's
/// idempotency key is deliberately not bound: a retry of the same call after a
/// human decides must find the grant.
fn external_effect_approval_key(company_id: Uuid, tool_key: &str, input_digest: &str) -> String {
    let identity = json!({
        "schema": EXTERNAL_EFFECT_APPROVAL_SCHEMA,
        "company_id": company_id,
        "tool_key": tool_key,
        "input_digest": input_digest,
    });
    format!(
        "approval:v1:{:x}",
        Sha256::digest(identity.to_string().as_bytes())
    )
}

fn flow_uuid(flow: &Value, key: &str) -> Option<Uuid> {
    flow.get(key)
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
}

/// Run identity the request has already proven before effect preparation.
///
/// Review R10: approval admission reads a run's untrusted-input taint by run
/// id, and that id used to come from the caller's `flow`. A tainted run could
/// name another (clean) run, or omit the id, and consume an approval decided
/// before the taint. The run is now derived server-side from these sources;
/// a caller-supplied `flow.run_id` is only accepted when it names that run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AuthenticatedRunEvidence {
    /// The run of a signature-, liveness- and action-receipt-verified run
    /// capability grant (`VerifiedBoundMcpContext`).
    pub run_capability_grant: Option<Uuid>,
    /// The run of a verified, fence-active worker lease assertion.
    pub worker_lease: Option<Uuid>,
}

impl AuthenticatedRunEvidence {
    pub(crate) fn from_request(
        company_id: Uuid,
        bound: Option<&super::run_capability_actions::VerifiedBoundMcpContext>,
        worker_lease: Option<&super::run_capability_grant::WorkerLeaseAssertion>,
    ) -> Result<Self, HttpError> {
        if bound.is_some_and(|bound| bound.company_id != company_id) {
            return Err(run_binding_refused(
                "run_grant_company_mismatch",
                "the run capability grant belongs to another company",
                None,
            ));
        }
        if worker_lease.is_some_and(|claims| {
            !super::run_capability_grant::worker_lease_assertion_matches_company(claims, company_id)
        }) {
            return Err(run_binding_refused(
                "worker_lease_owner_mismatch",
                "the worker lease assertion belongs to another company",
                None,
            ));
        }
        Ok(Self {
            run_capability_grant: bound.map(|bound| bound.run_id),
            worker_lease: worker_lease.map(|claims| claims.run_id),
        })
    }
}

/// The run an effect belongs to and how the server established it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RunBinding {
    pub run_id: Option<Uuid>,
    pub source: &'static str,
}

fn run_binding_refused(code: &'static str, error: &str, claimed: Option<Uuid>) -> HttpError {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": error,
            "code": code,
            "claimed_run_id": claimed,
            "executed": false,
        })),
    )
}

/// Derive the authenticated run for one effect inside the authority
/// transaction, in this order:
///
/// * a verified run capability grant names exactly one run;
/// * else a verified worker lease names exactly one run;
/// * else a company-agent principal acts within its own live runs. A claimed
///   `flow.run_id` must be one of them; with no claim, the live run that first
///   read untrusted content is chosen, so an omitted id cannot dodge the taint
///   rule;
/// * else (a person, the platform operator) there is no run, and a claimed run
///   id cannot be authenticated and is refused.
async fn authenticated_run_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    governance: &Value,
    caller_flow: &Value,
    evidence: AuthenticatedRunEvidence,
) -> Result<RunBinding, HttpError> {
    let claimed = flow_uuid(caller_flow, "run_id");
    if caller_flow
        .get("run_id")
        .is_some_and(|value| !value.is_null())
        && claimed.is_none()
    {
        return Err(run_binding_refused(
            "run_id_invalid",
            "flow.run_id is not a run id",
            None,
        ));
    }
    if let (Some(grant_run), Some(lease_run)) =
        (evidence.run_capability_grant, evidence.worker_lease)
    {
        if grant_run != lease_run {
            return Err(run_binding_refused(
                "run_id_mismatch",
                "the run capability grant and the worker lease name different runs",
                claimed,
            ));
        }
    }
    let proven = evidence
        .run_capability_grant
        .map(|run_id| (run_id, "run_capability_grant"))
        .or_else(|| evidence.worker_lease.map(|run_id| (run_id, "worker_lease")));
    if let Some((run_id, source)) = proven {
        if claimed.is_some_and(|claimed| claimed != run_id) {
            return Err(run_binding_refused(
                "run_id_mismatch",
                "flow.run_id differs from the run this request is authenticated for",
                claimed,
            ));
        }
        return Ok(RunBinding {
            run_id: Some(run_id),
            source,
        });
    }
    let agent_id: Option<Uuid> = match governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
    {
        Some(token_id) => sqlx::query_scalar(
            r#"SELECT principal_id FROM company_principal_tokens
                WHERE company_id=$1 AND id=$2 AND principal_kind='company_agent'"#,
        )
        .bind(company_id)
        .bind(token_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| super::db_err("governed effect run binding", error))?
        .flatten(),
        None => None,
    };
    let Some(agent_id) = agent_id else {
        if claimed.is_some() {
            return Err(run_binding_refused(
                "run_id_not_authenticated",
                "this principal does not act within a run; flow.run_id cannot be honoured",
                claimed,
            ));
        }
        return Ok(RunBinding {
            run_id: None,
            source: "principal_without_run",
        });
    };
    // The untrusted-ingest ledger forces RLS; without the tenant context the
    // taint ordering below would silently see no rows.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| super::db_err("governed effect run binding", error))?;
    let live_run: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT run.id
             FROM agent_runs run
             LEFT JOIN (
                 SELECT run_id, min(first_seen_at) AS tainted_at
                   FROM company_run_untrusted_ingest
                  WHERE company_id = $1
                  GROUP BY run_id
             ) taint ON taint.run_id = run.id
            WHERE run.company_id = $1
              AND run.company_agent_id = $2
              AND run.status = 'running'
              AND ($3::uuid IS NULL OR run.id = $3)
            ORDER BY taint.tainted_at ASC NULLS LAST, run.started_at DESC, run.id
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(claimed)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| super::db_err("governed effect run binding", error))?;
    match (claimed, live_run) {
        (Some(_), None) => Err(run_binding_refused(
            "run_id_mismatch",
            "flow.run_id is not a live run of the authenticated agent",
            claimed,
        )),
        (_, Some(run_id)) => Ok(RunBinding {
            run_id: Some(run_id),
            source: "agent_live_run",
        }),
        (None, None) => Ok(RunBinding {
            run_id: None,
            source: "agent_without_live_run",
        }),
    }
}

#[allow(clippy::too_many_arguments)]
async fn admit_external_effect_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    tool_key: &str,
    effect_class: &str,
    input_digest: &str,
    args: &Value,
    caller_flow: &Value,
    run_id: Option<Uuid>,
) -> Result<ExternalEffectApproval, HttpError> {
    let approval_key = external_effect_approval_key(company_id, tool_key, input_digest);
    let shown_args: String = super::work_package_governance::redact_value(args)
        .to_string()
        .chars()
        .take(APPROVAL_SUMMARY_ARGS_CHARS)
        .collect();
    let summary = format!("Run external tool {tool_key} with {shown_args}");
    let outcome = super::tool_call_approvals::admit_approval_tx(
        tx,
        company_id,
        actor,
        run_id,
        flow_uuid(caller_flow, "task_id"),
        &approval_key,
        tool_key,
        effect_class,
        &summary,
    )
    .await
    .map_err(|error| super::db_err("governed effect approval", error))?;
    Ok(match outcome {
        super::tool_call_approvals::ToolCallApproval::Allowed {
            approval_request_id,
            decided_by,
        } => {
            let consumed: Uuid = sqlx::query_scalar(
                "SELECT consumed_receipt_id FROM company_approval_requests
                 WHERE company_id=$1 AND id=$2 AND subject_id=$3 AND status='consumed'
                 AND COALESCE(request_payload#>>'{proposal,input_digest}', $4)=$4",
            )
            .bind(company_id)
            .bind(approval_request_id)
            .bind(&approval_key)
            .bind(input_digest)
            .fetch_one(&mut **tx)
            .await
            .map_err(|e| super::db_err("bind consumed approval", e))?;
            ExternalEffectApproval::Granted(json!({
                "approval_request_id": approval_request_id,
                "consumed_receipt_id": consumed,
                "approval_key": approval_key,
                "decided_by": decided_by,
            }))
        }
        super::tool_call_approvals::ToolCallApproval::Pending {
            approval_request_id,
        } => {
            let proposal = json!({"tool_key":tool_key,"input_digest":input_digest,
                "args":super::work_package_governance::redact_value(args)});
            sqlx::query_scalar::<_,Uuid>(
                "UPDATE company_approval_requests SET request_payload=jsonb_set(request_payload,'{proposal}',$4)
                 WHERE company_id=$1 AND id=$2 AND subject_id=$3 AND status='pending' RETURNING id")
                .bind(company_id).bind(approval_request_id).bind(&approval_key).bind(SqlxJson(proposal))
                .fetch_one(&mut **tx).await
                .map_err(|e| super::db_err("bind pending proposal",e))?;
            ExternalEffectApproval::Refused((
                StatusCode::PRECONDITION_REQUIRED,
                Json(json!({
                    "error": "this tool changes something outside the company and needs a human approval; nothing was run",
                    "code": "external_effect_approval_required",
                    "status": "approval_required",
                    "approval_request_id": approval_request_id,
                    "approval_key": approval_key,
                    "tool_key": tool_key,
                    "decision_route": format!(
                        "/api/company/companies/{company_id}/tool-call-approvals/decision"
                    ),
                    "executed": false,
                })),
            ))
        }
        super::tool_call_approvals::ToolCallApproval::Rejected {
            approval_request_id,
            decided_by,
        } => ExternalEffectApproval::Refused((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "a human rejected this external tool call; nothing was run",
                "code": "external_effect_approval_rejected",
                "status": "approval_rejected",
                "approval_request_id": approval_request_id,
                "decided_by": decided_by,
                "tool_key": tool_key,
                "executed": false,
            })),
        )),
    })
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedGovernedEffect {
    pub execution_id: Uuid,
    pub company_id: Uuid,
    pub actor: String,
    pub governance: Value,
    pub tool_key: String,
    pub catalog_meta: Value,
    pub effect_class: String,
    pub input_digest: String,
    pub catalog_digest: String,
    pub descriptor_digest: String,
}

fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), canonicalize(&object[key])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

pub(crate) fn canonical_digest(value: &Value) -> String {
    let canonical = canonicalize(value);
    let bytes = serde_json::to_vec(&canonical).expect("JSON values are serializable");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Tool status records whether the adapter returned, while settlement state
/// states what that return can honestly prove about the effect itself.
pub(crate) fn settlement_state(effect_class: &str, succeeded: bool) -> &'static str {
    if succeeded {
        "committed"
    } else if matches!(effect_class, "read_only" | "network_request") {
        "failed"
    } else {
        "reconcile_required"
    }
}

pub(crate) fn receipt_lineage(execution_id: Uuid, flow: &Value, evidence_digest: &str) -> Value {
    let prepared = &flow["governed_effect"];
    json!({
        "execution_id":execution_id,
        "run_id":prepared["run_id"],
        "input_digest":prepared["input_digest"],
        "catalog_digest":prepared["catalog_digest"],
        "descriptor_digest":prepared["descriptor_digest"],
        "approval":prepared["human_approval"],
        "evidence_digest":evidence_digest,
    })
}

fn effect_binding(
    company_id: Uuid,
    tool_key: &str,
    args: &Value,
    effect_class: &str,
    catalog_digest: &str,
    descriptor_digest: &str,
) -> Value {
    json!({
        "schema": "hsm.company_os.governed_effect.binding.v1",
        "company_id": company_id,
        "tool_key": tool_key,
        "args": args,
        "effect_class": effect_class,
        "catalog_digest": catalog_digest,
        "descriptor_digest": descriptor_digest,
    })
}

impl PreparedGovernedEffect {
    /// Refuse dispatch if any server-owned adapter changed the bound call after
    /// the authority claim was committed.
    pub(crate) fn verify_dispatch(&self, company_id: Uuid, args: &Value) -> Result<(), HttpError> {
        let actual = canonical_digest(&effect_binding(
            company_id,
            &self.tool_key,
            args,
            &self.effect_class,
            &self.catalog_digest,
            &self.descriptor_digest,
        ));
        if actual == self.input_digest {
            Ok(())
        } else {
            Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "governed tool dispatch binding changed after preparation",
                    "expected_input_digest": self.input_digest,
                    "actual_input_digest": actual,
                    "execution_id": self.execution_id,
                })),
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare_catalog_effect(
    pool: &sqlx::PgPool,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    company_id: Uuid,
    tool_key: &str,
    args: &Value,
    caller_flow: &Value,
    run_evidence: AuthenticatedRunEvidence,
    required_scope: &str,
    effect_class: &str,
    descriptor_digest: &str,
    idempotency_key: Option<&str>,
) -> Result<PreparedGovernedEffect, HttpError> {
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("governed effect prepare", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, required_scope).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        required_scope,
    )
    .await?;
    let run_binding =
        authenticated_run_tx(&mut tx, company_id, &governance, caller_flow, run_evidence).await?;

    // This re-read is part of the authority transaction. A discovery result or
    // earlier catalog lookup is diagnostic only and cannot authorize dispatch.
    let catalog: Option<(SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT schema, meta
             FROM company_tool_catalog
            WHERE company_id=$1 AND tool_key=$2 AND active=TRUE
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(tool_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("governed effect catalog", error))?;
    let Some((schema, meta)) = catalog else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"tool not found or inactive at effect preparation"})),
        ));
    };
    let catalog_digest = canonical_digest(&json!({
        "tool_key": tool_key,
        "schema": schema.0.clone(),
        "meta": meta.0.clone(),
    }));
    let (effect_class, descriptor_digest, idempotency_key) = if effect_class == "openapi_auto" {
        let method = meta
            .0
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let mutating = matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE");
        let key = idempotency_key
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if mutating && key.is_none() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"idempotency_key is required for mutating OpenAPI calls"})),
            ));
        }
        if key.is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control)) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"idempotency_key must be at most 256 printable characters"})),
            ));
        }
        (
            if method == "GET" {
                "network_request".to_string()
            } else {
                "external_mutation".to_string()
            },
            canonical_digest(&json!({
                "adapter":"openapi_http",
                "tool_key":tool_key,
                "method":method,
                "base_url":meta.0.get("base_url"),
                "path":meta.0.get("path"),
                "catalog_digest":catalog_digest.clone(),
            })),
            key,
        )
    } else if effect_class == "registry_mcp_auto" {
        let promoted_effect = meta
            .0
            .get("effect_class")
            .and_then(Value::as_str)
            .unwrap_or("effectful");
        let effect_class = if promoted_effect == "read_only" {
            "read_only"
        } else {
            "external_mutation"
        };
        let key = idempotency_key
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if effect_class == "external_mutation" && key.is_none() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"idempotency_key is required for mutating MCP calls"})),
            ));
        }
        if key.is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control)) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"idempotency_key must be at most 256 printable characters"})),
            ));
        }
        (
            effect_class.to_string(),
            canonical_digest(&json!({
                "adapter":"registry_mcp",
                "tool_key":tool_key,
                "connector_id":meta.0.get("connector_id"),
                "source_digest":meta.0.get("source_digest"),
                "protocol_version":meta.0.get("protocol_version"),
                "catalog_digest":catalog_digest.clone(),
            })),
            key,
        )
    } else {
        (
            effect_class.to_string(),
            descriptor_digest.to_string(),
            idempotency_key,
        )
    };
    let input_digest = canonical_digest(&effect_binding(
        company_id,
        tool_key,
        args,
        &effect_class,
        &catalog_digest,
        &descriptor_digest,
    ));
    // An external mutation leaves the company and cannot be recalled, so it
    // consumes a human decision bound to this exact effect, in the transaction
    // that records the claim. The effect class comes from the target tool, not
    // from whichever wrapper (company_tool_call, MCP, HTTP) reached this route.
    let human_approval = if effect_class == EXTERNAL_MUTATION {
        match admit_external_effect_tx(
            &mut tx,
            company_id,
            &actor,
            tool_key,
            &effect_class,
            &input_digest,
            args,
            caller_flow,
            run_binding.run_id,
        )
        .await?
        {
            ExternalEffectApproval::Granted(approval) => Some(approval),
            ExternalEffectApproval::Refused(refusal) => {
                // Commit so the pending (or rejected) request stays visible to
                // the humans who must decide it. No effect intent was written.
                tx.commit()
                    .await
                    .map_err(|error| super::db_err("governed effect approval commit", error))?;
                return Err(refusal);
            }
        }
    } else {
        None
    };
    let execution_id = Uuid::new_v4();
    let mut flow = super::work_package_governance::redact_value(caller_flow);
    if !flow.is_object() {
        flow = json!({"caller_flow": flow});
    }
    flow["governance"] = governance.clone();
    // The stored run id is the server-derived one, never the caller's claim.
    match run_binding.run_id {
        Some(run_id) => flow["run_id"] = json!(run_id),
        None => {
            if let Some(object) = flow.as_object_mut() {
                object.remove("run_id");
            }
        }
    }
    flow["governed_effect"] = json!({
        "schema": "hsm.company_os.governed_effect.prepared.v1",
        "state": "prepared",
        "effect_class": effect_class.clone(),
        "input_digest": input_digest.clone(),
        "catalog_digest": catalog_digest.clone(),
        "descriptor_digest": descriptor_digest.clone(),
        "prepared_at": chrono::Utc::now().to_rfc3339(),
        "human_approval": human_approval,
        "run_id": run_binding.run_id,
        "run_binding": run_binding.source,
    });

    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_tool_executions
              (id,company_id,tool_key,status,args,flow,idempotency_key)
            VALUES($1,$2,$3,'running',$4,$5,$6)
            ON CONFLICT (company_id,tool_key,idempotency_key)
              WHERE idempotency_key IS NOT NULL
            DO NOTHING
            RETURNING id"#,
    )
    .bind(execution_id)
    .bind(company_id)
    .bind(tool_key)
    .bind(SqlxJson(super::work_package_governance::redact_value(args)))
    .bind(SqlxJson(&flow))
    .bind(idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("governed effect intent", error))?;
    if inserted.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"idempotency key already owns a governed effect; dispatch will not replay",
                "tool_key":tool_key,
            })),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_tool_effect_prepared",
        "tool_execution",
        &execution_id.to_string(),
        json!({
            "tool_key":tool_key,
            "effect_class":effect_class.clone(),
            "input_digest":input_digest.clone(),
            "catalog_digest":catalog_digest.clone(),
            "descriptor_digest":descriptor_digest.clone(),
            "approval":human_approval,
            "run_id":run_binding.run_id,
            "execution_authority_created":true,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("governed effect prepare commit", error))?;

    Ok(PreparedGovernedEffect {
        execution_id,
        company_id,
        actor,
        governance,
        tool_key: tool_key.to_string(),
        catalog_meta: meta.0,
        effect_class,
        input_digest,
        catalog_digest,
        descriptor_digest,
    })
}

/// Bind an already-persisted paused execution to the same immutable effect
/// identity when its one-shot resume capability is claimed. The caller owns
/// the surrounding authority/claim transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn bind_existing_catalog_effect_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    execution_id: Uuid,
    tool_key: &str,
    args: &Value,
    actor: &str,
    governance: &Value,
    effect_class: &str,
    descriptor_digest: &str,
) -> Result<PreparedGovernedEffect, HttpError> {
    let catalog: Option<(SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT schema,meta FROM company_tool_catalog
            WHERE company_id=$1 AND tool_key=$2 AND active=TRUE FOR SHARE"#,
    )
    .bind(company_id)
    .bind(tool_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| super::db_err("governed resume catalog", error))?;
    let Some((schema, meta)) = catalog else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"paused tool is inactive or missing at resume preparation"})),
        ));
    };
    let catalog_digest = canonical_digest(&json!({
        "tool_key":tool_key,
        "schema":schema.0,
        "meta":meta.0.clone(),
    }));
    let input_digest = canonical_digest(&effect_binding(
        company_id,
        tool_key,
        args,
        effect_class,
        &catalog_digest,
        descriptor_digest,
    ));
    // Merge rather than replace: fields an earlier preparation recorded, such
    // as the server-derived `run_id` and its `run_binding`, must survive a
    // resume. A paused row never had them; it stays unbound.
    let updated = sqlx::query(
        r#"UPDATE company_tool_executions
              SET flow=jsonb_set(
                    flow,'{governed_effect}',
                    COALESCE(flow->'governed_effect','{}'::jsonb)||$3::jsonb,true),
                  updated_at=NOW()
            WHERE id=$1 AND company_id=$2 AND status IN ('paused_auth','paused_approval','running')"#,
    )
    .bind(execution_id)
    .bind(company_id)
    .bind(SqlxJson(json!({
        "schema":"hsm.company_os.governed_effect.prepared.v1",
        "state":"prepared",
        "effect_class":effect_class,
        "input_digest":input_digest,
        "catalog_digest":catalog_digest,
        "descriptor_digest":descriptor_digest,
        "prepared_at":chrono::Utc::now().to_rfc3339(),
        "resume":true,
    })))
    .execute(&mut **tx)
    .await
    .map_err(|error| super::db_err("governed resume binding", error))?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"paused governed effect changed before resume claim"})),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        "authored_tool_effect_prepared",
        "tool_execution",
        &execution_id.to_string(),
        json!({
            "tool_key":tool_key,
            "effect_class":effect_class,
            "input_digest":input_digest,
            "catalog_digest":catalog_digest,
            "descriptor_digest":descriptor_digest,
            "execution_authority_created":true,
            "resume":true,
        }),
        governance,
    )
    .await?;
    Ok(PreparedGovernedEffect {
        execution_id,
        company_id,
        actor: actor.to_string(),
        governance: governance.clone(),
        tool_key: tool_key.to_string(),
        catalog_meta: meta.0,
        effect_class: effect_class.to_string(),
        input_digest,
        catalog_digest,
        descriptor_digest: descriptor_digest.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(args: &Value) -> PreparedGovernedEffect {
        let company_id = Uuid::from_u128(7);
        let catalog_digest = "sha256:catalog".to_string();
        let descriptor_digest = "sha256:descriptor".to_string();
        let input_digest = canonical_digest(&effect_binding(
            company_id,
            "write",
            args,
            "file_modification",
            &catalog_digest,
            &descriptor_digest,
        ));
        PreparedGovernedEffect {
            execution_id: Uuid::nil(),
            company_id,
            actor: "owner".into(),
            governance: json!({}),
            tool_key: "write".into(),
            catalog_meta: json!({}),
            effect_class: "file_modification".into(),
            input_digest,
            catalog_digest,
            descriptor_digest,
        }
    }

    #[test]
    fn canonical_digest_is_key_order_independent() {
        assert_eq!(
            canonical_digest(&json!({"a":1,"b":2})),
            canonical_digest(&json!({"b":2,"a":1}))
        );
    }

    #[test]
    fn prepared_effect_rejects_dispatch_input_drift() {
        let company_id = Uuid::from_u128(7);
        let effect = prepared(&json!({"path":"a","content":"one"}));
        assert!(effect
            .verify_dispatch(company_id, &json!({"content":"one","path":"a"}))
            .is_ok());
        assert!(effect
            .verify_dispatch(company_id, &json!({"path":"a","content":"two"}))
            .is_err());
        assert!(effect
            .verify_dispatch(Uuid::from_u128(8), &json!({"path":"a","content":"one"}))
            .is_err());
    }

    #[test]
    fn failed_mutations_require_reconciliation_but_read_only_failures_do_not() {
        assert_eq!(
            settlement_state("database_mutation", false),
            "reconcile_required"
        );
        assert_eq!(
            settlement_state("external_mutation", false),
            "reconcile_required"
        );
        assert_eq!(settlement_state("read_only", false), "failed");
        assert_eq!(settlement_state("network_request", false), "failed");
        assert_eq!(settlement_state("external_mutation", true), "committed");
    }
}
