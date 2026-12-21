//! Productized Paperclip-parity surfaces on top of the Company OS graph.
//!
//! This module does not replace the canonical task/run/agent ledgers. It adds
//! install, routine, skill-store, sandbox, tenant-audit, budget, and receipt
//! surfaces that make the existing runtime objects operator-facing.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::external_adapter;
use super::{no_db, verify_company};

const RECEIPT_INSTALL_VERIFY: &str =
    "install_package_register_adapter_migrate_agent_verify_registered";
const RECEIPT_ROLE_CONTRACT: &str = "role_instruction_contract";
const RECEIPT_ROUTINE_DEFINITION: &str = "routine_definition";
const RECEIPT_ROUTINE_RUN: &str = "routine_run";
const RECEIPT_BUDGET_WARN: &str = "budget_warning_80";
const RECEIPT_BUDGET_HARD: &str = "budget_hard_pause_100";
const RECEIPT_UNIFIED_TIMELINE: &str = "unified_receipt_timeline";
const RECEIPT_SKILLS_STORE: &str = "skills_store_install";
const RECEIPT_SANDBOX_PROVIDER: &str = "sandbox_provider_plugin";
const RECEIPT_TENANT_AUDIT: &str = "tenant_isolation_audit";
const RECEIPT_STRANDED_RECOVERY: &str = "stranded_work_recovery";
const RECEIPT_SQUAD_ROUTING: &str = "squad_stable_routing";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdapterInstallBody {
    package_name: String,
    #[serde(default)]
    package_version: Option<String>,
    #[serde(default)]
    adapter_config: Option<Value>,
    #[serde(default)]
    capabilities: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdapterMigrateBody {
    company_agent_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineBody {
    slug: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    owner_agent_id: Option<Uuid>,
    #[serde(default)]
    schedule: Option<Value>,
    #[serde(default)]
    trigger_config: Option<Value>,
    #[serde(default)]
    env: Option<Value>,
    #[serde(default)]
    secrets: Option<Value>,
    #[serde(default)]
    coalescing: Option<Value>,
    #[serde(default)]
    actions: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineRunBody {
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    agent_run_id: Option<Uuid>,
    #[serde(default)]
    coalescing_key: Option<String>,
    #[serde(default)]
    receipt: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SquadBody {
    slug: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    leader_agent_id: Option<Uuid>,
    #[serde(default)]
    routing_policy: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SquadMemberBody {
    #[serde(default)]
    member_agent_id: Option<Uuid>,
    #[serde(default)]
    member_ref: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    routing_weight: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SquadRouteBody {
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    required_skills: Option<Value>,
    #[serde(default)]
    risk_level: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillInstallBody {
    skill_slug: String,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    installed_by: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SandboxProviderBody {
    name: String,
    provider_type: String,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    capabilities: Option<Value>,
}

fn clean_required(value: &str, field: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("{field} required") })),
        ))
    } else {
        Ok(trimmed.to_string())
    }
}

fn value_or_object(value: Option<Value>) -> Value {
    value.unwrap_or_else(|| json!({}))
}

fn value_or_array(value: Option<Value>) -> Value {
    value.unwrap_or_else(|| json!([]))
}

fn external_capability_defaults() -> Value {
    json!({
        "supportsInstructionsBundle": true,
        "supportsSkills": true,
        "supportsLocalAgentJwt": true,
        "requiresMaterializedRuntimeSkills": false,
        "authoringGuarantee": {
            "instructions_bundle": "required_in_wake_payload",
            "skills": "desired_state_in_wake_payload",
            "local_writeback_auth": "company_scoped_jwt_key_or_dev_token_reference"
        }
    })
}

/// Transaction-bound receipt write for handler-owned admission routes.
///
/// Unlike [`emit_governance_receipt`], a failure here is propagated rather than swallowed: the
/// receipt has to commit in the same transaction as the mutation it attests, so a lost receipt
/// must roll the mutation back instead of leaving an unaudited committed change.
async fn emit_governance_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload)
           VALUES ($1, $2, $3, $4, $5, $6)"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

async fn emit_governance_receipt(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload)
           VALUES ($1, $2, $3, $4, $5, $6)"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .execute(pool)
    .await;
}

async fn status(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let adapter_installs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_external_adapter_installs WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let routines: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_routines WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap_or(0);
    let squads: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_agent_squads WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap_or(0);
    let skill_installs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_skill_installs WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap_or(0);

    Ok(Json(json!({
        "company_id": company_id,
        "surfaces": {
            "adapter_install": adapter_installs,
            "routines": routines,
            "squads": squads,
            "skills_store": skill_installs,
            "budget_enforcement": "company_agents.budget_monthly_cents",
            "receipts": "run_execution_events + run_feedback_events + governance_events + spend_events",
            "sandbox_provider": "company_sandbox_providers",
            "tenant_isolation": "company_tenant_jwt_keys + company_id scoped tables"
        },
        "receipts": [
            RECEIPT_INSTALL_VERIFY,
            RECEIPT_ROLE_CONTRACT,
            RECEIPT_ROUTINE_DEFINITION,
            RECEIPT_ROUTINE_RUN,
            RECEIPT_BUDGET_WARN,
            RECEIPT_BUDGET_HARD,
            RECEIPT_UNIFIED_TIMELINE,
            RECEIPT_SKILLS_STORE,
            RECEIPT_SANDBOX_PROVIDER,
            RECEIPT_TENANT_AUDIT,
            RECEIPT_STRANDED_RECOVERY,
            RECEIPT_SQUAD_ROUTING
        ]
    })))
}

async fn install_adapter(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AdapterInstallBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let package_name = clean_required(&body.package_name, "package_name")?;
    let adapter_config = body
        .adapter_config
        .unwrap_or_else(|| json!({"mode": "noop"}));
    let capabilities = match body.capabilities {
        Some(Value::Object(mut provided)) => {
            if let Value::Object(defaults) = external_capability_defaults() {
                for (key, value) in defaults {
                    provided.entry(key).or_insert(value);
                }
            }
            Value::Object(provided)
        }
        Some(other) => other,
        None => external_capability_defaults(),
    };
    let diagnostics = external_adapter::diagnose_config(&adapter_config);
    let status = if diagnostics.status == "fail" {
        "needs_config"
    } else {
        "installed"
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let row = sqlx::query(
        r#"INSERT INTO company_external_adapter_installs
           (company_id, package_name, package_version, adapter_config, capabilities, status, verification)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           ON CONFLICT (company_id, package_name)
           DO UPDATE SET package_version = EXCLUDED.package_version,
                         adapter_config = EXCLUDED.adapter_config,
                         capabilities = EXCLUDED.capabilities,
                         status = EXCLUDED.status,
                         verification = EXCLUDED.verification,
                         updated_at = now()
           RETURNING id, status, verification"#,
    )
    .bind(company_id)
    .bind(&package_name)
    .bind(body.package_version.as_deref())
    .bind(SqlxJson(adapter_config.clone()))
    .bind(SqlxJson(capabilities.clone()))
    .bind(status)
    .bind(SqlxJson(json!({ "diagnostics": diagnostics, "receipt": RECEIPT_INSTALL_VERIFY })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let install_id: Uuid = row.get("id");
    let install_status: String = row.get("status");
    emit_governance_receipt_tx(
        &mut tx,
        company_id,
        "operator",
        RECEIPT_INSTALL_VERIFY,
        "external_adapter_install",
        &install_id.to_string(),
        json!({ "package_name": package_name, "status": install_status }),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "install_id": install_id,
        "status": install_status,
        "adapter_config": adapter_config,
        "capabilities": capabilities,
        "receipt": RECEIPT_INSTALL_VERIFY
    })))
}

async fn migrate_agent(
    State(st): State<ConsoleState>,
    Path((company_id, install_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AdapterMigrateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let install = sqlx::query(
        r#"SELECT adapter_config, capabilities
           FROM company_external_adapter_installs
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(install_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "adapter install not found" })),
        )
    })?;
    let adapter_config: SqlxJson<Value> = install.get("adapter_config");
    let capabilities: SqlxJson<Value> = install.get("capabilities");
    let role_contract = json!({
        "source": "company_agent",
        "receipt": RECEIPT_ROLE_CONTRACT,
        "owns": ["role_briefing", "capabilities", "installed_skills", "adapter_config"],
        "does_not_own": ["company_policy", "tenant_keys", "operator_approval"]
    });
    let patched_config = match adapter_config.0 {
        Value::Object(mut obj) => {
            obj.insert("capabilities".to_string(), capabilities.0);
            obj.insert("role_instruction_contract".to_string(), role_contract);
            Value::Object(obj)
        }
        other => json!({ "raw": other, "role_instruction_contract": role_contract }),
    };
    let updated = sqlx::query(
        r#"UPDATE company_agents
           SET adapter_type = 'external',
               adapter_config = $3,
               updated_at = now()
           WHERE id = $1 AND company_id = $2
           RETURNING id, name, role, adapter_type, adapter_config"#,
    )
    .bind(body.company_agent_id)
    .bind(company_id)
    .bind(SqlxJson(patched_config.clone()))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "agent not found in company" })),
        )
    })?;
    sqlx::query(
        "UPDATE company_external_adapter_installs SET migrated_agent_id = $1, updated_at = now() WHERE id = $2 AND company_id = $3",
    )
    .bind(body.company_agent_id)
    .bind(install_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let agent_id: Uuid = updated.get("id");
    emit_governance_receipt_tx(
        &mut tx,
        company_id,
        "operator",
        RECEIPT_INSTALL_VERIFY,
        "company_agent",
        &agent_id.to_string(),
        json!({ "install_id": install_id, "receipt": RECEIPT_ROLE_CONTRACT }),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "agent": {
            "id": agent_id,
            "name": updated.get::<String, _>("name"),
            "role": updated.get::<String, _>("role"),
            "adapter_type": updated.get::<Option<String>, _>("adapter_type"),
            "adapter_config": updated.get::<SqlxJson<Value>, _>("adapter_config").0
        },
        "receipt": RECEIPT_INSTALL_VERIFY
    })))
}

async fn verify_adapter(
    State(st): State<ConsoleState>,
    Path((company_id, install_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let row = sqlx::query(
        "SELECT adapter_config, migrated_agent_id FROM company_external_adapter_installs WHERE id = $1 AND company_id = $2",
    )
    .bind(install_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "adapter install not found" })),
        )
    })?;
    let adapter_config: SqlxJson<Value> = row.get("adapter_config");
    let diagnostics = external_adapter::diagnose_config(&adapter_config.0);
    let migrated_agent_id: Option<Uuid> = row.get("migrated_agent_id");
    let verification = json!({
        "diagnostics": diagnostics,
        "migrated_agent_id": migrated_agent_id,
        "registered": migrated_agent_id.is_some(),
        "verified": diagnostics.status != "fail",
        "receipt": RECEIPT_INSTALL_VERIFY
    });
    let status = if diagnostics.status == "fail" {
        "needs_config"
    } else {
        "verified"
    };
    sqlx::query(
        "UPDATE company_external_adapter_installs SET status = $3, verification = $4, updated_at = now() WHERE id = $1 AND company_id = $2",
    )
    .bind(install_id)
    .bind(company_id)
    .bind(status)
    .bind(SqlxJson(verification.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "external_adapter_verified",
        "external_adapter_install",
        &install_id.to_string(),
        json!({
            "status": status,
            "verified": diagnostics.status != "fail",
            "migrated_agent_id": migrated_agent_id,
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
    Ok(Json(
        json!({ "status": status, "verification": verification }),
    ))
}

async fn list_routines(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT id, slug, name, description, owner_agent_id, schedule, trigger_config,
                  env, secrets, coalescing, actions, status, created_at::text, updated_at::text
           FROM company_routines WHERE company_id = $1 ORDER BY created_at DESC LIMIT 500"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let routines: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "slug": r.get::<String, _>("slug"),
                "name": r.get::<String, _>("name"),
                "description": r.get::<String, _>("description"),
                "owner_agent_id": r.get::<Option<Uuid>, _>("owner_agent_id"),
                "schedule": r.get::<SqlxJson<Value>, _>("schedule").0,
                "trigger_config": r.get::<SqlxJson<Value>, _>("trigger_config").0,
                "env": r.get::<SqlxJson<Value>, _>("env").0,
                "secrets": r.get::<SqlxJson<Value>, _>("secrets").0,
                "coalescing": r.get::<SqlxJson<Value>, _>("coalescing").0,
                "actions": r.get::<SqlxJson<Value>, _>("actions").0,
                "status": r.get::<String, _>("status"),
                "created_at": r.get::<String, _>("created_at"),
                "updated_at": r.get::<String, _>("updated_at"),
            })
        })
        .collect();
    Ok(Json(
        json!({ "routines": routines, "receipt": RECEIPT_ROUTINE_DEFINITION }),
    ))
}

async fn create_routine(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RoutineBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = clean_required(&body.slug, "slug")?;
    let name = clean_required(&body.name, "name")?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let row = sqlx::query(
        r#"INSERT INTO company_routines
           (company_id, slug, name, description, owner_agent_id, schedule, trigger_config,
            env, secrets, coalescing, actions)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
           ON CONFLICT (company_id, slug)
           DO UPDATE SET name = EXCLUDED.name,
                         description = EXCLUDED.description,
                         owner_agent_id = EXCLUDED.owner_agent_id,
                         schedule = EXCLUDED.schedule,
                         trigger_config = EXCLUDED.trigger_config,
                         env = EXCLUDED.env,
                         secrets = EXCLUDED.secrets,
                         coalescing = EXCLUDED.coalescing,
                         actions = EXCLUDED.actions,
                         updated_at = now()
           RETURNING id, slug, name"#,
    )
    .bind(company_id)
    .bind(&slug)
    .bind(&name)
    .bind(body.description.unwrap_or_default())
    .bind(body.owner_agent_id)
    .bind(SqlxJson(value_or_object(body.schedule)))
    .bind(SqlxJson(value_or_object(body.trigger_config)))
    .bind(SqlxJson(value_or_object(body.env)))
    .bind(SqlxJson(value_or_object(body.secrets)))
    .bind(SqlxJson(value_or_object(body.coalescing)))
    .bind(SqlxJson(value_or_array(body.actions)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let routine_id: Uuid = row.get("id");
    emit_governance_receipt_tx(
        &mut tx,
        company_id,
        "operator",
        RECEIPT_ROUTINE_DEFINITION,
        "routine",
        &routine_id.to_string(),
        json!({ "slug": slug, "name": name }),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(
        json!({ "routine_id": routine_id, "receipt": RECEIPT_ROUTINE_DEFINITION }),
    ))
}

async fn list_routine_runs(
    State(st): State<ConsoleState>,
    Path((company_id, routine_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT id, routine_id, task_id, agent_run_id, status, env_snapshot,
                  coalescing_key, receipt, started_at::text, finished_at::text, created_at::text
           FROM company_routine_runs
           WHERE company_id = $1 AND routine_id = $2
           ORDER BY created_at DESC LIMIT 200"#,
    )
    .bind(company_id)
    .bind(routine_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let runs: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "routine_id": r.get::<Uuid, _>("routine_id"),
                "task_id": r.get::<Option<Uuid>, _>("task_id"),
                "agent_run_id": r.get::<Option<Uuid>, _>("agent_run_id"),
                "status": r.get::<String, _>("status"),
                "env_snapshot": r.get::<SqlxJson<Value>, _>("env_snapshot").0,
                "coalescing_key": r.get::<Option<String>, _>("coalescing_key"),
                "receipt": r.get::<SqlxJson<Value>, _>("receipt").0,
                "started_at": r.get::<Option<String>, _>("started_at"),
                "finished_at": r.get::<Option<String>, _>("finished_at"),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect();
    Ok(Json(
        json!({ "runs": runs, "receipt": RECEIPT_ROUTINE_RUN }),
    ))
}

async fn create_routine_run(
    State(st): State<ConsoleState>,
    Path((company_id, routine_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RoutineRunBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let routine = sqlx::query(
        "SELECT env, coalescing FROM company_routines WHERE id = $1 AND company_id = $2",
    )
    .bind(routine_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "routine not found" })),
        )
    })?;
    let env_snapshot: SqlxJson<Value> = routine.get("env");
    if let Some(key) = body
        .coalescing_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(existing) = sqlx::query(
            r#"SELECT id FROM company_routine_runs
               WHERE company_id = $1 AND routine_id = $2 AND coalescing_key = $3
                 AND status IN ('queued', 'running', 'waiting_approval')"#,
        )
        .bind(company_id)
        .bind(routine_id)
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        {
            let id: Uuid = existing.get("id");
            return Ok(Json(json!({
                "routine_run_id": id,
                "status": "coalesced",
                "coalescing_key": key,
                "receipt": RECEIPT_ROUTINE_RUN
            })));
        }
    }
    let receipt = body.receipt.unwrap_or_else(|| {
        json!({
            "receipt": RECEIPT_ROUTINE_RUN,
            "routine_id": routine_id,
            "env_snapshot": "captured",
            "coalescing": body.coalescing_key
        })
    });
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let row = sqlx::query(
        r#"INSERT INTO company_routine_runs
           (company_id, routine_id, task_id, agent_run_id, status, env_snapshot, coalescing_key, receipt, started_at)
           VALUES ($1, $2, $3, $4, 'running', $5, $6, $7, now())
           RETURNING id, status"#,
    )
    .bind(company_id)
    .bind(routine_id)
    .bind(body.task_id)
    .bind(body.agent_run_id)
    .bind(env_snapshot)
    .bind(body.coalescing_key.as_deref())
    .bind(SqlxJson(receipt))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let routine_run_id: Uuid = row.get("id");
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "routine_run_created",
        "routine_run",
        &routine_run_id.to_string(),
        json!({
            "routine_id": routine_id,
            "task_id": body.task_id,
            "agent_run_id": body.agent_run_id,
            "coalescing_key": body.coalescing_key,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "routine_run_id": routine_run_id,
        "status": row.get::<String, _>("status"),
        "receipt": RECEIPT_ROUTINE_RUN
    })))
}

async fn list_squads(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT s.id, s.slug, s.name, s.description, s.leader_agent_id,
                  leader.name AS leader_name, s.routing_policy, s.status, s.created_at::text,
                  COUNT(m.id)::bigint AS member_count
           FROM company_agent_squads s
           LEFT JOIN company_agents leader ON leader.id = s.leader_agent_id AND leader.company_id = s.company_id
           LEFT JOIN company_agent_squad_members m ON m.squad_id = s.id AND m.status = 'active'
           WHERE s.company_id = $1
           GROUP BY s.id, leader.name
           ORDER BY s.created_at DESC
           LIMIT 500"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let mut squads = Vec::new();
    for row in rows {
        let squad_id: Uuid = row.get("id");
        let member_rows = sqlx::query(
            r#"SELECT m.id, m.member_agent_id, m.member_ref, m.role, m.routing_weight, m.status,
                      a.name AS agent_name, a.role AS agent_role, a.title AS agent_title
               FROM company_agent_squad_members m
               LEFT JOIN company_agents a ON a.id = m.member_agent_id AND a.company_id = m.company_id
               WHERE m.company_id = $1 AND m.squad_id = $2 AND m.status = 'active'
               ORDER BY m.routing_weight DESC, m.created_at ASC"#,
        )
        .bind(company_id)
        .bind(squad_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        let members: Vec<Value> = member_rows
            .into_iter()
            .map(|m| {
                json!({
                    "id": m.get::<Uuid, _>("id"),
                    "member_agent_id": m.get::<Option<Uuid>, _>("member_agent_id"),
                    "member_ref": m.get::<String, _>("member_ref"),
                    "role": m.get::<String, _>("role"),
                    "routing_weight": m.get::<i32, _>("routing_weight"),
                    "status": m.get::<String, _>("status"),
                    "agent_name": m.get::<Option<String>, _>("agent_name"),
                    "agent_role": m.get::<Option<String>, _>("agent_role"),
                    "agent_title": m.get::<Option<String>, _>("agent_title"),
                })
            })
            .collect();
        squads.push(json!({
            "id": squad_id,
            "slug": row.get::<String, _>("slug"),
            "name": row.get::<String, _>("name"),
            "description": row.get::<String, _>("description"),
            "leader_agent_id": row.get::<Option<Uuid>, _>("leader_agent_id"),
            "leader_name": row.get::<Option<String>, _>("leader_name"),
            "routing_policy": row.get::<SqlxJson<Value>, _>("routing_policy").0,
            "status": row.get::<String, _>("status"),
            "member_count": row.get::<i64, _>("member_count"),
            "members": members,
            "created_at": row.get::<String, _>("created_at"),
        }));
    }
    Ok(Json(
        json!({ "squads": squads, "receipt": RECEIPT_SQUAD_ROUTING }),
    ))
}

async fn create_squad(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SquadBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = clean_required(&body.slug, "slug")?;
    let name = clean_required(&body.name, "name")?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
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
    if let Some(leader_id) = body.leader_agent_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE id = $1 AND company_id = $2)",
        )
        .bind(leader_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(false);
        if !exists {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "leader_agent_id does not belong to this company" })),
            ));
        }
    }
    let row = sqlx::query(
        r#"INSERT INTO company_agent_squads
           (company_id, slug, name, description, leader_agent_id, routing_policy)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (company_id, slug)
           DO UPDATE SET name = EXCLUDED.name,
                         description = EXCLUDED.description,
                         leader_agent_id = EXCLUDED.leader_agent_id,
                         routing_policy = EXCLUDED.routing_policy,
                         status = 'active',
                         updated_at = now()
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&slug)
    .bind(&name)
    .bind(body.description.unwrap_or_default())
    .bind(body.leader_agent_id)
    .bind(SqlxJson(value_or_object(body.routing_policy)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let squad_id: Uuid = row.get("id");
    emit_governance_receipt_tx(
        &mut tx,
        company_id,
        "operator",
        RECEIPT_SQUAD_ROUTING,
        "squad",
        &squad_id.to_string(),
        json!({ "slug": slug, "name": name, "leader_agent_id": body.leader_agent_id }),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(
        json!({ "squad_id": squad_id, "receipt": RECEIPT_SQUAD_ROUTING }),
    ))
}

async fn add_squad_member(
    State(st): State<ConsoleState>,
    Path((company_id, squad_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SquadMemberBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let squad_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agent_squads WHERE id = $1 AND company_id = $2)",
    )
    .bind(squad_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(false);
    if !squad_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "squad not found" })),
        ));
    }
    if let Some(agent_id) = body.member_agent_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE id = $1 AND company_id = $2)",
        )
        .bind(agent_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(false);
        if !exists {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "member_agent_id does not belong to this company" })),
            ));
        }
    }
    let member_ref = body.member_ref.unwrap_or_default();
    if body.member_agent_id.is_none() && member_ref.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "member_agent_id or member_ref required" })),
        ));
    }
    let row = sqlx::query(
        r#"INSERT INTO company_agent_squad_members
           (company_id, squad_id, member_agent_id, member_ref, role, routing_weight)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (company_id, squad_id, member_agent_id) WHERE member_agent_id IS NOT NULL
           DO UPDATE SET member_ref = EXCLUDED.member_ref,
                         role = EXCLUDED.role,
                         routing_weight = EXCLUDED.routing_weight,
                         status = 'active',
                         updated_at = now()
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(squad_id)
    .bind(body.member_agent_id)
    .bind(member_ref.trim())
    .bind(body.role.unwrap_or_else(|| "member".to_string()))
    .bind(body.routing_weight.unwrap_or(100).clamp(1, 1000))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let member_id: Uuid = row.get("id");
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "squad_member_upserted",
        "squad_member",
        &member_id.to_string(),
        json!({
            "squad_id": squad_id,
            "member_agent_id": body.member_agent_id,
            "member_ref": &member_ref,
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
    Ok(Json(json!({
        "member_id": member_id,
        "receipt": RECEIPT_SQUAD_ROUTING
    })))
}

const RECEIPT_SQUAD_UPDATED: &str = "squad_updated";
const RECEIPT_SQUAD_MEMBER_REMOVED: &str = "squad_member_removed";
const SQUAD_STATUSES: [&str; 3] = ["active", "paused", "disabled"];

/// Distinguishes an absent field (`None`) from an explicit JSON `null`
/// (`Some(None)`), so a PATCH can clear a nullable column.
fn present_or_null<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
struct SquadUpdateBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// A UUID sets the leader; JSON `null` clears it; absent leaves it.
    #[serde(default, alias = "leaderAgentId", deserialize_with = "present_or_null")]
    leader_agent_id: Option<Option<Uuid>>,
    #[serde(default)]
    status: Option<String>,
}

fn squad_api_error(status: StatusCode, error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": error.to_string() })))
}

/// Attribute the squad / squad-member event the projection trigger appends.
async fn set_squad_event_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    aggregate_kind: &str,
    actor: &str,
    reason: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query("SELECT set_config($1,$3,true), set_config($2,$4,true)")
        .bind(format!("hsm.{aggregate_kind}_event_actor"))
        .bind(format!("hsm.{aggregate_kind}_event_reason"))
        .bind(actor)
        .bind(reason)
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))
}

/// Edit a squad (Zeron "team"). The slug is the squad's stable identity and
/// is never changed here.
async fn update_squad(
    State(st): State<ConsoleState>,
    Path((company_id, squad_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SquadUpdateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.name.is_none()
        && body.description.is_none()
        && body.leader_agent_id.is_none()
        && body.status.is_none()
    {
        return Err(squad_api_error(
            StatusCode::BAD_REQUEST,
            "squad_update_empty",
        ));
    }
    let name = body
        .name
        .as_deref()
        .map(|name| clean_required(name, "name"))
        .transpose()?;
    let status = match body.status.as_deref().map(str::trim) {
        Some(status) if !SQUAD_STATUSES.contains(&status) => {
            return Err(squad_api_error(
                StatusCode::BAD_REQUEST,
                "squad_status_invalid",
            ));
        }
        other => other.map(str::to_string),
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let squad_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agent_squads WHERE id = $1 AND company_id = $2)",
    )
    .bind(squad_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    if !squad_exists {
        return Err(squad_api_error(StatusCode::NOT_FOUND, "squad not found"));
    }
    if let Some(Some(leader_id)) = body.leader_agent_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE id = $1 AND company_id = $2)",
        )
        .bind(leader_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
        if !exists {
            return Err(squad_api_error(
                StatusCode::BAD_REQUEST,
                "leader_agent_id does not belong to this company",
            ));
        }
    }
    set_squad_event_context_tx(&mut tx, "agent_squad", &actor, "squad updated").await?;
    let row = sqlx::query(
        r#"UPDATE company_agent_squads
              SET name = COALESCE($3, name),
                  description = COALESCE($4, description),
                  leader_agent_id = CASE WHEN $5 THEN $6 ELSE leader_agent_id END,
                  status = COALESCE($7, status),
                  updated_at = now()
            WHERE id = $1 AND company_id = $2
        RETURNING id, slug, name, description, leader_agent_id, status"#,
    )
    .bind(squad_id)
    .bind(company_id)
    .bind(name.as_deref())
    .bind(body.description.as_deref())
    .bind(body.leader_agent_id.is_some())
    .bind(body.leader_agent_id.flatten())
    .bind(status.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let squad = json!({
        "id": row.get::<Uuid, _>("id"),
        "slug": row.get::<String, _>("slug"),
        "name": row.get::<String, _>("name"),
        "description": row.get::<String, _>("description"),
        "leader_agent_id": row.get::<Option<Uuid>, _>("leader_agent_id"),
        "status": row.get::<String, _>("status"),
    });
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_SQUAD_UPDATED,
        "squad",
        &squad_id.to_string(),
        json!({
            "squad_id": squad_id,
            "name": name,
            "description_changed": body.description.is_some(),
            "leader_changed": body.leader_agent_id.is_some(),
            "leader_agent_id": body.leader_agent_id.flatten(),
            "status": status,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    Ok(Json(
        json!({ "squad": squad, "receipt": RECEIPT_SQUAD_UPDATED }),
    ))
}

/// Soft-remove a squad member: the row is kept with `status='disabled'` so
/// routing history stays explainable. Re-adding through `add_squad_member`
/// re-activates the same row.
async fn remove_squad_member(
    State(st): State<ConsoleState>,
    Path((company_id, squad_id, member_agent_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let member: Option<(Uuid, String)> = sqlx::query_as(
        r#"SELECT m.id, m.status
             FROM company_agent_squad_members m
             JOIN company_agent_squads s ON s.id = m.squad_id AND s.company_id = m.company_id
            WHERE m.company_id = $1 AND m.squad_id = $2 AND m.member_agent_id = $3
            FOR UPDATE OF m"#,
    )
    .bind(company_id)
    .bind(squad_id)
    .bind(member_agent_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let Some((member_id, member_status)) = member else {
        return Err(squad_api_error(
            StatusCode::NOT_FOUND,
            "squad member not found",
        ));
    };
    if member_status == "disabled" {
        tx.rollback()
            .await
            .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
        return Ok(Json(json!({
            "member_id": member_id,
            "member_agent_id": member_agent_id,
            "removed": false,
            "status": "disabled",
            "receipt": RECEIPT_SQUAD_MEMBER_REMOVED,
        })));
    }
    set_squad_event_context_tx(
        &mut tx,
        "agent_squad_member",
        &actor,
        "squad member removed",
    )
    .await?;
    sqlx::query(
        "UPDATE company_agent_squad_members SET status = 'disabled', updated_at = now() WHERE id = $1 AND company_id = $2",
    )
    .bind(member_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_SQUAD_MEMBER_REMOVED,
        "squad_member",
        &member_id.to_string(),
        json!({
            "squad_id": squad_id,
            "member_agent_id": member_agent_id,
            "previous_status": member_status,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| squad_api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    Ok(Json(json!({
        "member_id": member_id,
        "member_agent_id": member_agent_id,
        "removed": true,
        "status": "disabled",
        "receipt": RECEIPT_SQUAD_MEMBER_REMOVED,
    })))
}

fn strings_from_value(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|part| part.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

async fn route_squad(
    State(st): State<ConsoleState>,
    Path((company_id, squad_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SquadRouteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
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
    let squad = sqlx::query(
        r#"SELECT s.id, s.name, s.leader_agent_id, leader.name AS leader_name
           FROM company_agent_squads s
           LEFT JOIN company_agents leader ON leader.id = s.leader_agent_id AND leader.company_id = s.company_id
           WHERE s.id = $1 AND s.company_id = $2 AND s.status = 'active'"#,
    )
    .bind(squad_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(squad) = squad else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "squad not found" })),
        ));
    };
    let required = strings_from_value(body.required_skills.as_ref());
    let members = sqlx::query(
        r#"SELECT m.member_agent_id, m.member_ref, m.role, m.routing_weight,
                  a.name AS agent_name, a.role AS agent_role, a.capabilities
           FROM company_agent_squad_members m
           LEFT JOIN company_agents a ON a.id = m.member_agent_id AND a.company_id = m.company_id
           WHERE m.company_id = $1 AND m.squad_id = $2 AND m.status = 'active'
           ORDER BY m.routing_weight DESC, m.created_at ASC"#,
    )
    .bind(company_id)
    .bind(squad_id)
    .fetch_all(&mut *tx)
    .await
    .unwrap_or_default();

    let mut best: Option<Value> = None;
    let mut best_score = i32::MIN;
    for member in members {
        let mut score = member.get::<i32, _>("routing_weight");
        let searchable = format!(
            "{} {} {} {}",
            member
                .get::<Option<String>, _>("agent_name")
                .unwrap_or_default(),
            member
                .get::<Option<String>, _>("agent_role")
                .unwrap_or_default(),
            member.get::<String, _>("role"),
            member
                .get::<Option<String>, _>("capabilities")
                .unwrap_or_default()
        )
        .to_ascii_lowercase();
        for needle in &required {
            if searchable.contains(needle) {
                score += 40;
            }
        }
        if body
            .risk_level
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("high"))
            .unwrap_or(false)
            && member
                .get::<String, _>("role")
                .to_ascii_lowercase()
                .contains("review")
        {
            score += 25;
        }
        if score > best_score {
            best_score = score;
            best = Some(json!({
                "member_agent_id": member.get::<Option<Uuid>, _>("member_agent_id"),
                "member_ref": member.get::<String, _>("member_ref"),
                "agent_name": member.get::<Option<String>, _>("agent_name"),
                "role": member.get::<String, _>("role"),
                "routing_score": score,
            }));
        }
    }
    let decision = best.unwrap_or_else(|| {
        json!({
            "member_agent_id": squad.get::<Option<Uuid>, _>("leader_agent_id"),
            "member_ref": "",
            "agent_name": squad.get::<Option<String>, _>("leader_name"),
            "role": "leader",
            "routing_score": 0,
        })
    });
    emit_governance_receipt_tx(
        &mut tx,
        company_id,
        "system",
        RECEIPT_SQUAD_ROUTING,
        "squad",
        &squad_id.to_string(),
        json!({
            "task_id": body.task_id,
            "title": body.title,
            "required_skills": required,
            "risk_level": body.risk_level,
            "decision": decision,
        }),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "squad_id": squad_id,
        "squad_name": squad.get::<String, _>("name"),
        "decision": decision,
        "receipt": RECEIPT_SQUAD_ROUTING
    })))
}

type ReceiptApiError = (StatusCode, Json<Value>);

async fn begin_receipt_read<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Transaction<'a, Postgres>, ReceiptApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, headers).await?;
    Ok(tx)
}

fn receipt_db_error(error: sqlx::Error) -> ReceiptApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":error.to_string()})),
    )
}

fn parse_receipt_id(value: &str) -> Result<(&str, Uuid), ReceiptApiError> {
    let (family, raw_id) = value.split_once(':').ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"receipt id must be family-qualified"})),
        )
    })?;
    if !matches!(
        family,
        "terminal" | "run_event" | "governance" | "review_delivery" | "spend"
    ) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"unsupported receipt family"})),
        ));
    }
    let id = Uuid::parse_str(raw_id).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"receipt id contains an invalid UUID"})),
        )
    })?;
    Ok((family, id))
}

async fn receipts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ReceiptApiError> {
    let mut tx = begin_receipt_read(&st, company_id, &headers).await?;
    let run_events = sqlx::query(
        r#"SELECT event.id,event.run_id::text AS subject_id,
                  CASE
                    WHEN run.status='settlement_pending'
                     AND event.event_type IN (
                         'external_adapter_runner_completed',
                         'execution_complete',
                         'assistant_message'
                     )
                    THEN 'execution_settlement_pending'
                    ELSE event.event_type
                  END AS kind,
                  CASE
                    WHEN run.status='settlement_pending'
                     AND event.event_type IN (
                         'external_adapter_runner_completed',
                         'execution_complete',
                         'assistant_message'
                     )
                    THEN 'settlement_pending'
                    ELSE event.phase
                  END AS phase,
                  event.ts::text AS ts,
                  event.ts AS ts_sort,
                  CASE
                    WHEN run.status='settlement_pending'
                    THEN jsonb_build_object(
                        'external_close_required', true,
                        'result_withheld_until_settlement', true
                    )
                    ELSE event.payload
                  END AS payload
           FROM run_execution_events event
           JOIN agent_runs run
             ON run.id=event.run_id
            AND run.company_id=event.company_id
           WHERE event.company_id = $1
           ORDER BY event.ts DESC
           LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(receipt_db_error)?;
    let governance_events = sqlx::query(
        r#"SELECT id,subject_id, action AS kind, subject_type AS phase, family,
                  created_at::text AS ts, created_at AS ts_sort, payload
           FROM governance_events WHERE company_id = $1 ORDER BY created_at DESC LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(receipt_db_error)?;
    let spend_events = sqlx::query(
        r#"SELECT id,COALESCE(task_id::text, agent_ref, id::text) AS subject_id,
                  kind, 'spend' AS phase, created_at::text AS ts, created_at AS ts_sort, meta AS payload
           FROM spend_events WHERE company_id = $1 ORDER BY created_at DESC LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(receipt_db_error)?;
    let terminal_receipts = sqlx::query(
        r#"SELECT id,task_id,run_id,sequence,terminal_generation,terminal_state,
                  receipt_kind,previous_hash,receipt_hash,payload,created_at
             FROM company_terminal_receipts
            WHERE company_id=$1 ORDER BY sequence DESC LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(receipt_db_error)?;

    // The four receipt families format their own `ts` field differently (three cast a Postgres
    // timestamptz to `::text`, space-separated; `terminal_receipts` embeds a
    // `chrono::DateTime<Utc>` directly, "T"-separated RFC 3339), so lexicographically comparing
    // those `ts` strings does not yield chronological order once families interleave. Carry
    // each item's timestamp as an actual `chrono::DateTime<Utc>` (via a same-value typed
    // `ts_sort` column) alongside its JSON payload and sort by that, leaving each family's own
    // `ts` string representation in the output untouched.
    let mut items: Vec<(chrono::DateTime<chrono::Utc>, Value)> = Vec::new();
    for row in run_events {
        let payload: SqlxJson<Value> = row.get("payload");
        let id = row.get::<Uuid, _>("id");
        let ts_sort = row.get::<chrono::DateTime<chrono::Utc>, _>("ts_sort");
        items.push((
            ts_sort,
            json!({
                "id": format!("run_event:{id}"),
                "source_id": id,
                "family": "run_event",
                "subject_id": row.get::<String, _>("subject_id"),
                "kind": row.get::<String, _>("kind"),
                "phase": row.get::<Option<String>, _>("phase"),
                "ts": row.get::<String, _>("ts"),
                "payload": payload.0,
                "verification_supported": false,
            }),
        ));
    }
    for row in governance_events {
        let payload: SqlxJson<Value> = row.get("payload");
        let id = row.get::<Uuid, _>("id");
        let family = if row.get::<String, _>("family") == "review_delivery" {
            "review_delivery"
        } else {
            "governance"
        };
        let ts_sort = row.get::<chrono::DateTime<chrono::Utc>, _>("ts_sort");
        items.push((
            ts_sort,
            json!({
                "id": format!("{family}:{id}"),
                "source_id": id,
                "family": family,
                "subject_id": row.get::<String, _>("subject_id"),
                "kind": row.get::<String, _>("kind"),
                "phase": row.get::<Option<String>, _>("phase"),
                "ts": row.get::<String, _>("ts"),
                "payload": payload.0,
                "verification_supported": false,
            }),
        ));
    }
    for row in spend_events {
        let payload: SqlxJson<Value> = row.get("payload");
        let id = row.get::<Uuid, _>("id");
        let ts_sort = row.get::<chrono::DateTime<chrono::Utc>, _>("ts_sort");
        items.push((
            ts_sort,
            json!({
                "id": format!("spend:{id}"),
                "source_id": id,
                "family": "spend",
                "subject_id": row.get::<String, _>("subject_id"),
                "kind": row.get::<String, _>("kind"),
                "phase": row.get::<Option<String>, _>("phase"),
                "ts": row.get::<String, _>("ts"),
                "payload": payload.0,
                "verification_supported": false,
            }),
        ));
    }
    for row in terminal_receipts {
        let payload: SqlxJson<Value> = row.get("payload");
        let id = row.get::<Uuid, _>("id");
        let ts_sort = row.get::<chrono::DateTime<chrono::Utc>, _>("created_at");
        items.push((
            ts_sort,
            json!({
                "id": format!("terminal:{id}"),
                "source_id": id,
                "family": "terminal",
                "subject_id": row.get::<Uuid, _>("task_id"),
                "task_id": row.get::<Uuid, _>("task_id"),
                "run_id": row.get::<Option<Uuid>, _>("run_id"),
                "kind": row.get::<String, _>("receipt_kind"),
                "phase": row.get::<String, _>("terminal_state"),
                "sequence": row.get::<i64, _>("sequence"),
                "terminal_generation": row.get::<i64, _>("terminal_generation"),
                "previous_hash": row.get::<String, _>("previous_hash"),
                "receipt_hash": row.get::<String, _>("receipt_hash"),
                "ts": ts_sort,
                "payload": payload.0,
                "verification_supported": true,
            }),
        ));
    }
    items.sort_by(|(left, _), (right, _)| right.cmp(left));
    let items: Vec<Value> = items.into_iter().map(|(_, item)| item).collect();
    tx.commit().await.map_err(receipt_db_error)?;
    Ok(Json(json!({
        "schema": "hsm.company_os.receipts.v1",
        "company_id": company_id,
        "receipts": items,
        "receipt": RECEIPT_UNIFIED_TIMELINE
    })))
}

async fn receipt_show(
    State(st): State<ConsoleState>,
    Path((company_id, receipt_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ReceiptApiError> {
    let (family, source_id) = parse_receipt_id(&receipt_id)?;
    let mut tx = begin_receipt_read(&st, company_id, &headers).await?;
    let receipt = match family {
        "terminal" => {
            let row = sqlx::query(
                r#"SELECT id,task_id,run_id,sequence,terminal_generation,terminal_state,
                          receipt_kind,previous_hash,receipt_hash,payload,created_at
                     FROM company_terminal_receipts WHERE company_id=$1 AND id=$2"#,
            )
            .bind(company_id)
            .bind(source_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(receipt_db_error)?;
            row.map(|row| {
                let payload: SqlxJson<Value> = row.get("payload");
                json!({
                    "id": receipt_id,
                    "source_id": source_id,
                    "family": "terminal",
                    "task_id": row.get::<Uuid, _>("task_id"),
                    "run_id": row.get::<Option<Uuid>, _>("run_id"),
                    "sequence": row.get::<i64, _>("sequence"),
                    "terminal_generation": row.get::<i64, _>("terminal_generation"),
                    "terminal_state": row.get::<String, _>("terminal_state"),
                    "receipt_kind": row.get::<String, _>("receipt_kind"),
                    "previous_hash": row.get::<String, _>("previous_hash"),
                    "receipt_hash": row.get::<String, _>("receipt_hash"),
                    "payload": payload.0,
                    "created_at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
                    "verification_supported": true,
                })
            })
        }
        "run_event" => {
            let row = sqlx::query(
                r#"SELECT event.id,event.run_id,event.task_id,event.event_type,event.phase,event.ts,
                          CASE WHEN run.status='settlement_pending'
                               THEN jsonb_build_object('external_close_required',true,
                                                       'result_withheld_until_settlement',true)
                               ELSE event.payload END AS payload
                     FROM run_execution_events event
                     JOIN agent_runs run ON run.company_id=event.company_id AND run.id=event.run_id
                    WHERE event.company_id=$1 AND event.id=$2"#,
            )
            .bind(company_id)
            .bind(source_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(receipt_db_error)?;
            row.map(|row| {
                let payload: SqlxJson<Value> = row.get("payload");
                json!({
                    "id": receipt_id,"source_id": source_id,"family":"run_event",
                    "run_id": row.get::<Uuid, _>("run_id"),
                    "task_id": row.get::<Option<Uuid>, _>("task_id"),
                    "kind": row.get::<String, _>("event_type"),
                    "phase": row.get::<Option<String>, _>("phase"),
                    "ts": row.get::<chrono::DateTime<chrono::Utc>, _>("ts"),
                    "payload": payload.0,"verification_supported":false,
                })
            })
        }
        "governance" | "review_delivery" => {
            let row = sqlx::query(
                r#"SELECT id,actor,action,subject_type,subject_id,payload,created_at
                     FROM governance_events WHERE company_id=$1 AND id=$2
                       AND (($3='review_delivery' AND family='review_delivery')
                         OR ($3='governance' AND family<>'review_delivery'))"#,
            )
            .bind(company_id)
            .bind(source_id)
            .bind(family)
            .fetch_optional(&mut *tx)
            .await
            .map_err(receipt_db_error)?;
            row.map(|row| {
                let payload: SqlxJson<Value> = row.get("payload");
                json!({
                    "id": receipt_id,"source_id":source_id,"family":family,
                    "actor":row.get::<String,_>("actor"),"kind":row.get::<String,_>("action"),
                    "phase":row.get::<String,_>("subject_type"),
                    "subject_id":row.get::<String,_>("subject_id"),"payload":payload.0,
                    "ts":row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
                    "verification_supported":false,
                })
            })
        }
        "spend" => {
            let row = sqlx::query(
                r#"SELECT id,task_id,agent_ref,kind,amount::text AS amount,unit,meta,created_at
                     FROM spend_events WHERE company_id=$1 AND id=$2"#,
            )
            .bind(company_id)
            .bind(source_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(receipt_db_error)?;
            row.map(|row| {
                let payload: SqlxJson<Value> = row.get("meta");
                json!({
                    "id":receipt_id,"source_id":source_id,"family":"spend",
                    "task_id":row.get::<Option<Uuid>,_>("task_id"),
                    "agent_ref":row.get::<Option<String>,_>("agent_ref"),
                    "kind":row.get::<String,_>("kind"),
                    "amount":row.get::<String,_>("amount"),
                    "unit":row.get::<String,_>("unit"),"payload":payload.0,
                    "ts":row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
                    "verification_supported":false,
                })
            })
        }
        _ => unreachable!("receipt family validated"),
    };
    let Some(receipt) = receipt else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"receipt not found"})),
        ));
    };
    tx.commit().await.map_err(receipt_db_error)?;
    Ok(Json(json!({
        "schema":"hsm.company_os.receipt.v1",
        "company_id":company_id,
        "receipt":receipt,
    })))
}

async fn receipt_verify(
    State(st): State<ConsoleState>,
    Path((company_id, receipt_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ReceiptApiError> {
    let (family, source_id) = parse_receipt_id(&receipt_id)?;
    if family != "terminal" {
        let _ = receipt_show(State(st), Path((company_id, receipt_id.clone())), headers).await?;
        return Ok(Json(json!({
            "schema":"hsm.company_os.receipt_verification.v1",
            "company_id":company_id,
            "receipt_id":receipt_id,
            "family":family,
            "verification_supported":false,
            "verified":Value::Null,
            "reason":"no_authoritative_digest_contract",
        })));
    }
    let mut tx = begin_receipt_read(&st, company_id, &headers).await?;
    let row = sqlx::query(
        r#"SELECT receipt.sequence,receipt.previous_hash,receipt.receipt_hash,
                  company_terminal_receipt_hash(
                      receipt.id,receipt.company_id,receipt.sequence,receipt.task_id,
                      receipt.run_id,receipt.terminal_generation,receipt.terminal_state,
                      receipt.receipt_kind,receipt.previous_hash,receipt.payload
                  ) AS computed_hash,
                  CASE WHEN receipt.sequence=1 THEN repeat('0',64)
                       ELSE previous.receipt_hash END AS expected_previous_hash
             FROM company_terminal_receipts receipt
             LEFT JOIN company_terminal_receipts previous
               ON previous.company_id=receipt.company_id
              AND previous.sequence=receipt.sequence-1
            WHERE receipt.company_id=$1 AND receipt.id=$2"#,
    )
    .bind(company_id)
    .bind(source_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(receipt_db_error)?;
    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"receipt not found"})),
        ));
    };
    let chain = sqlx::query(
        r#"SELECT valid,checked_count,first_bad_sequence,expected_head_hash
             FROM company_verify_terminal_receipt_chain($1)"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(receipt_db_error)?;
    let stored_hash = row.get::<String, _>("receipt_hash");
    let computed_hash = row.get::<String, _>("computed_hash");
    let previous_hash = row.get::<String, _>("previous_hash");
    let expected_previous_hash = row.get::<Option<String>, _>("expected_previous_hash");
    let hash_matches = stored_hash == computed_hash;
    let previous_link_matches = expected_previous_hash
        .as_deref()
        .is_some_and(|expected| expected == previous_hash);
    let chain_valid = chain.get::<bool, _>("valid");
    let verified = hash_matches && previous_link_matches && chain_valid;
    let response = json!({
        "schema":"hsm.company_os.receipt_verification.v1",
        "company_id":company_id,
        "receipt_id":receipt_id,
        "family":"terminal",
        "verification_supported":true,
        "verified":verified,
        "evidence":{
            "sequence":row.get::<i64,_>("sequence"),
            "stored_hash":stored_hash,
            "computed_hash":computed_hash,
            "hash_matches":hash_matches,
            "previous_hash":previous_hash,
            "expected_previous_hash":expected_previous_hash,
            "previous_link_matches":previous_link_matches,
            "company_chain":{
                "valid":chain_valid,
                "checked_count":chain.get::<i64,_>("checked_count"),
                "first_bad_sequence":chain.get::<Option<i64>,_>("first_bad_sequence"),
                "expected_head_hash":chain.get::<String,_>("expected_head_hash"),
            }
        }
    });
    tx.commit().await.map_err(receipt_db_error)?;
    Ok(Json(response))
}

async fn list_skills_store(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT s.slug, s.name, s.description, s.source,
                  COALESCE(i.install_count, 0) AS install_count,
                  i.status AS install_status
           FROM company_skills s
           LEFT JOIN company_skill_installs i
             ON i.company_id = s.company_id AND i.skill_slug = s.slug
           WHERE s.company_id = $1
           ORDER BY install_count DESC, s.slug
           LIMIT 500"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let skills: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "slug": r.get::<String, _>("slug"),
                "name": r.get::<String, _>("name"),
                "description": r.get::<String, _>("description"),
                "source": r.get::<String, _>("source"),
                "install_count": r.get::<i32, _>("install_count"),
                "install_status": r.get::<Option<String>, _>("install_status"),
            })
        })
        .collect();
    Ok(Json(
        json!({ "skills": skills, "receipt": RECEIPT_SKILLS_STORE }),
    ))
}

async fn install_skill(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SkillInstallBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let slug = clean_required(&body.skill_slug, "skill_slug")?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let row = sqlx::query(
        r#"INSERT INTO company_skill_installs
           (company_id, skill_slug, source, installed_by, metadata)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (company_id, skill_slug)
           DO UPDATE SET install_count = company_skill_installs.install_count + 1,
                         status = 'installed',
                         metadata = EXCLUDED.metadata,
                         updated_at = now()
           RETURNING id, install_count"#,
    )
    .bind(company_id)
    .bind(&slug)
    .bind(body.source.unwrap_or_else(|| "company_skills".to_string()))
    .bind(body.installed_by.unwrap_or_else(|| "operator".to_string()))
    .bind(SqlxJson(value_or_object(body.metadata)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let install_id: Uuid = row.get("id");
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "skill_install_recorded",
        "skill_install",
        &install_id.to_string(),
        json!({
            "skill_slug": &slug,
            "install_count": row.get::<i32, _>("install_count"),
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
    Ok(Json(json!({
        "install_id": install_id,
        "skill_slug": slug,
        "install_count": row.get::<i32, _>("install_count"),
        "receipt": RECEIPT_SKILLS_STORE
    })))
}

async fn list_sandbox_providers(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT id, name, provider_type, endpoint, capabilities, diagnostics, status,
                  created_at::text, updated_at::text
           FROM company_sandbox_providers WHERE company_id = $1 ORDER BY name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let providers: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "name": r.get::<String, _>("name"),
                "provider_type": r.get::<String, _>("provider_type"),
                "endpoint": r.get::<Option<String>, _>("endpoint"),
                "capabilities": r.get::<SqlxJson<Value>, _>("capabilities").0,
                "diagnostics": r.get::<SqlxJson<Value>, _>("diagnostics").0,
                "status": r.get::<String, _>("status"),
            })
        })
        .collect();
    Ok(Json(
        json!({ "providers": providers, "receipt": RECEIPT_SANDBOX_PROVIDER }),
    ))
}

async fn register_sandbox_provider(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SandboxProviderBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let name = clean_required(&body.name, "name")?;
    let provider_type = clean_required(&body.provider_type, "provider_type")?;
    let capabilities = value_or_object(body.capabilities);
    let diagnostics = json!({
        "self_hostable": true,
        "hardened_runtime_images": capabilities.get("hardenedRuntimeImages").and_then(Value::as_bool).unwrap_or(false),
        "network_policy": capabilities.get("networkPolicy").cloned().unwrap_or(Value::Null),
        "status": "registered"
    });
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let row = sqlx::query(
        r#"INSERT INTO company_sandbox_providers
           (company_id, name, provider_type, endpoint, capabilities, diagnostics)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (company_id, name)
           DO UPDATE SET provider_type = EXCLUDED.provider_type,
                         endpoint = EXCLUDED.endpoint,
                         capabilities = EXCLUDED.capabilities,
                         diagnostics = EXCLUDED.diagnostics,
                         status = 'registered',
                         updated_at = now()
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&name)
    .bind(&provider_type)
    .bind(body.endpoint.as_deref())
    .bind(SqlxJson(capabilities))
    .bind(SqlxJson(diagnostics.clone()))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let provider_id: Uuid = row.get("id");
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "sandbox_provider_registered",
        "sandbox_provider",
        &provider_id.to_string(),
        json!({
            "name": &name,
            "provider_type": &provider_type,
            "endpoint": body.endpoint,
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
    Ok(Json(json!({
        "provider_id": provider_id,
        "diagnostics": diagnostics,
        "receipt": RECEIPT_SANDBOX_PROVIDER
    })))
}

async fn tenant_isolation_audit(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let active_keys: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_tenant_jwt_keys WHERE company_id = $1 AND status = 'active'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let plugin_tables_scoped = [
        "company_external_adapter_installs",
        "company_routines",
        "company_skill_installs",
        "company_sandbox_providers",
        "company_tenant_jwt_keys",
    ];
    Ok(Json(json!({
        "company_id": company_id,
        "active_jwt_keys": active_keys,
        "plugin_tables_company_scoped": plugin_tables_scoped,
        "local_agent_writeback": {
            "key_table": "company_tenant_jwt_keys",
            "payload_claims": ["company_id", "agent_id", "install_id", "exp", "kid"]
        },
        "receipt": RECEIPT_TENANT_AUDIT
    })))
}

async fn agent_budget_status(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT a.id, a.name, a.role, a.budget_monthly_cents,
                  COALESCE(SUM(se.amount), 0)::float8 AS spend_usd
           FROM company_agents a
           LEFT JOIN spend_events se
             ON se.company_id = a.company_id
            AND se.company_agent_id = a.id
            AND se.created_at >= date_trunc('month', now())
           WHERE a.company_id = $1
           GROUP BY a.id, a.name, a.role, a.budget_monthly_cents
           ORDER BY a.name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let (unresolved_events, unresolved_usd): (i64, f64) = sqlx::query_as(
        r#"SELECT count(*)::bigint,COALESCE(sum(amount),0)::float8
           FROM spend_events
           WHERE company_id=$1 AND company_agent_id IS NULL
             AND agent_ref IS NOT NULL AND btrim(agent_ref)<>''
             AND created_at>=date_trunc('month',now())"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let default_cap = super::spend_identity::company_default_agent_monthly_cap(pool, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let agents: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            // Same resolution the hard stop enforces: an agent with no positive
            // budget is reported against the inherited company default, never
            // as "unbudgeted".
            let explicit = r
                .get::<Option<i32>, _>("budget_monthly_cents")
                .filter(|cents| *cents > 0);
            let (budget, budget_source) = match explicit {
                Some(cents) => (i64::from(cents), "agent"),
                None => (default_cap.cents, default_cap.source.as_str()),
            };
            let spend_cents = (r.get::<f64, _>("spend_usd") * 100.0).round() as i64;
            let pct = if budget > 0 {
                Some((spend_cents as f64 / budget as f64) * 100.0)
            } else {
                None
            };
            let status = match pct {
                Some(p) if p >= 100.0 => "paused",
                Some(p) if p >= 80.0 => "warn",
                Some(_) => "ok",
                None => "unbudgeted",
            };
            json!({
                "agent_id": r.get::<Uuid, _>("id"),
                "name": r.get::<String, _>("name"),
                "role": r.get::<String, _>("role"),
                "budget_monthly_cents": budget,
                "budget_source": budget_source,
                "spend_monthly_cents": spend_cents,
                "usage_percent": pct,
                "status": status,
            })
        })
        .collect();
    Ok(Json(json!({
        "agents": agents,
        "unresolved_agent_spend": {
            "events": unresolved_events,
            "amount_usd": unresolved_usd,
            "admission_policy": "fail_closed_when_agent_budget_is_enforced",
        },
        "receipt": [RECEIPT_BUDGET_WARN, RECEIPT_BUDGET_HARD]
    })))
}

#[cfg(test)]
pub(crate) async fn enforce_agent_monthly_budget(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let agent = super::spend_identity::resolve_active_spend_agent(pool, company_id, agent_ref)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let Some(agent) = agent else {
        return Ok(());
    };
    enforce_resolved_agent_monthly_budget(pool, company_id, &agent).await
}

pub(crate) async fn enforce_resolved_agent_monthly_budget(
    pool: &PgPool,
    company_id: Uuid,
    agent: &super::spend_identity::ResolvedSpendAgent,
) -> Result<(), (StatusCode, Json<Value>)> {
    // NULL / non-positive budgets inherit the company default; they are never
    // "unbounded". A failed default lookup blocks execution like a failed
    // usage query does.
    let budget = super::spend_identity::effective_agent_monthly_cap_cents(pool, company_id, agent)
        .await
        .map_err(|error| {
            tracing::error!(
                target: "hsm_company_budget",
                %company_id,
                company_agent_id = %agent.id,
                %error,
                "agent monthly budget cap lookup failed"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "budget usage unavailable; execution blocked" })),
            )
        })?
        .cents;
    let monthly = super::spend_identity::monthly_agent_spend(pool, company_id, agent.id)
        .await
        .map_err(|error| {
            tracing::error!(
                target: "hsm_company_budget",
                %company_id,
                company_agent_id = %agent.id,
                agent_ref = %agent.name,
                %error,
                "agent hard-stop budget usage query failed"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "budget usage unavailable; execution blocked" })),
            )
        })?;
    if monthly.unresolved_events > 0 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "agent budget identity is unresolved; governed reconciliation required",
                "code": "agent_spend_identity_unresolved",
                "company_agent_id": agent.id,
                "agent_ref": agent.name,
                "unresolved_events": monthly.unresolved_events,
                "unresolved_cents": monthly.unresolved_cents,
            })),
        ));
    }
    let spend_cents = monthly.spend_cents;
    let usage = spend_cents as f64 / budget as f64;
    if usage >= 1.0 {
        emit_governance_receipt(
            pool,
            company_id,
            "system",
            RECEIPT_BUDGET_HARD,
            "company_agent",
            &agent.id.to_string(),
            json!({ "agent_ref": agent.name, "spend_cents": spend_cents, "budget_cents": budget }),
        )
        .await;
        return Err((
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({
                "error": "agent monthly budget exhausted",
                "receipt": RECEIPT_BUDGET_HARD,
                "company_agent_id": agent.id,
                "agent_ref": agent.name,
                "spend_cents": spend_cents,
                "budget_cents": budget
            })),
        ));
    }
    if usage >= 0.8 {
        emit_governance_receipt(
            pool,
            company_id,
            "system",
            RECEIPT_BUDGET_WARN,
            "company_agent",
            &agent.id.to_string(),
            json!({ "agent_ref": agent.name, "spend_cents": spend_cents, "budget_cents": budget }),
        )
        .await;
    }
    Ok(())
}

#[cfg(test)]
mod immutable_spend_identity_tests {
    use super::enforce_agent_monthly_budget;
    use axum::http::StatusCode;
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn agent(pool: &PgPool, company_id: Uuid, name: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_agents(company_id,name,status,budget_monthly_cents)
               VALUES($1,$2,'active',100) RETURNING id"#,
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn immutable_identity_survives_rename_and_does_not_charge_case_collision_or_name_reuse(
        pool: PgPool,
    ) {
        let company_id = company(&pool, "spend-identity-rename-reuse").await;
        let original_id = agent(&pool, company_id, "Worker").await;
        let case_collision_id = agent(&pool, company_id, "worker").await;
        let spend_event_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount)
               VALUES($1,$2,'Worker','llm',1.00) RETURNING id"#,
        )
        .bind(company_id)
        .bind(original_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let canonicalized: (String, String) = sqlx::query_as(
            r#"INSERT INTO spend_events(company_id,company_agent_id,kind,amount)
               VALUES($1,$2,'llm',0.00)
               RETURNING agent_ref,agent_identity_status"#,
        )
        .bind(company_id)
        .bind(original_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(canonicalized, ("Worker".to_string(), "bound".to_string()));
        assert!(
            sqlx::query("UPDATE spend_events SET company_agent_id=$2 WHERE id=$1")
                .bind(spend_event_id)
                .bind(case_collision_id)
                .execute(&pool)
                .await
                .is_err(),
            "bound spend identity must be immutable"
        );

        let original = enforce_agent_monthly_budget(&pool, company_id, "Worker").await;
        assert_eq!(original.unwrap_err().0, StatusCode::PAYMENT_REQUIRED);
        assert!(
            enforce_agent_monthly_budget(&pool, company_id, "worker")
                .await
                .is_ok(),
            "case-colliding agent must not inherit another UUID's spend"
        );
        let ambiguous =
            super::super::http_api::enforce_runtime_budget_stop(&pool, company_id, "WORKER")
                .await
                .unwrap_err();
        assert_eq!(ambiguous.0, StatusCode::CONFLICT);
        assert_eq!(ambiguous.1 .0["code"], "active_agent_identity_required");

        sqlx::query("UPDATE company_agents SET name='retired-worker' WHERE id=$1")
            .bind(original_id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            enforce_agent_monthly_budget(&pool, company_id, "retired-worker")
                .await
                .unwrap_err()
                .0,
            StatusCode::PAYMENT_REQUIRED,
            "rename must not erase spend bound to the immutable agent"
        );
        let reused_id = agent(&pool, company_id, "Worker").await;
        assert_ne!(reused_id, original_id);
        assert!(
            enforce_agent_monthly_budget(&pool, company_id, "Worker")
                .await
                .is_ok(),
            "a new agent reusing the exact old name must not inherit historical spend"
        );
        assert!(
            enforce_agent_monthly_budget(&pool, company_id, "worker")
                .await
                .is_ok(),
            "name reuse/collision must not transfer historical spend"
        );

        let cross_tenant = company(&pool, "spend-identity-cross-tenant").await;
        let mut attack_session = pool.acquire().await.unwrap();
        sqlx::query(
            r#"CREATE TEMP TABLE company_agents(
                   id UUID,company_id UUID,name TEXT
               )"#,
        )
        .execute(&mut *attack_session)
        .await
        .unwrap();
        sqlx::query("INSERT INTO pg_temp.company_agents VALUES($1,$2,'forged')")
            .bind(case_collision_id)
            .bind(cross_tenant)
            .execute(&mut *attack_session)
            .await
            .unwrap();
        let cross_tenant_insert = sqlx::query(
            r#"INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount)
               VALUES($1,$2,'forged','llm',1.00)"#,
        )
        .bind(cross_tenant)
        .bind(case_collision_id)
        .execute(&mut *attack_session)
        .await;
        assert!(
            cross_tenant_insert.is_err(),
            "cross-tenant UUID must fail even when pg_temp shadows company_agents"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unresolved_historical_agent_spend_fails_closed_without_guessing(pool: PgPool) {
        let company_id = company(&pool, "spend-identity-unresolved").await;
        agent(&pool, company_id, "new-owner").await;
        sqlx::query(
            r#"INSERT INTO spend_events(company_id,agent_ref,kind,amount)
               VALUES($1,'retired-or-reused-name','llm',0.01)"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        let (status, body) = enforce_agent_monthly_budget(&pool, company_id, "new-owner")
            .await
            .unwrap_err();
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body.0["code"], "agent_spend_identity_unresolved");
    }
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/paperclip-parity/status",
            get(status),
        )
        .route(
            "/api/company/companies/:company_id/external-adapter/install",
            post(install_adapter),
        )
        .route(
            "/api/company/companies/:company_id/external-adapter/:install_id/migrate-agent",
            post(migrate_agent),
        )
        .route(
            "/api/company/companies/:company_id/external-adapter/:install_id/verify",
            post(verify_adapter),
        )
        .route(
            "/api/company/companies/:company_id/routines",
            get(list_routines).post(create_routine),
        )
        .route(
            "/api/company/companies/:company_id/routines/:routine_id/runs",
            get(list_routine_runs).post(create_routine_run),
        )
        .route(
            "/api/company/companies/:company_id/squads",
            get(list_squads).post(create_squad),
        )
        .route(
            "/api/company/companies/:company_id/squads/:squad_id",
            patch(update_squad),
        )
        .route(
            "/api/company/companies/:company_id/squads/:squad_id/members",
            post(add_squad_member),
        )
        .route(
            "/api/company/companies/:company_id/squads/:squad_id/members/:member_agent_id",
            axum::routing::delete(remove_squad_member),
        )
        .route(
            "/api/company/companies/:company_id/squads/:squad_id/route",
            post(route_squad),
        )
        .route("/api/company/companies/:company_id/receipts", get(receipts))
        .route(
            "/api/company/companies/:company_id/receipts/:receipt_id",
            get(receipt_show),
        )
        .route(
            "/api/company/companies/:company_id/receipts/:receipt_id/verify",
            get(receipt_verify),
        )
        .route(
            "/api/company/companies/:company_id/skills-store",
            get(list_skills_store),
        )
        .route(
            "/api/company/companies/:company_id/skills-store/install",
            post(install_skill),
        )
        .route(
            "/api/company/companies/:company_id/sandbox-providers",
            get(list_sandbox_providers),
        )
        .route(
            "/api/company/companies/:company_id/sandbox-providers/register",
            post(register_sandbox_provider),
        )
        .route(
            "/api/company/companies/:company_id/tenant-isolation/audit",
            get(tenant_isolation_audit),
        )
        .route(
            "/api/company/companies/:company_id/agent-budgets/status",
            get(agent_budget_status),
        )
}

#[cfg(test)]
#[path = "paperclip_parity/receipts_tests.rs"]
mod receipts_tests;

#[cfg(test)]
#[path = "paperclip_parity/squads_tests.rs"]
mod squads_tests;
