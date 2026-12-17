//! RuntimePolicy activation path.
//!
//! Approved RuntimePolicyDelta rows are still inert until this module turns one
//! into an active version. Worker prompt context and terminal telemetry read the
//! active version metadata, giving us eval -> runtime plumbing without silent
//! behavior changes.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

mod monitor;

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ActiveRuntimePolicy {
    pub(crate) id: Uuid,
    pub(crate) version: String,
    pub(crate) title: String,
    pub(crate) source_delta_id: Option<Uuid>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runtime-policy/versions/:version_id/monitor",
            post(monitor::monitor_runtime_policy_version),
        )
        .route(
            "/api/company/companies/:company_id/runtime-policy/active",
            get(get_active_runtime_policy),
        )
        .route(
            "/api/company/companies/:company_id/runtime-policy/deltas/:delta_id/activate",
            post(activate_runtime_policy_delta),
        )
        .route(
            "/api/company/companies/:company_id/runtime-policy/versions/:version_id/rollback",
            post(rollback_runtime_policy_version),
        )
        .route(
            "/api/company/companies/:company_id/runtime-policy/import-best-config",
            post(import_best_config_runtime_policy),
        )
}

#[derive(Deserialize)]
struct ImportBestConfigBody {
    best_config: Value,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    activated_by: Option<String>,
    #[serde(default)]
    source_ref: Option<String>,
}

#[derive(Debug, PartialEq)]
struct BestConfigMapping {
    policy: Value,
    receipt: Value,
}

/// Map only fields that the live worker actually consumes. Everything else is
/// retained in the receipt as eval-only evidence, never smuggled into runtime
/// behavior under an opaque `hsm_runner_config` object.
fn policy_from_best_config(best: &Value, source_ref: &str) -> BestConfigMapping {
    let mut prompt_bits: Vec<String> = Vec::new();
    let mut mapped_fields = Vec::new();
    if let Some(s) = best.get("prompt_addendum").and_then(|v| v.as_str()) {
        if !s.trim().is_empty() {
            prompt_bits.push(s.trim().to_string());
            mapped_fields.push(json!({
                "source": "prompt_addendum",
                "target": "runtime_policy.prompt_addendum",
            }));
        }
    }
    let memory_source = if best.get("memory_injection_enabled").is_some() {
        Some("memory_injection_enabled")
    } else if best.get("inject_memory_context").is_some() {
        Some("inject_memory_context")
    } else {
        None
    };
    let memory_enabled = memory_source
        .and_then(|key| best.get(key))
        .and_then(Value::as_bool);
    if let (Some(source), Some(_)) = (memory_source, memory_enabled) {
        mapped_fields.push(json!({
            "source": source,
            "target": "runtime_policy.memory_injection_enabled",
        }));
    }
    let mut source_keys = best
        .as_object()
        .map(|object| object.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    source_keys.sort();
    let mapped_source_keys = mapped_fields
        .iter()
        .filter_map(|mapping| mapping.get("source").and_then(Value::as_str))
        .collect::<std::collections::BTreeSet<_>>();
    let unmapped_fields = source_keys
        .iter()
        .filter(|key| !mapped_source_keys.contains(key.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let source_bytes = serde_json::to_vec(best).unwrap_or_default();
    let source_digest = format!("sha256:{:x}", Sha256::digest(source_bytes));
    BestConfigMapping {
        policy: json!({
            "prompt_addendum": if prompt_bits.is_empty() { Value::Null } else { json!(prompt_bits.join("\n")) },
            "memory_injection_enabled": memory_enabled,
            "changes": [format!("Mapped supported fields from eval artifact: {source_ref}")],
        }),
        receipt: json!({
            "schema": "company_os.runtime_policy_mapping.v1",
            "source_ref": source_ref,
            "source_digest": source_digest,
            "source_keys": source_keys,
            "mapped_fields": mapped_fields,
            "unmapped_eval_only_fields": unmapped_fields,
            "activation": "none_pending_review_and_verification",
        }),
    }
}

/// `POST .../runtime-policy/import-best-config` — map eval `best_config.json`
/// into the review-only RuntimePolicyDelta inbox. It must still pass separate
/// review, verification, and activation before any worker sees it.
async fn import_best_config_runtime_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ImportBestConfigBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::verify_company(pool, company_id).await?;

    if !body.best_config.is_object() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "best_config must be a JSON object" })),
        ));
    }

    let claimed_actor = body
        .activated_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "Eval best_config import".to_string());
    let source_ref = body
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("best_config.json")
        .to_string();
    let mapping = policy_from_best_config(&body.best_config, &source_ref);
    let candidate_digest = runtime_policy_digest(&mapping.policy);
    let evidence = json!({
        "source": "meta_harness",
        "source_ref": source_ref,
        "mapping_receipt": mapping.receipt.clone(),
        "gate_passed": false,
        "gate_status": "pending_review_and_verification",
    });

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    if claimed_actor
        .as_deref()
        .is_some_and(|claimed| claimed != actor)
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"activated_by does not match authenticated principal"})),
        ));
    }
    let proposer_principal_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"active proposer principal identity required"})),
        )
    })?;
    let delta_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_policy_deltas
           (company_id, source, source_ref, title, rationale, delta, evidence, proposed_by)
           VALUES ($1, 'meta_harness', $2, $3, $4, $5, $6, $7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&source_ref)
    .bind(&title)
    .bind(format!(
        "Explicit runtime mapping from eval artifact {source_ref}"
    ))
    .bind(SqlxJson(mapping.policy.clone()))
    .bind(SqlxJson(evidence))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'runtime_policy_delta_proposed','runtime_policy_delta',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(delta_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "source":"meta_harness",
            "source_ref":source_ref,
            "status":"pending_review",
            "activation":"none",
            "proposed_by_principal_id":proposer_principal_id,
        }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'runtime_policy_best_config_mapped', 'runtime_policy_delta', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(delta_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "title":title,
            "source_ref":source_ref,
            "mapping_receipt":mapping.receipt.clone(),
            "status":"pending_review",
            "activation":"none",
        }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "runtime_policy_delta_id": delta_id,
        "candidate_digest":candidate_digest,
        "status": "pending_review",
        "active": false,
        "activation": "none",
        "policy": mapping.policy,
        "mapping_receipt": mapping.receipt,
        "message": "best_config mapped to a review-only RuntimePolicyDelta; live worker behavior is unchanged",
    })))
}

#[derive(Deserialize)]
struct ActivatePolicyBody {
    #[serde(default)]
    activated_by: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    evaluation_run_id: Option<Uuid>,
    #[serde(default)]
    canary_run_id: Option<Uuid>,
    #[serde(default)]
    rollback_plan: Value,
}

#[derive(sqlx::FromRow)]
struct RuntimePolicyActivationRow {
    title: String,
    policy: SqlxJson<Value>,
    proposal_evidence: SqlxJson<Value>,
    status: String,
    verified_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(sqlx::FromRow)]
struct RuntimePolicyBaselineRow {
    id: Uuid,
    version: String,
    policy: SqlxJson<Value>,
}

#[derive(sqlx::FromRow)]
struct RuntimePolicyEvalRow {
    candidate: String,
    scorer_version: Option<String>,
    n_tasks: i32,
    passed: bool,
    summary: SqlxJson<Value>,
    dataset_content_hash: Option<String>,
}

pub(crate) fn runtime_policy_digest(policy: &Value) -> String {
    super::governed_effect::canonical_digest(&json!({
        "schema":"hsm.company_os.runtime_policy.v1",
        "policy":policy,
    }))
}

pub(crate) fn no_active_policy_digest() -> String {
    super::governed_effect::canonical_digest(&json!({
        "schema":"hsm.company_os.runtime_policy_baseline.v1",
        "state":"no_active_policy",
    }))
}

fn rollback_plan_present(plan: &Value) -> bool {
    match plan {
        Value::String(value) => !value.trim().is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        _ => false,
    }
}

async fn require_runtime_policy_eval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Option<Uuid>,
    evaluation_kind: &'static str,
    candidate_digest: &str,
    baseline_digest: &str,
    state_first_candidate: bool,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let run_id = run_id.ok_or_else(|| {
        super::promotion_gates::gate_error(
            if evaluation_kind == "held_out" {
                "runtime_policy_evaluation_required"
            } else {
                "runtime_policy_canary_required"
            },
            if evaluation_kind == "held_out" {
                "Runtime policy activation requires a server-recorded held-out evaluation run"
            } else {
                "Runtime policy activation requires a server-recorded bounded canary run"
            },
            json!({"evaluation_kind":evaluation_kind}),
        )
    })?;
    let run = sqlx::query_as::<_, RuntimePolicyEvalRow>(
        r#"SELECT candidate,scorer_version,n_tasks,passed,summary,dataset_content_hash
             FROM company_eval_runs
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| {
        super::promotion_gates::gate_error(
            "runtime_policy_eval_run_not_found",
            "The cited evaluation run does not exist in this company",
            json!({"run_id":run_id,"evaluation_kind":evaluation_kind}),
        )
    })?;
    let current_dataset_hash: String =
        sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_err)?;
    let summary = &run.summary.0;
    let common_binding_valid = run.candidate == candidate_digest
        && run.passed
        && run.n_tasks > 0
        && run
            .scorer_version
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        && run.dataset_content_hash.as_deref() == Some(current_dataset_hash.as_str())
        && summary.get("promotion_domain").and_then(Value::as_str) == Some("runtime_policy")
        && summary.get("evaluation_kind").and_then(Value::as_str) == Some(evaluation_kind)
        && summary.get("candidate_digest").and_then(Value::as_str) == Some(candidate_digest);
    let canary_binding_valid = evaluation_kind != "bounded_canary"
        || (summary.get("baseline_digest").and_then(Value::as_str) == Some(baseline_digest)
            && summary
                .get("rollback_target_digest")
                .and_then(Value::as_str)
                == Some(baseline_digest)
            && summary.get("bounded").and_then(Value::as_bool) == Some(true)
            && summary.get("rollback_ready").and_then(Value::as_bool) == Some(true)
            && summary
                .get("traffic_bps")
                .and_then(Value::as_u64)
                .is_some_and(|value| (1..=1000).contains(&value)));
    let state_first_binding_valid = !state_first_candidate
        || (summary
            .pointer("/execution_context_eval/schema")
            .and_then(Value::as_str)
            == Some("hsm.company_os.execution-state.eval-report.v1")
            && summary.pointer("/execution_context_eval/required_workflow_lengths")
                == Some(&json!([25, 50, 100]))
            && summary
                .pointer("/execution_context_eval/empirical_promotion_gate_passed")
                .and_then(Value::as_bool)
                == Some(true)
            && summary
                .pointer("/execution_context_eval/gate_reasons")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            && ["current_transcript", "current_compaction", "state_first"]
                .into_iter()
                .all(|required_lane| {
                    summary
                        .pointer("/execution_context_eval/summaries")
                        .and_then(Value::as_array)
                        .is_some_and(|summaries| {
                            summaries.iter().any(|lane| {
                                lane.get("lane").and_then(Value::as_str) == Some(required_lane)
                            })
                        })
                })
            && summary
                .pointer("/quality_ratchet/state")
                .and_then(Value::as_str)
                == Some("clears"));
    if !common_binding_valid || !canary_binding_valid || !state_first_binding_valid {
        return Err(super::promotion_gates::gate_error(
            "runtime_policy_eval_run_not_eligible",
            "The exact candidate must have current, passed, digest-bound evaluation evidence",
            json!({
                "run_id":run_id,
                "evaluation_kind":evaluation_kind,
                "expected_candidate_digest":candidate_digest,
                "expected_baseline_digest":baseline_digest,
                "passed":run.passed,
                "n_tasks":run.n_tasks,
                "dataset_current":run.dataset_content_hash.as_deref() == Some(current_dataset_hash.as_str()),
                "state_first_evidence_required":state_first_candidate,
                "state_first_evidence_valid":state_first_binding_valid,
            }),
        ));
    }
    Ok(run_id)
}

#[derive(Deserialize)]
struct RollbackPolicyBody {
    #[serde(default, rename = "actor")]
    _actor: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    expected_candidate_digest: String,
    #[serde(default)]
    expected_baseline_digest: String,
}

pub(crate) async fn active_runtime_policy(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Option<ActiveRuntimePolicy>, sqlx::Error> {
    sqlx::query_as::<_, ActiveRuntimePolicy>(
        r#"SELECT id, version, title, source_delta_id
           FROM runtime_policy_versions
           WHERE company_id = $1 AND is_active = true
           ORDER BY activated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

/// Active policy metadata plus the stored policy JSON document for worker context application.
pub async fn active_runtime_policy_document(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Option<(ActiveRuntimePolicy, Value)>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        version: String,
        title: String,
        source_delta_id: Option<Uuid>,
        policy: SqlxJson<Value>,
    }
    let row = sqlx::query_as::<_, Row>(
        r#"SELECT id, version, title, source_delta_id, policy
           FROM runtime_policy_versions
           WHERE company_id = $1 AND is_active = true
           ORDER BY activated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| {
        (
            ActiveRuntimePolicy {
                id: r.id,
                version: r.version,
                title: r.title,
                source_delta_id: r.source_delta_id,
            },
            r.policy.0,
        )
    }))
}

async fn get_active_runtime_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(rpv)::jsonb
           FROM runtime_policy_versions rpv
           WHERE rpv.company_id = $1 AND rpv.is_active = true
           ORDER BY rpv.activated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    let active_runtime_policy = row.map(|row| row.0);
    let active_runtime_policy_digest = active_runtime_policy
        .as_ref()
        .and_then(|row| row.get("policy"))
        .map(runtime_policy_digest)
        .unwrap_or_else(no_active_policy_digest);
    let rollback_binding = active_runtime_policy.as_ref().and_then(|row| {
        Some(json!({"version_id":row.get("id")?, "expected_candidate_digest":active_runtime_policy_digest, "expected_baseline_digest":row.pointer("/evidence/rollback/target_digest")?}))
    });
    Ok(Json(json!({
        "rollback_binding":rollback_binding,
        "active_runtime_policy":active_runtime_policy,
        "active_runtime_policy_digest":active_runtime_policy_digest,
        "worker_context": "active policy metadata is injected into execute-worker prompts",
        "telemetry": "terminal task_run telemetry governance events cite the active policy version"
    })))
}

async fn activate_runtime_policy_delta(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ActivatePolicyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let version = body
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("runtime-policy-{delta_id}"));

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let human_authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db_err)?;
    let effect_class = "identity_or_permission_change";
    let refusal = match &human_authority {
        None => Some(super::tool_call_approvals::human_membership_required()),
        Some(authority) => super::agent_oversight::effect_authority_refusal(
            effect_class,
            &authority.role,
            "activating a runtime policy delta",
        ),
    };
    if let Some(refusal) = refusal {
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "runtime_policy_activation_refused",
            "runtime_policy_delta",
            delta_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let human_authority = human_authority.expect("refused above when absent");
    let required_authority =
        super::agent_oversight::required_authority_for_effect_class(effect_class);
    if body
        .activated_by
        .as_deref()
        .map(str::trim)
        .is_some_and(|claimed| !claimed.is_empty() && claimed != actor)
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"activated_by does not match authenticated principal"})),
        ));
    }
    let delta = sqlx::query_as::<_, RuntimePolicyActivationRow>(
        r#"SELECT title,delta AS policy,evidence AS proposal_evidence,status,verified_at
             FROM runtime_policy_deltas
            WHERE id=$1 AND company_id=$2
            FOR UPDATE"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"runtime policy delta not found"})),
        )
    })?;
    if delta.status != "approved_review" || delta.verified_at.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"delta must have completed verification and approved review before activation",
                "status":delta.status,
                "verified":delta.verified_at.is_some(),
            })),
        ));
    }
    let proposer_and_verifier: Option<(Uuid, Uuid, Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT proposed.id,
                  (proposed.payload->>'proposed_by_principal_id')::uuid,
                  verified.id,
                  (verified.payload->>'verifier_principal_id')::uuid
             FROM LATERAL (
                    SELECT id,payload FROM governance_events
                     WHERE company_id=$1 AND action='runtime_policy_delta_proposed'
                       AND subject_type='runtime_policy_delta' AND subject_id=$2
                       AND origin='system'
                     ORDER BY created_at ASC,id ASC LIMIT 1
                  ) proposed
             CROSS JOIN LATERAL (
                    SELECT id,payload FROM governance_events
                     WHERE company_id=$1 AND action='runtime_policy_delta_verified'
                       AND subject_type='runtime_policy_delta' AND subject_id=$2
                       AND origin='system'
                     ORDER BY created_at DESC,id DESC LIMIT 1
                  ) verified"#,
    )
    .bind(company_id)
    .bind(delta_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some((
        proposal_receipt_id,
        proposer_principal_id,
        verification_receipt_id,
        verifier_principal_id,
    )) = proposer_and_verifier
    else {
        return Err(super::promotion_gates::gate_error(
            "runtime_policy_identity_receipts_required",
            "Activation requires immutable system receipts for the proposer and verifier",
            json!({}),
        ));
    };
    let review_receipt: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, (payload->>'reviewer_membership_id')::uuid FROM governance_events
            WHERE company_id=$1 AND action='runtime_policy_delta_reviewed'
              AND subject_type='runtime_policy_delta' AND subject_id=$2
              AND origin='system' AND payload->>'decision'='approve'
            ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(delta_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let (review_receipt_id, reviewer_principal_id) = review_receipt.ok_or_else(|| {
        super::promotion_gates::gate_error(
            "runtime_policy_review_receipt_required",
            "Activation requires an authenticated approved-review receipt",
            json!({}),
        )
    })?;
    // Defense-in-depth: activation is a separate mutation-authority path and
    // must verify the reviewer identity in the immutable approval receipt,
    // rather than relying only on the earlier review-time check. Receipts
    // without a reviewer principal cannot prove independent review and fail
    // closed.
    let reviewer_principal_id = reviewer_principal_id.ok_or_else(|| {
        super::promotion_gates::gate_error(
            "runtime_policy_reviewer_principal_required",
            "Activation requires an approved-review receipt with an authenticated reviewer principal",
            json!({}),
        )
    })?;
    if reviewer_principal_id == proposer_principal_id
        || reviewer_principal_id == verifier_principal_id
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"runtime policy reviewer must be distinct from proposer and verifier"}),
            ),
        ));
    }
    let activator_principal_id = human_authority.membership_id;
    if activator_principal_id == proposer_principal_id
        || activator_principal_id == verifier_principal_id
        || activator_principal_id == reviewer_principal_id
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"runtime policy activator must be distinct from proposer, verifier, and reviewer"}),
            ),
        ));
    }
    let baseline = sqlx::query_as::<_, RuntimePolicyBaselineRow>(
        r#"SELECT id,version,policy FROM runtime_policy_versions
            WHERE company_id=$1 AND is_active=true
            ORDER BY activated_at DESC LIMIT 1
            FOR UPDATE"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    super::governed_prompt::prompt_layers_from_runtime_policy(&delta.policy.0).map_err(
        |error| {
            super::promotion_gates::gate_error(
                "runtime_policy_prompt_program_invalid",
                "Activation refused an invalid or constitution-replacing prompt program",
                json!({"reason":format!("{error:?}")}),
            )
        },
    )?;
    let candidate_digest = runtime_policy_digest(&delta.policy.0);
    let baseline_digest = baseline
        .as_ref()
        .map(|row| runtime_policy_digest(&row.policy.0))
        .unwrap_or_else(no_active_policy_digest);
    if delta.policy.0.get("prompt_program").is_some() {
        let proposed_baseline = delta
            .proposal_evidence
            .0
            .get("base_policy_digest")
            .and_then(Value::as_str);
        if proposed_baseline != Some(baseline_digest.as_str()) {
            return Err(super::promotion_gates::gate_error(
                "runtime_policy_prompt_baseline_changed",
                "Prompt activation requires the exact active policy baseline that the proposal cloned",
                json!({
                    "proposed_baseline_digest":proposed_baseline,
                    "active_baseline_digest":baseline_digest,
                }),
            ));
        }
    }
    let state_first_candidate = delta
        .policy
        .0
        .pointer("/execution_context/mode")
        .and_then(Value::as_str)
        == Some("state_first");
    let evaluation_receipt_id = require_runtime_policy_eval_tx(
        &mut tx,
        company_id,
        body.evaluation_run_id,
        "held_out",
        &candidate_digest,
        &baseline_digest,
        state_first_candidate,
    )
    .await?;
    let canary_receipt_id = require_runtime_policy_eval_tx(
        &mut tx,
        company_id,
        body.canary_run_id,
        "bounded_canary",
        &candidate_digest,
        &baseline_digest,
        state_first_candidate,
    )
    .await?;
    if body.evaluation_run_id == body.canary_run_id {
        return Err(super::promotion_gates::gate_error(
            "runtime_policy_distinct_canary_required",
            "Held-out evaluation and bounded canary must be distinct recorded runs",
            json!({}),
        ));
    }
    let gate_verdict = super::promotion_gates::require_activation_evidence(
        super::promotion_gates::PromotionDomain::RuntimePolicy,
        &super::promotion_gates::ActivationEvidence {
            candidate_digest: candidate_digest.clone(),
            baseline_digest: Some(baseline_digest.clone()),
            proposer_principal_id,
            verifier_principal_id,
            held_out_evaluation: super::promotion_gates::EvidenceDisposition::Verified {
                receipt_id: evaluation_receipt_id,
            },
            canary: super::promotion_gates::EvidenceDisposition::Verified {
                receipt_id: canary_receipt_id,
            },
            rollback_target_digest: Some(baseline_digest.clone()),
            rollback_plan_present: rollback_plan_present(&body.rollback_plan),
        },
    )?;
    let rollout_plan = monitor::freeze_criteria_tx(&mut tx, company_id).await?;
    let activation_evidence = json!({
        "rollout":rollout_plan,
        "schema":"hsm.company_os.runtime_policy_activation.v1",
        "effect_class":effect_class,
        "required_authority":required_authority,
        "human_authority":{
            "principal_token_id":human_authority.token_id,
            "membership_id":human_authority.membership_id,
            "human_identity_id":human_authority.human_identity_id,
            "role":human_authority.role,
        },
        "proposal_evidence":delta.proposal_evidence.0,
        "gate":gate_verdict,
        "proposal_receipt_id":proposal_receipt_id,
        "verification_receipt_id":verification_receipt_id,
        "review_receipt_id":review_receipt_id,
        "evaluation_run_id":evaluation_receipt_id,
        "canary_run_id":canary_receipt_id,
        "state_first_evidence_required":state_first_candidate,
        "rollback":{
            "target_version_id":baseline.as_ref().map(|row| row.id),
            "target_version":baseline.as_ref().map(|row| row.version.as_str()),
            "target_digest":baseline_digest,
            "plan":body.rollback_plan,
        },
    });
    sqlx::query(
        "UPDATE runtime_policy_versions SET is_active = false WHERE company_id = $1 AND is_active = true",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_policy_versions
           (company_id, source_delta_id, version, title, policy, evidence, activated_by, is_active)
           VALUES ($1, $2, $3, $4, $5, $6, $7, true)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(delta_id)
    .bind(&version)
    .bind(&delta.title)
    .bind(delta.policy)
    .bind(SqlxJson(activation_evidence.clone()))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'runtime_policy_activated', 'runtime_policy_version', $3, $4, 'high', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(version_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "source_delta_id":delta_id,
            "version":version,
            "title":delta.title,
            "activation_evidence":activation_evidence,
        }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "runtime_policy_version_id": version_id,
        "version": version,
        "active": true,
        "source_delta_id": delta_id
    })))
}

async fn rollback_runtime_policy_version(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path((company_id, version_id)): Path<(Uuid, Uuid)>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RollbackPolicyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let refusal_actor = admission.actor.clone();
    let result = rollback_runtime_policy_version_inner(
        State(st.clone()),
        headers,
        Path((company_id, version_id)),
        Extension(admission),
        Json(body),
    )
    .await;
    if let Err((status, Json(error))) = &result {
        if status.is_client_error() {
            super::http_worker::record_governance_refusal(
                &st,
                company_id,
                &refusal_actor,
                "runtime_policy_rollback_refused",
                "runtime_policy_version",
                version_id.to_string(),
                *status,
                error,
            )
            .await;
        }
    }
    result
}

async fn rollback_runtime_policy_version_inner(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path((company_id, version_id)): Path<(Uuid, Uuid)>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RollbackPolicyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            super::promotion_gates::gate_error(
                "runtime_policy_rollback_reason_required",
                "An attributable human rollback reason is required",
                json!({}),
            )
        })?;

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let human = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db_err)?
    .ok_or_else(super::tool_call_approvals::human_membership_required)?;
    if let Some(refusal) = super::agent_oversight::effect_authority_refusal(
        "identity_or_permission_change",
        &human.role,
        "rolling back an active runtime policy",
    ) {
        return Err(refusal);
    }
    let target: Option<(SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT evidence,policy FROM runtime_policy_versions
            WHERE id=$1 AND company_id=$2 AND is_active=true
            FOR UPDATE"#,
    )
    .bind(version_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some((target_evidence, target_policy)) = target else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "active runtime policy version not found"})),
        ));
    };
    let candidate_digest = runtime_policy_digest(&target_policy.0);
    let baseline_digest = target_evidence
        .0
        .pointer("/rollback/target_digest")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            super::promotion_gates::gate_error(
                "runtime_policy_rollback_baseline_unbound",
                "Activation lacks an exact baseline digest",
                json!({}),
            )
        })?;
    if candidate_digest != body.expected_candidate_digest
        || baseline_digest != body.expected_baseline_digest
    {
        return Err(super::promotion_gates::gate_error(
            "runtime_policy_rollback_generation_changed",
            "Expected candidate/baseline must match this active immutable generation",
            json!({}),
        ));
    }
    let rollback_target_version_id = target_evidence
        .0
        .pointer("/rollback/target_version_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok());
    let recomputed_baseline = if let Some(id) = rollback_target_version_id {
        let policy: Option<SqlxJson<Value>> = sqlx::query_scalar("SELECT policy FROM runtime_policy_versions WHERE company_id=$1 AND id=$2 AND is_active=false AND rolled_back_at IS NULL FOR UPDATE").bind(company_id).bind(id).fetch_optional(&mut *tx).await.map_err(db_err)?;
        policy.map(|p| runtime_policy_digest(&p.0)).ok_or_else(|| {
            super::promotion_gates::gate_error(
                "runtime_policy_rollback_target_unavailable",
                "The exact original baseline is not restorable",
                json!({}),
            )
        })?
    } else {
        no_active_policy_digest()
    };
    if recomputed_baseline != baseline_digest {
        return Err(super::promotion_gates::gate_error(
            "runtime_policy_rollback_baseline_changed",
            "Original baseline content no longer matches activation",
            json!({}),
        ));
    }
    let affected = sqlx::query(
        r#"UPDATE runtime_policy_versions
           SET is_active = false, rolled_back_at = now(), rollback_reason = $1
           WHERE id = $2 AND company_id = $3 AND is_active = true"#,
    )
    .bind(reason)
    .bind(version_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?
    .rows_affected();

    debug_assert_eq!(affected, 1);
    let restored_version_id = if let Some(rollback_target_version_id) = rollback_target_version_id {
        let restored: Option<Uuid> = sqlx::query_scalar(
            r#"UPDATE runtime_policy_versions
                  SET is_active=true
                WHERE id=$1 AND company_id=$2 AND is_active=false AND rolled_back_at IS NULL
                RETURNING id"#,
        )
        .bind(rollback_target_version_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        Some(restored.ok_or_else(|| {
            super::promotion_gates::gate_error(
                "runtime_policy_rollback_target_unavailable",
                "The exact recorded rollback baseline is no longer restorable",
                json!({"rollback_target_version_id":rollback_target_version_id}),
            )
        })?)
    } else {
        None
    };

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'runtime_policy_rolled_back', 'runtime_policy_version', $3, $4, 'high', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(version_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "reason":reason,
            "human_identity_id":human.human_identity_id,
            "candidate_digest":candidate_digest,
            "baseline_digest":baseline_digest,
            "restored_runtime_policy_version_id":restored_version_id,
            "restored_bootstrap_no_policy":restored_version_id.is_none(),
        }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "runtime_policy_version_id": version_id,
        "active": false,
        "rolled_back": true,
        "restored_runtime_policy_version_id":restored_version_id,
    })))
}

fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.runtime_policy_activation", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    /// Seed an owner principal and the admission axum's central middleware would have inserted,
    /// so a handler that now revalidates inside its own transaction is exercised with a real
    /// verified identity rather than an assumed one.
    async fn seed_policy_principal(
        pool: &PgPool,
        company_id: Uuid,
        name: &str,
    ) -> (HeaderMap, super::super::http_api::VerifiedMutationAdmission) {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_runtime_policy_{name}");
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4) ON CONFLICT (token_hash) DO NOTHING",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: delegate the policy scope.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::SCOPE_POLICY)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        (
            headers,
            super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: name.to_string(),
                platform_authority: false,
            },
        )
    }

    #[test]
    fn best_config_mapping_applies_only_live_supported_fields() {
        let best = json!({
            "prompt_addendum": "Cite sources.",
            "inject_memory_context": true,
            "context_top_k": 9,
            "llm_temperature": 0.2,
        });
        let mapped = policy_from_best_config(&best, "runs/example/best_config.json");

        assert_eq!(mapped.policy["memory_injection_enabled"], true);
        assert_eq!(mapped.policy["prompt_addendum"], "Cite sources.");
        assert!(mapped.policy.get("hsm_runner_config").is_none());
        assert_eq!(
            mapped.receipt["unmapped_eval_only_fields"],
            json!(["context_top_k", "llm_temperature"])
        );
        assert_eq!(
            mapped.receipt["activation"],
            "none_pending_review_and_verification"
        );
        assert!(mapped.receipt["source_digest"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:")));
    }

    #[test]
    fn best_config_mapping_does_not_claim_invalid_memory_field_is_live() {
        let mapped = policy_from_best_config(
            &json!({"inject_memory_context":"yes", "context_top_k":4}),
            "best_config.json",
        );
        assert!(mapped.policy["memory_injection_enabled"].is_null());
        assert_eq!(
            mapped.receipt["unmapped_eval_only_fields"],
            json!(["context_top_k", "inject_memory_context"])
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_rollout_window_is_unknown_even_when_scores_pass(pool: PgPool) {
        let company: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES('stale-rollout','Stale Rollout') RETURNING id").fetch_one(&pool).await.unwrap();
        let human = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool, company, "observer", "owner",
        )
        .await;
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            human.principal_token.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id: company,
            actor: human.actor,
            platform_authority: false,
        };
        sqlx::query("INSERT INTO company_eval_kill_criteria(company_id,label,metric,comparator,threshold,window_n,scorer_version) VALUES($1,'score floor','mean_score','lt',0.7,1,'frozen-scorer')").bind(company).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        let plan = monitor::freeze_criteria_tx(&mut tx, company).await.unwrap();
        tx.commit().await.unwrap();
        let policy = json!({"prompt_addendum":"stable candidate"});
        let candidate = runtime_policy_digest(&policy);
        let baseline = no_active_policy_digest();
        let version:Uuid=sqlx::query_scalar("INSERT INTO runtime_policy_versions(company_id,version,title,policy,evidence,activated_by,is_active,activated_at) VALUES($1,'old','Old',$2,$3,'observer',true,now()-interval '48 hours') RETURNING id")
            .bind(company).bind(SqlxJson(policy)).bind(SqlxJson(json!({"rollout":plan,"rollback":{"target_version_id":null,"target_digest":baseline}}))).fetch_one(&pool).await.unwrap();
        let dataset: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company)
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO company_eval_runs(company_id,candidate,scorer_version,n_tasks,mean_score,passed,summary,dataset_content_hash,finished_at) VALUES($1,$2,'frozen-scorer',1,0.9,true,$3,$4,now()-interval '25 hours')")
            .bind(company).bind(&candidate).bind(SqlxJson(json!({"promotion_domain":"runtime_policy","evaluation_kind":"rollout","candidate_digest":candidate,"baseline_digest":baseline,"runtime_policy_version_id":version}))).bind(dataset).execute(&pool).await.unwrap();
        let result=monitor::monitor_runtime_policy_version(State(ConsoleState::new(std::path::PathBuf::from("/tmp/stale-rollout"),Some(pool.clone()))),headers,Path((company,version)),Extension(admission),Json(serde_json::from_value(json!({"expected_candidate_digest":candidate,"expected_baseline_digest":baseline})).unwrap())).await.unwrap().0;
        assert_eq!(result["state"], "unknown");
        let observation: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT observations FROM runtime_policy_rollout_observations WHERE id=$1",
        )
        .bind(Uuid::parse_str(result["observation_id"].as_str().unwrap()).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(observation.0["criteria"][0]["window_fresh"], false);
        assert_eq!(
            observation.0["criteria"][0]["observed_values"],
            json!([0.9]),
            "a passing but stale actual evaluation must not clear the rollout"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn best_config_import_is_review_only_and_does_not_replace_live_policy(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('runtime-mapping','Runtime Mapping') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/runtime-mapping"),
            Some(pool.clone()),
        );
        let (principal_headers, admission) =
            seed_policy_principal(&pool, company_id, "runtime-mapping-operator").await;
        let response = import_best_config_runtime_policy(
            State(state),
            Path(company_id),
            principal_headers,
            Extension(admission),
            Json(ImportBestConfigBody {
                best_config: json!({"inject_memory_context":true,"context_top_k":8}),
                title: Some("candidate".into()),
                activated_by: None,
                source_ref: Some("runs/candidate/best_config.json".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response["active"], false);
        assert_eq!(response["status"], "pending_review");
        let active_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM runtime_policy_versions WHERE company_id=$1 AND is_active=true",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active_count, 0);
        let delta: (String, SqlxJson<Value>) =
            sqlx::query_as("SELECT status,evidence FROM runtime_policy_deltas WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(delta.0, "pending_review");
        assert_eq!(
            delta.1 .0["mapping_receipt"]["unmapped_eval_only_fields"],
            json!(["context_top_k"])
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn activation_requires_bound_eval_and_canary_then_rollback_restores_baseline(
        pool: PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('runtime-gated-activation','Runtime Gated Activation') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let _ = seed_policy_principal(&pool, company_id, "policy-proposer").await;
        let verifier = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "policy-verifier",
            "owner",
        )
        .await;
        let reviewer = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "policy-reviewer",
            "owner",
        )
        .await;
        let activator = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "policy-activator",
            "owner",
        )
        .await;
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            activator.principal_token.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: activator.actor,
            platform_authority: false,
        };
        let proposer_principal_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='policy-proposer'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let verifier_principal_id = verifier.membership_id;
        let baseline_policy = json!({"prompt_addendum":"baseline"});
        let candidate_policy = json!({"prompt_addendum":"candidate"});
        let baseline_version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO runtime_policy_versions
               (company_id,version,title,policy,evidence,activated_by,is_active)
               VALUES($1,'baseline-v1','Baseline',$2,'{}','bootstrap',true)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(baseline_policy.clone()))
        .fetch_one(&pool)
        .await
        .unwrap();
        let delta_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO runtime_policy_deltas
               (company_id,source,title,rationale,delta,evidence,proposed_by,status,
                review_decision,reviewed_by,reviewed_at,verifier,verified_at)
               VALUES($1,'test','Candidate','gate test',$2,$3,'policy-proposer',
                      'approved_review','approve','policy-reviewer',now(),
                      'policy-verifier',now()) RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(candidate_policy.clone()))
        .bind(SqlxJson(json!({"source":"test"})))
        .fetch_one(&pool)
        .await
        .unwrap();
        for (actor, action, payload) in [
            (
                "policy-proposer",
                "runtime_policy_delta_proposed",
                json!({"proposed_by_principal_id":proposer_principal_id}),
            ),
            (
                "policy-verifier",
                "runtime_policy_delta_verified",
                json!({"verifier_principal_id":verifier_principal_id}),
            ),
            (
                "policy-reviewer",
                "runtime_policy_delta_reviewed",
                json!({"decision":"approve","reviewer_membership_id":reviewer.membership_id}),
            ),
        ] {
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,$2,$3,'runtime_policy_delta',$4,$5,'info','system')"#,
            )
            .bind(company_id)
            .bind(actor)
            .bind(action)
            .bind(delta_id.to_string())
            .bind(SqlxJson(payload))
            .execute(&pool)
            .await
            .unwrap();
        }
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/runtime-gated-activation"),
            Some(pool.clone()),
        );
        let missing = activate_runtime_policy_delta(
            State(state.clone()),
            Path((company_id, delta_id)),
            headers.clone(),
            Extension(admission.clone()),
            Json(ActivatePolicyBody {
                activated_by: None,
                version: Some("candidate-v2".into()),
                evaluation_run_id: None,
                canary_run_id: None,
                rollback_plan: json!({"steps":["restore baseline-v1"]}),
            }),
        )
        .await
        .expect_err("caller-authored proposal evidence cannot replace recorded eval evidence");
        assert_eq!(missing.1 .0["error"], "runtime_policy_evaluation_required");
        let candidate_digest = runtime_policy_digest(&candidate_policy);
        let baseline_digest = runtime_policy_digest(&baseline_policy);
        let dataset_hash: String =
            sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let held_out_run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_eval_runs
               (company_id,candidate,scorer_version,n_tasks,passed,summary,dataset_content_hash)
               VALUES($1,$2,'test-scorer-v1',3,true,$3,$4) RETURNING id"#,
        )
        .bind(company_id)
        .bind(&candidate_digest)
        .bind(SqlxJson(json!({
            "promotion_domain":"runtime_policy",
            "evaluation_kind":"held_out",
            "candidate_digest":candidate_digest,
        })))
        .bind(&dataset_hash)
        .fetch_one(&pool)
        .await
        .unwrap();
        let canary_run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_eval_runs
               (company_id,candidate,scorer_version,n_tasks,passed,summary,dataset_content_hash)
               VALUES($1,$2,'test-scorer-v1',2,true,$3,$4) RETURNING id"#,
        )
        .bind(company_id)
        .bind(&candidate_digest)
        .bind(SqlxJson(json!({
            "promotion_domain":"runtime_policy",
            "evaluation_kind":"bounded_canary",
            "candidate_digest":candidate_digest,
            "baseline_digest":baseline_digest,
            "rollback_target_digest":baseline_digest,
            "bounded":true,
            "rollback_ready":true,
            "traffic_bps":500,
        })))
        .bind(&dataset_hash)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_eval_kill_criteria(company_id,label,metric,comparator,threshold,window_n,scorer_version) VALUES($1,'candidate quality floor','mean_score','lt',0.7,1,'test-scorer-v1')").bind(company_id).execute(&pool).await.unwrap();
        let activated = activate_runtime_policy_delta(
            State(state.clone()),
            Path((company_id, delta_id)),
            headers.clone(),
            Extension(admission.clone()),
            Json(ActivatePolicyBody {
                activated_by: Some("policy-activator".into()),
                version: Some("candidate-v2".into()),
                evaluation_run_id: Some(held_out_run_id),
                canary_run_id: Some(canary_run_id),
                rollback_plan: json!({"steps":["restore baseline-v1"]}),
            }),
        )
        .await
        .expect("complete server-owned evidence activates the candidate")
        .0;
        let candidate_version_id = activated["runtime_policy_version_id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .unwrap();
        let stored_gate: SqlxJson<Value> =
            sqlx::query_scalar("SELECT evidence FROM runtime_policy_versions WHERE id=$1")
                .bind(candidate_version_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored_gate.0["gate"]["verdict"], "pass");
        assert_eq!(
            stored_gate.0["rollback"]["target_version_id"],
            baseline_version_id.to_string()
        );
        let observed = monitor::monitor_runtime_policy_version(
            State(state.clone()), headers.clone(), Path((company_id,candidate_version_id)), Extension(admission.clone()),
            Json(serde_json::from_value(json!({"expected_candidate_digest":candidate_digest,"expected_baseline_digest":baseline_digest})).unwrap()),
        ).await.expect("missing rollout outcomes are recorded as unknown").0;
        assert_eq!(observed["state"], "unknown");
        let rollout_run: Uuid = sqlx::query_scalar("INSERT INTO company_eval_runs(company_id,candidate,scorer_version,n_tasks,mean_score,passed,summary,dataset_content_hash) VALUES($1,$2,'test-scorer-v1',1,0.1,false,$3,$4) RETURNING id")
            .bind(company_id).bind(&candidate_digest).bind(SqlxJson(json!({"promotion_domain":"runtime_policy","evaluation_kind":"rollout","candidate_digest":candidate_digest,"baseline_digest":baseline_digest,"runtime_policy_version_id":candidate_version_id}))).bind(&dataset_hash).fetch_one(&pool).await.unwrap();
        let firing = monitor::monitor_runtime_policy_version(
            State(state.clone()),headers.clone(),Path((company_id,candidate_version_id)),Extension(admission.clone()),
            Json(serde_json::from_value(json!({"expected_candidate_digest":candidate_digest,"expected_baseline_digest":baseline_digest})).unwrap()),
        ).await.expect("actual persisted rollout regression flags the generation").0;
        assert_eq!(firing["state"], "firing");
        let observed_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT evaluation_run_ids FROM runtime_policy_rollout_observations WHERE id=$1",
        )
        .bind(Uuid::parse_str(firing["observation_id"].as_str().unwrap()).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(observed_ids, vec![rollout_run]);
        let still_active: bool =
            sqlx::query_scalar("SELECT is_active FROM runtime_policy_versions WHERE id=$1")
                .bind(candidate_version_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            still_active,
            "firing criteria cannot automatically revert live policy"
        );
        sqlx::query("UPDATE company_eval_kill_criteria SET threshold=0.01 WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        let frozen_firing = monitor::monitor_runtime_policy_version(State(state.clone()),headers.clone(),Path((company_id,candidate_version_id)),Extension(admission.clone()),Json(serde_json::from_value(json!({"expected_candidate_digest":candidate_digest,"expected_baseline_digest":baseline_digest})).unwrap())).await.unwrap().0;
        assert_eq!(
            frozen_firing["state"], "firing",
            "editing current criteria must not rewrite activation's frozen revision"
        );
        let changed_content =
            sqlx::query("UPDATE runtime_policy_versions SET policy='{}'::jsonb WHERE id=$1")
                .bind(baseline_version_id)
                .execute(&pool)
                .await;
        assert!(
            changed_content.is_err(),
            "recorded baseline content is immutable"
        );
        let (agent_headers, agent_admission) =
            seed_policy_principal(&pool, company_id, "model-owner").await;
        let denied_agent = rollback_runtime_policy_version(
            State(state.clone()),
            agent_headers,
            Path((company_id, candidate_version_id)),
            Extension(agent_admission),
            Json(RollbackPolicyBody {
                _actor: None,
                reason: Some("model asks to revert".into()),
                expected_candidate_digest: candidate_digest.clone(),
                expected_baseline_digest: baseline_digest.clone(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(denied_agent.0, StatusCode::FORBIDDEN);
        let agent_receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='runtime_policy_rollback_refused' AND subject_id=$2").bind(company_id).bind(candidate_version_id.to_string()).fetch_one(&pool).await.unwrap();
        assert_eq!(
            agent_receipts, 1,
            "agent refusal must retain a durable receipt"
        );
        let stale = rollback_runtime_policy_version(
            State(state.clone()),
            headers.clone(),
            Path((company_id, candidate_version_id)),
            Extension(admission.clone()),
            Json(RollbackPolicyBody {
                _actor: None,
                reason: Some("human saw regression".into()),
                expected_candidate_digest: candidate_digest.clone(),
                expected_baseline_digest: no_active_policy_digest(),
            }),
        )
        .await
        .unwrap_err();
        assert!(stale.0.is_client_error());
        assert_eq!(
            stale.1 .0["error"],
            "runtime_policy_rollback_generation_changed"
        );
        let stale_receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='runtime_policy_rollback_refused' AND subject_id=$2").bind(company_id).bind(candidate_version_id.to_string()).fetch_one(&pool).await.unwrap();
        assert_eq!(
            stale_receipts, 2,
            "stale baseline refusal must retain a durable receipt"
        );
        let rolled_back = rollback_runtime_policy_version(
            State(state),
            headers,
            Path((company_id, candidate_version_id)),
            Extension(admission),
            Json(RollbackPolicyBody {
                _actor: None,
                reason: Some("canary regression".into()),
                expected_candidate_digest: candidate_digest.clone(),
                expected_baseline_digest: baseline_digest.clone(),
            }),
        )
        .await
        .expect("rollback restores the exact activation baseline")
        .0;
        assert_eq!(
            rolled_back["restored_runtime_policy_version_id"],
            baseline_version_id.to_string()
        );
        let active_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM runtime_policy_versions WHERE company_id=$1 AND is_active=true",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active_id, baseline_version_id);
    }
}
