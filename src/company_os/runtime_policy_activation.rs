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
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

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

    let actor = body
        .activated_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("operator")
        .to_string();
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
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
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
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_best_config_mapped', 'runtime_policy_delta', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({
        "title": title,
        "source_ref": source_ref,
        "mapping_receipt": mapping.receipt.clone(),
        "status": "pending_review",
        "activation": "none",
    })))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "runtime_policy_delta_id": delta_id,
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
}

#[derive(Deserialize)]
struct RollbackPolicyBody {
    #[serde(default, rename = "actor")]
    _actor: Option<String>,
    #[serde(default)]
    reason: Option<String>,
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

fn skip_policy_verify_gate() -> bool {
    super::env_flags::runtime_policy_skip_verify()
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

    Ok(Json(json!({
        "active_runtime_policy": row.map(|r| r.0),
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

    let actor = clean_actor(body.activated_by.as_deref(), "operator");
    let delta = sqlx::query_as::<_, (String, String, SqlxJson<Value>, SqlxJson<Value>, String)>(
        r#"SELECT title, rationale, delta, evidence, status
           FROM runtime_policy_deltas
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    let Some((title, _rationale, policy, evidence, status)) = delta else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "runtime policy delta not found"})),
        ));
    };
    if status != "approved_review" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("delta must be approved_review before activation; current status: {status}")
            })),
        ));
    }

    if !skip_policy_verify_gate() {
        let verified: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "SELECT verified_at FROM runtime_policy_deltas WHERE id = $1 AND company_id = $2",
        )
        .bind(delta_id)
        .bind(company_id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)?;
        if verified.is_none() {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "delta must be verified before activation; POST .../verify first or set HSM_RUNTIME_POLICY_SKIP_VERIFY=1 for dev"
                })),
            ));
        }
    }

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
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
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
    .bind(&title)
    .bind(policy)
    .bind(evidence)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_activated', 'runtime_policy_version', $3, $4, 'high')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(version_id.to_string())
    .bind(SqlxJson(json!({
        "source_delta_id": delta_id,
        "version": version,
        "title": title
    })))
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
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("operator rollback");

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

    if affected == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "active runtime policy version not found"})),
        ));
    }

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_rolled_back', 'runtime_policy_version', $3, $4, 'high')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(version_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({ "reason": reason }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "runtime_policy_version_id": version_id,
        "active": false,
        "rolled_back": true
    })))
}

fn clean_actor(raw: Option<&str>, fallback: &str) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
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

    #[sqlx::test(migrations = "./migrations")]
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
                activated_by: Some("proposer".into()),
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
}
