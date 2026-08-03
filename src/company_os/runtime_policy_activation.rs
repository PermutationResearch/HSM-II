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
    #[serde(rename = "activated_by")]
    _activated_by: Option<String>,
    #[serde(default)]
    source_ref: Option<String>,
}

fn policy_from_best_config(best: &Value, source_ref: &str) -> Value {
    let mut prompt_bits: Vec<String> = Vec::new();
    if let Some(s) = best.get("prompt_addendum").and_then(|v| v.as_str()) {
        if !s.trim().is_empty() {
            prompt_bits.push(s.trim().to_string());
        }
    }
    if let Some(v) = best.get("memory_injection_enabled") {
        prompt_bits.push(format!("memory_injection_enabled={v}"));
    }
    json!({
        "prompt_addendum": if prompt_bits.is_empty() { Value::Null } else { json!(prompt_bits.join("\n")) },
        "hsm_runner_config": best,
        "changes": [format!("Imported from eval best_config: {source_ref}")],
    })
}

/// `POST .../runtime-policy/import-best-config` — map eval `best_config.json` → active `runtime_policy_versions`.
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
    let policy = policy_from_best_config(&body.best_config, &source_ref);
    let evidence = json!({
        "source": "meta_harness",
        "source_ref": source_ref,
        "gate_passed": true,
    });
    let version = format!("eval-best-{}", chrono::Utc::now().format("%Y%m%d%H%M%S"));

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
           VALUES ($1, NULL, $2, $3, $4, $5, $6, true)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&version)
    .bind(&title)
    .bind(SqlxJson(policy.clone()))
    .bind(SqlxJson(evidence))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_import_best_config', 'runtime_policy_version', $3, $4, 'high')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(version_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "version": version,
            "title": title,
            "source_ref": source_ref,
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
        "policy": policy,
        "message": "best_config mapped to active runtime_policy_versions (replaces prior active row)",
    })))
}

#[derive(Deserialize)]
struct ActivatePolicyBody {
    #[serde(default)]
    #[serde(rename = "activated_by")]
    _activated_by: Option<String>,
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
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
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
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "source_delta_id": delta_id,
            "version": version,
            "title": title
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

fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.runtime_policy_activation", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}
