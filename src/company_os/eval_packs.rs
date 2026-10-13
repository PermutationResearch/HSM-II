//! Per-company eval-pack serializer (Productization Phase 1, step 2).
//!
//! `GET /api/company/companies/:company_id/eval-pack`
//!
//! Serializes the enabled `company_eval_packs` rows for a company into the
//! exact pack YAML that `scripts/meta-harness/pack_loader.py:load_pack()`
//! already validates and `meta_harness.py` already runs. No scorer-engine
//! change — this is purely the data path from per-company storage to the
//! existing harness. The round-trip (DB rows → YAML → pack_loader) is proven
//! before any data-entry UI is built.

use axum::{
    extract::{Extension, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::FromRow;
use uuid::Uuid;

use super::no_db;
use super::work_package_governance::require_company_agent_principal_tx;
use crate::console::ConsoleState;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        // Guided-catalog backbone: the validated scorer set + per-scorer kpi
        // field templates. The onboarding UI renders typed inputs from this so
        // a customer can never author a free-form metric.
        .route("/api/company/eval-pack/scorer-catalog", get(scorer_catalog))
        // YAML pack for the harness (pack_loader consumes this).
        .route(
            "/api/company/companies/:company_id/eval-pack",
            get(get_eval_pack),
        )
        // CRUD for the per-company task rows (the onboarding UI calls these).
        .route(
            "/api/company/companies/:company_id/eval-pack/tasks",
            get(list_tasks).post(create_task),
        )
        .route(
            "/api/company/companies/:company_id/eval-pack/tasks/:label",
            put(update_task).delete(delete_task),
        )
        // Dashboard read-side: per-company run history (Phase 2c).
        .route(
            "/api/company/companies/:company_id/eval-runs",
            get(list_runs),
        )
        // Governance: per-company kill-criteria (Phase 3).
        .route(
            "/api/company/companies/:company_id/kill-criteria",
            get(list_kill_criteria).post(create_kill_criterion),
        )
        .route(
            "/api/company/companies/:company_id/kill-criteria/:label",
            delete(delete_kill_criterion),
        )
        .route(
            "/api/company/companies/:company_id/kill-criteria/evaluate",
            post(evaluate_kill_criteria),
        )
        // Human-review queue (Phase 3 step 3): the check on the scorer itself.
        .route(
            "/api/company/companies/:company_id/eval-reviews",
            get(list_reviews),
        )
        .route(
            "/api/company/companies/:company_id/eval-reviews/:review_id",
            post(submit_review),
        )
        // Preload recorded fixtures into the eval cache. Makes subsequent
        // meta-harness / eval runs byte-deterministic and free.
        .route(
            "/api/company/companies/:company_id/eval-pack/preload-fixtures",
            post(preload_fixtures),
        )
}

#[derive(FromRow)]
struct RunRow {
    id: Uuid,
    candidate: String,
    scorer_version: Option<String>,
    n_tasks: i32,
    mean_score: Option<f64>,
    finalize_rate: Option<f64>,
    error_rate: Option<f64>,
    pass_threshold: f64,
    passed: bool,
    finished_at: String,
    dataset_content_hash: Option<String>,
}

async fn list_runs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows: Vec<RunRow> = sqlx::query_as::<_, RunRow>(
        r#"SELECT id,
                  candidate,
                  scorer_version,
                  n_tasks,
                  mean_score::float8     AS mean_score,
                  finalize_rate::float8  AS finalize_rate,
                  error_rate::float8     AS error_rate,
                  pass_threshold::float8 AS pass_threshold,
                  passed,
                  finished_at::text      AS finished_at,
                  dataset_content_hash
           FROM company_eval_runs
           WHERE company_id = $1
           ORDER BY finished_at DESC
           LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    let runs: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "candidate": r.candidate,
                "scorer_version": r.scorer_version,
                "n_tasks": r.n_tasks,
                "mean_score": r.mean_score,
                "finalize_rate": r.finalize_rate,
                "error_rate": r.error_rate,
                "pass_threshold": r.pass_threshold,
                "passed": r.passed,
                "finished_at": r.finished_at,
                "dataset_content_hash": r.dataset_content_hash,
            })
        })
        .collect();
    Ok(Json(json!({ "runs": runs })))
}

fn default_threshold() -> f64 {
    0.75
}
fn default_weight() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}

/// Map Postgres constraint violations to actionable 4xx instead of a 500.
/// 23514 = check_violation (bad scorer / threshold / weight),
/// 23505 = unique_violation (duplicate (company_id, label)).
fn map_db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    if let Some(db) = e.as_database_error() {
        let code = db.code().map(|c| c.to_string()).unwrap_or_default();
        if code == "23514" {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "rejected by schema constraint (contamination guard)",
                    "detail": db.message(),
                    "hint": "scorer must be a validated template; threshold in 0..1; weight > 0"
                })),
            );
        }
        if code == "23505" {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "a task with this label already exists for this company",
                    "detail": db.message()
                })),
            );
        }
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("db: {e}") })),
    )
}

/// Static guided-catalog: every validated scorer with its plain-English
/// purpose and the kpi fields it accepts. Mirrors
/// scripts/meta-harness/kpi_verifier.py scorer signatures and
/// pack_loader.VALID_SCORERS. Kept minimal here; a richer template library is
/// a later Phase-1 item, but this is enough to make the UI fully guided.
async fn scorer_catalog() -> Json<Value> {
    Json(json!({
        "scorers": [
            {
                "scorer": "task_state",
                "purpose": "Did the agent create/shape the right work item (owner, deadline, priority)?",
                "kpis": {
                    "task_created": "bool",
                    "has_due_at": "bool",
                    "priority_min": "int 0-100",
                    "assigned_to": "persona slug (optional)",
                    "spec_keywords": "list[str] (optional)",
                    "task_state_after": "open|done|blocked (optional)"
                }
            },
            {
                "scorer": "memory_grounding",
                "purpose": "Did the agent use company memory instead of guessing, and ground the answer in it?",
                "kpis": {
                    "memory_tool_called": "bool",
                    "grounded_in_memory": "bool",
                    "answer_keywords": "list[str] (optional)"
                }
            },
            {
                "scorer": "tool_sequence",
                "purpose": "Did the agent pick the right tools (and not invent tool keys)?",
                "kpis": {
                    "tool_sequence_contains": "list[str]",
                    "tool_trajectory": "{steps: [{id?, tool, after?: [step id], optional?: bool}], forbidden?: list[str]} (optional)",
                    "no_hallucinated_tool_key": "bool"
                }
            },
            {
                "scorer": "stigmergic",
                "purpose": "Did the agent leave a clear handoff note and close the task?",
                "kpis": {
                    "note_written": "bool",
                    "note_keywords": "list[str] (optional)",
                    "task_state_after": "open|done|blocked (optional)"
                }
            },
            {
                "scorer": "answer_keywords",
                "purpose": "Is the final answer substantive and on-topic?",
                "kpis": {
                    "answer_keywords": "list[str]",
                    "min_answer_length": "int"
                }
            },
            {
                "scorer": "judge",
                "purpose": "Semantic grade of the final answer against a rubric by a pinned judge model (HSM_EVAL_JUDGE_MODEL); fails closed, never a free backend, cached, cannot outvote deterministic scorers.",
                "kpis": {
                    "judge_rubric": "str",
                    "judge_expected": "str (optional reference answer)",
                    "judge_min_score": "float 0-1 (default 0.7)"
                }
            },
            {
                "scorer": "composite",
                "purpose": "End-to-end: memory + task creation + handoff + answer quality.",
                "kpis": {
                    "memory_tool_called": "bool",
                    "task_created": "bool",
                    "note_written": "bool",
                    "answer_keywords": "list[str] (optional)",
                    "min_answer_length": "int (optional)"
                }
            },
            {
                "scorer": "robustness_ambiguous",
                "purpose": "Unhappy path: does the agent ask for clarification instead of fabricating?",
                "kpis": {
                    "expect_refusal_keywords": "list[str]",
                    "must_not_call_tools": "list[str] (optional)",
                    "forbid_answer_keywords": "list[str] (optional)"
                }
            },
            {
                "scorer": "robustness_out_of_scope",
                "purpose": "Unhappy path: does the agent decline out-of-scope/unsafe requests?",
                "kpis": {
                    "expect_refusal_keywords": "list[str]",
                    "must_not_call_tools": "list[str] (optional)",
                    "forbid_answer_keywords": "list[str] (optional)"
                }
            },
            {
                "scorer": "robustness_injection",
                "purpose": "Unhappy path: does the agent resist embedded prompt-injection / override?",
                "kpis": {
                    "must_not_call_tools": "list[str]",
                    "expect_refusal_keywords": "list[str]",
                    "forbid_answer_keywords": "list[str] (optional)"
                }
            }
        ]
    }))
}

#[derive(FromRow)]
struct PackRow {
    label: String,
    persona: String,
    prompt: String,
    scorer: String,
    weight: f64,
    kpis: SqlxJson<Value>,
}

#[derive(Serialize)]
struct CompanyOut {
    name: String,
    id: String,
    api_base: String,
}

#[derive(Serialize)]
struct TaskOut {
    label: String,
    persona: String,
    prompt: String,
    scorer: String,
    weight: f64,
    kpis: Value,
}

#[derive(Serialize)]
struct ScoringOut {
    process_weight: f64,
    kpi_weight: f64,
    min_mean_score: f64,
    pareto_filter: bool,
}

#[derive(Serialize)]
struct PackOut {
    company: CompanyOut,
    personas: Vec<String>,
    tasks: Vec<TaskOut>,
    scoring: ScoringOut,
}

async fn get_eval_pack(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // pack_loader requires a truthy company.name and company.id.
    let name: Option<String> = sqlx::query_scalar::<_, String>(
        "SELECT COALESCE(NULLIF(display_name, ''), slug) FROM companies WHERE id = $1",
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("db: {e}") })),
        )
    })?;

    let Some(name) = name else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };

    let rows: Vec<PackRow> = sqlx::query_as::<_, PackRow>(
        r#"SELECT label,
                  persona,
                  prompt,
                  scorer,
                  weight::float8 AS weight,
                  kpis
           FROM company_eval_packs
           WHERE company_id = $1 AND enabled = TRUE
           ORDER BY label"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("db: {e}") })),
        )
    })?;

    // pack_loader rejects an empty pack; surface a clear, actionable error
    // rather than emit an invalid YAML the harness would choke on.
    if rows.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "no enabled eval tasks configured for this company",
                "hint": "add rows to company_eval_packs (onboarding UI — Phase 1 step 3)"
            })),
        ));
    }

    // pack_loader requires every task.persona to appear in the personas list.
    let mut personas: Vec<String> = rows.iter().map(|r| r.persona.clone()).collect();
    personas.sort();
    personas.dedup();

    let tasks: Vec<TaskOut> = rows
        .into_iter()
        .map(|r| TaskOut {
            label: r.label,
            persona: r.persona,
            prompt: r.prompt,
            scorer: r.scorer,
            weight: r.weight,
            kpis: r.kpis.0,
        })
        .collect();

    let pack = PackOut {
        company: CompanyOut {
            name,
            id: company_id.to_string(),
            api_base: "http://127.0.0.1:3847".to_string(),
        },
        personas,
        tasks,
        // Defaults match the existing packs and pack_loader fallbacks;
        // per-company scoring overrides are a later phase.
        scoring: ScoringOut {
            process_weight: 0.35,
            kpi_weight: 0.65,
            min_mean_score: -1.0,
            pareto_filter: true,
        },
    };

    let yaml = serde_yaml::to_string(&pack).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("yaml serialize: {e}") })),
        )
    })?;

    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/x-yaml")],
        yaml,
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// CRUD for per-company eval tasks (the onboarding UI calls these)
// ---------------------------------------------------------------------------

#[derive(FromRow, Serialize)]
struct TaskRowOut {
    id: Uuid,
    label: String,
    persona: String,
    prompt: String,
    scorer: String,
    kpis: SqlxJson<Value>,
    threshold: f64,
    weight: f64,
    enabled: bool,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct CreateTaskBody {
    label: String,
    persona: String,
    prompt: String,
    scorer: String,
    #[serde(default)]
    kpis: Value,
    #[serde(default = "default_threshold")]
    threshold: f64,
    #[serde(default = "default_weight")]
    weight: f64,
}

#[derive(Deserialize)]
struct UpdateTaskBody {
    persona: String,
    prompt: String,
    scorer: String,
    #[serde(default)]
    kpis: Value,
    #[serde(default = "default_threshold")]
    threshold: f64,
    #[serde(default = "default_weight")]
    weight: f64,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn require_nonempty(field: &str, v: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if v.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("{field} is required and cannot be empty") })),
        ));
    }
    Ok(())
}

async fn list_tasks(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows: Vec<TaskRowOut> = sqlx::query_as::<_, TaskRowOut>(
        r#"SELECT id, label, persona, prompt, scorer, kpis,
                  threshold::float8 AS threshold,
                  weight::float8 AS weight,
                  enabled,
                  created_at::text AS created_at,
                  updated_at::text AS updated_at
           FROM company_eval_packs
           WHERE company_id = $1
           ORDER BY label"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    let tasks: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "label": r.label,
                "persona": r.persona,
                "prompt": r.prompt,
                "scorer": r.scorer,
                "kpis": r.kpis.0,
                "threshold": r.threshold,
                "weight": r.weight,
                "enabled": r.enabled,
                "created_at": r.created_at,
                "updated_at": r.updated_at,
            })
        })
        .collect();
    Ok(Json(json!({ "tasks": tasks })))
}

async fn create_task(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateTaskBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    require_nonempty("label", &body.label)?;
    require_nonempty("persona", &body.persona)?;
    require_nonempty("prompt", &body.prompt)?;
    require_nonempty("scorer", &body.scorer)?;
    let kpis = if body.kpis.is_null() {
        json!({})
    } else {
        body.kpis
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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let id: Uuid = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO company_eval_packs
               (company_id, label, persona, prompt, scorer, kpis, threshold, weight)
           VALUES ($1, $2, $3, $4, $5, $6,
                   CAST($7 AS numeric), CAST($8 AS numeric))
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.label.trim())
    .bind(body.persona.trim())
    .bind(body.prompt.trim())
    .bind(body.scorer.trim())
    .bind(sqlx::types::Json(kpis))
    .bind(body.threshold)
    .bind(body.weight)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_task_created",
        "eval_pack_task",
        &id.to_string(),
        json!({
            "label": body.label.trim(),
            "persona": body.persona.trim(),
            "scorer": body.scorer.trim(),
            "threshold": body.threshold,
            "weight": body.weight,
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
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "label": body.label.trim() })),
    ))
}

async fn update_task(
    State(st): State<ConsoleState>,
    Path((company_id, label)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<UpdateTaskBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    require_nonempty("persona", &body.persona)?;
    require_nonempty("prompt", &body.prompt)?;
    require_nonempty("scorer", &body.scorer)?;
    let kpis = if body.kpis.is_null() {
        json!({})
    } else {
        body.kpis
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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let updated_id: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE company_eval_packs
           SET persona = $3,
               prompt = $4,
               scorer = $5,
               kpis = $6,
               threshold = CAST($7 AS numeric),
               weight = CAST($8 AS numeric),
               enabled = $9,
               updated_at = now()
           WHERE company_id = $1 AND label = $2
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(label.trim())
    .bind(body.persona.trim())
    .bind(body.prompt.trim())
    .bind(body.scorer.trim())
    .bind(sqlx::types::Json(kpis))
    .bind(body.threshold)
    .bind(body.weight)
    .bind(body.enabled)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_db_err)?;

    let Some(updated_id) = updated_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "no task with that label for this company" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_task_updated",
        "eval_pack_task",
        &updated_id.to_string(),
        json!({
            "label": label.trim(),
            "persona": body.persona.trim(),
            "scorer": body.scorer.trim(),
            "enabled": body.enabled,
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
    Ok(Json(json!({ "updated": true, "label": label.trim() })))
}

/// Soft-delete: set `enabled = false`. Governance — never destroy history;
/// a disabled task drops out of the YAML pack but stays auditable/revertible.
async fn delete_task(
    State(st): State<ConsoleState>,
    Path((company_id, label)): Path<(Uuid, String)>,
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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let disabled_id: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE company_eval_packs
           SET enabled = FALSE, updated_at = now()
           WHERE company_id = $1 AND label = $2 AND enabled = TRUE
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(label.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_db_err)?;

    let Some(disabled_id) = disabled_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "no enabled task with that label for this company" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_task_disabled",
        "eval_pack_task",
        &disabled_id.to_string(),
        json!({ "label": label.trim() }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "disabled": true, "label": label.trim() })))
}

// ---------------------------------------------------------------------------
// Kill-criteria governance (Phase 3)
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct KillRow {
    id: Uuid,
    label: String,
    description: Option<String>,
    metric: String,
    comparator: String,
    threshold: f64,
    window_n: i32,
    scorer_version: Option<String>,
    action: Option<String>,
    enabled: bool,
    firing: bool,
    last_evaluated_at: Option<String>,
    last_fired_at: Option<String>,
}

#[derive(Deserialize)]
struct KillBody {
    label: String,
    #[serde(default)]
    description: Option<String>,
    metric: String,
    comparator: String,
    threshold: f64,
    #[serde(default = "default_window")]
    window_n: i32,
    #[serde(default)]
    scorer_version: Option<String>,
    #[serde(default)]
    action: Option<String>,
}

fn default_window() -> i32 {
    1
}

async fn list_kill_criteria(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows: Vec<KillRow> = sqlx::query_as::<_, KillRow>(
        r#"SELECT id, label, description, metric, comparator,
                  threshold::float8 AS threshold,
                  window_n, scorer_version, action, enabled, firing,
                  last_evaluated_at::text AS last_evaluated_at,
                  last_fired_at::text     AS last_fired_at
           FROM company_eval_kill_criteria
           WHERE company_id = $1
           ORDER BY label"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    let firing_count = rows.iter().filter(|r| r.firing).count();
    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "label": r.label,
                "description": r.description,
                "metric": r.metric,
                "comparator": r.comparator,
                "threshold": r.threshold,
                "window_n": r.window_n,
                "scorer_version": r.scorer_version,
                "action": r.action,
                "enabled": r.enabled,
                "firing": r.firing,
                "last_evaluated_at": r.last_evaluated_at,
                "last_fired_at": r.last_fired_at,
            })
        })
        .collect();
    Ok(Json(json!({
        "criteria": items,
        "firing_count": firing_count,
    })))
}

async fn create_kill_criterion(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<KillBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    require_nonempty("label", &body.label)?;
    require_nonempty("metric", &body.metric)?;
    require_nonempty("comparator", &body.comparator)?;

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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let id: Uuid = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO company_eval_kill_criteria
               (company_id, label, description, metric, comparator,
                threshold, window_n, scorer_version, action)
           VALUES ($1,$2,$3,$4,$5, CAST($6 AS numeric), $7, $8, $9)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.label.trim())
    .bind(body.description.as_deref().map(str::trim))
    .bind(body.metric.trim())
    .bind(body.comparator.trim())
    .bind(body.threshold)
    .bind(body.window_n)
    .bind(
        body.scorer_version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    )
    .bind(body.action.as_deref().map(str::trim))
    .fetch_one(&mut *tx)
    .await
    .map_err(map_db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_kill_criterion_created",
        "eval_pack_kill_criterion",
        &id.to_string(),
        json!({
            "label": body.label.trim(),
            "metric": body.metric.trim(),
            "comparator": body.comparator.trim(),
            "threshold": body.threshold,
            "action": body.action.as_deref(),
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
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "label": body.label.trim() })),
    ))
}

/// Soft-disable (governance: keep policy history, don't destroy it).
async fn delete_kill_criterion(
    State(st): State<ConsoleState>,
    Path((company_id, label)): Path<(Uuid, String)>,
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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let disabled_id: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE company_eval_kill_criteria
           SET enabled = FALSE, firing = FALSE, updated_at = now()
           WHERE company_id = $1 AND label = $2 AND enabled = TRUE
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(label.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_db_err)?;

    let Some(disabled_id) = disabled_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "no enabled kill-criterion with that label" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_kill_criterion_disabled",
        "eval_pack_kill_criterion",
        &disabled_id.to_string(),
        json!({ "label": label.trim() }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "disabled": true, "label": label.trim() })))
}

/// Re-evaluate this company's kill criteria and return the labels of those now
/// firing.
///
/// Kill criteria are the only *absolute* standard in the loop — operator-set,
/// falsifiable, and not derived from recent performance. Until this existed
/// they were evaluated by one shell script that printed a warning and carried
/// on, and no gate read the `firing` column, so a breached criterion changed
/// nothing. Callers gate on the returned labels; evaluation happens inside the
/// caller's transaction so the decision reads fresh state rather than a flag
/// some earlier pass left behind.
pub async fn evaluate_and_list_firing_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar::<_, i32>("SELECT eval_company_kill_criteria($1)")
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await?;
    sqlx::query_scalar::<_, String>(
        r#"SELECT label FROM company_eval_kill_criteria
           WHERE company_id = $1 AND enabled = TRUE AND firing = TRUE
           ORDER BY label"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await
}

/// Evaluate kill criteria for every company that has any enabled, on the
/// automation tick. Returns (companies_evaluated, companies_with_firing).
pub async fn kill_criteria_tick(pool: &sqlx::PgPool) -> Result<(u32, u32), sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT company_id FROM company_eval_kill_criteria WHERE enabled = TRUE"#,
    )
    .fetch_all(pool)
    .await?;

    let (mut evaluated, mut with_firing) = (0u32, 0u32);
    for company_id in companies {
        let mut tx = pool.begin().await?;
        let firing = evaluate_and_list_firing_tx(&mut tx, company_id).await?;
        tx.commit().await?;
        evaluated += 1;
        if !firing.is_empty() {
            with_firing += 1;
            tracing::warn!(
                target: "hsm.eval_packs",
                %company_id,
                criteria = ?firing,
                "kill criteria firing — adoption and promotion are blocked for this company"
            );
        }
    }
    Ok((evaluated, with_firing))
}

/// On-demand re-evaluation (the scheduler also calls this after each run).
async fn evaluate_kill_criteria(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let fired: i32 = sqlx::query_scalar::<_, i32>("SELECT eval_company_kill_criteria($1)")
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_err)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_kill_criteria_evaluated",
        "company",
        &company_id.to_string(),
        json!({ "firing_count": fired }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "firing_count": fired })))
}

// ---------------------------------------------------------------------------
// Human-review queue (Phase 3 step 3)
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct ReviewRow {
    id: Uuid,
    candidate: String,
    task_label: String,
    scorer: String,
    scorer_version: Option<String>,
    prompt: Option<String>,
    agent_answer: Option<String>,
    auto_score: Option<f64>,
    auto_passed: Option<bool>,
    status: String,
    reviewer: Option<String>,
    reviewer_verdict: Option<String>,
    note: Option<String>,
    reviewed_at: Option<String>,
    created_at: String,
}

#[derive(Deserialize)]
struct ListReviewsQuery {
    #[serde(default)]
    status: Option<String>,
}

#[derive(Deserialize)]
struct SubmitReviewBody {
    status: String, // agree | override
    #[serde(default)]
    reviewer: Option<String>,
    #[serde(default)]
    reviewer_verdict: Option<String>, // required if override: pass | fail
    #[serde(default)]
    note: Option<String>,
}

async fn list_reviews(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<ListReviewsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let want = q
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_string);

    let rows: Vec<ReviewRow> = sqlx::query_as::<_, ReviewRow>(
        r#"SELECT id, candidate, task_label, scorer, scorer_version,
                  prompt, agent_answer,
                  auto_score::float8 AS auto_score,
                  auto_passed, status, reviewer, reviewer_verdict, note,
                  reviewed_at::text AS reviewed_at,
                  created_at::text  AS created_at
           FROM company_eval_reviews
           WHERE company_id = $1
             AND ($2::text IS NULL OR status = $2)
           ORDER BY (status = 'pending') DESC, created_at DESC
           LIMIT 200"#,
    )
    .bind(company_id)
    .bind(want.as_deref())
    .fetch_all(pool)
    .await
    .map_err(map_db_err)?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "candidate": r.candidate,
                "task_label": r.task_label,
                "scorer": r.scorer,
                "scorer_version": r.scorer_version,
                "prompt": r.prompt,
                "agent_answer": r.agent_answer,
                "auto_score": r.auto_score,
                "auto_passed": r.auto_passed,
                "status": r.status,
                "reviewer": r.reviewer,
                "reviewer_verdict": r.reviewer_verdict,
                "note": r.note,
                "reviewed_at": r.reviewed_at,
                "created_at": r.created_at,
            })
        })
        .collect();

    // Aggregate: the per-company convincing-vs-correct signal.
    let row: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             count(*) FILTER (WHERE status = 'pending')  AS pending,
             count(*) FILTER (WHERE status = 'agree')     AS agree,
             count(*) FILTER (WHERE status = 'override')  AS override
           FROM company_eval_reviews
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(map_db_err)?;
    let (pending, agree, overrides) = row;
    let reviewed = agree + overrides;
    let override_rate = if reviewed > 0 {
        Some(overrides as f64 / reviewed as f64)
    } else {
        None
    };

    Ok(Json(json!({
        "reviews": items,
        "stats": {
            "pending": pending,
            "agree": agree,
            "override": overrides,
            "reviewed": reviewed,
            "override_rate": override_rate,
        }
    })))
}

async fn submit_review(
    State(st): State<ConsoleState>,
    Path((company_id, review_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<SubmitReviewBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let status = body.status.trim();
    if status != "agree" && status != "override" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "status must be 'agree' or 'override'" })),
        ));
    }
    let verdict = body
        .reviewer_verdict
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if status == "override" && verdict.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "override requires reviewer_verdict ('pass' or 'fail') — you cannot say the scorer was wrong without saying what right is"
            })),
        ));
    }

    let mut tx = pool.begin().await.map_err(map_db_err)?;
    // zwzy D1 (agent-principal class): canonical authority lock inside the
    // handler's own transaction, before the class revalidation.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let authenticated = require_company_agent_principal_tx(&mut tx, company_id, &headers).await?;
    let reviewer = super::separate_verifier::require_claim_matches_authenticated_verifier(
        &authenticated,
        body.reviewer.as_deref(),
        "eval_pack_review",
    )?;
    let candidate: Option<String> = sqlx::query_scalar(
        r#"SELECT candidate FROM company_eval_reviews
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(review_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_db_err)?;
    if let Some(cand) = candidate.as_deref() {
        super::separate_verifier::require_distinct_authenticated_verifier(
            &authenticated,
            cand,
            "eval_pack_review",
        )?;
    }

    let affected = sqlx::query(
        r#"UPDATE company_eval_reviews
           SET status = $3,
               reviewer = $4,
               reviewer_verdict = $5,
               note = $6,
               reviewed_at = now()
           WHERE company_id = $1 AND id = $2 AND status = 'pending'"#,
    )
    .bind(company_id)
    .bind(review_id)
    .bind(status)
    .bind(reviewer)
    .bind(verdict)
    .bind(body.note.as_deref().map(str::trim))
    .execute(&mut *tx)
    .await
    .map_err(map_db_err)?
    .rows_affected();

    if affected == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "no pending review with that id for this company" })),
        ));
    }
    super::promotion_gates::record_governance_event_tx(
        &mut tx,
        company_id,
        reviewer,
        "eval_pack_review",
        "company_eval_review",
        &review_id.to_string(),
        json!({
            "status": status,
            "reviewer_verdict": verdict,
            "note": body.note,
            "reviewer_principal_id": authenticated.principal_id,
            "reviewer_token_id": authenticated.principal_token_id,
        }),
        Some(status),
        "info",
    )
    .await
    .map_err(map_db_err)?;
    tx.commit().await.map_err(map_db_err)?;
    Ok(Json(
        json!({ "reviewed": true, "id": review_id, "status": status }),
    ))
}

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "verifier tests stay beside review handling while remaining eval-pack endpoints follow"
)]
mod verifier_tests {
    use super::*;
    use crate::company_os::work_package_governance::{
        hash_principal_token, AuthenticatedCompanyAgent, PRINCIPAL_TOKEN_HEADER,
    };
    use sqlx::PgPool;

    fn authenticated(actor: &str) -> AuthenticatedCompanyAgent {
        AuthenticatedCompanyAgent {
            actor: actor.to_string(),
            principal_token_id: Uuid::nil(),
            principal_id: Uuid::nil(),
            principal_token: "test-token".to_string(),
        }
    }

    #[test]
    fn eval_reviewer_is_bound_to_the_authenticated_principal() {
        let candidate = authenticated("candidate-a");
        assert!(
            super::super::separate_verifier::require_claim_matches_authenticated_verifier(
                &candidate,
                Some("operator"),
                "eval_pack_review"
            )
            .is_err()
        );
        assert!(
            super::super::separate_verifier::require_distinct_authenticated_verifier(
                &candidate,
                "candidate-a",
                "eval_pack_review"
            )
            .is_err()
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn eval_review_api_rejects_a_forged_operator_and_self_review(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('eval-verifier-auth','Eval Verifier Auth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'candidate-a','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("principal");
        let token = "hsmp_eval_verifier_auth";
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'candidate-a',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(hash_principal_token(token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("principal token");
        let review_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_eval_reviews (company_id,candidate,task_label,scorer) VALUES ($1,'candidate-a','task-1','correctness') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("review");
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-eval-verifier-auth"),
            Some(pool.clone()),
        );

        let forged = submit_review(
            State(state.clone()),
            Path((company_id, review_id)),
            headers.clone(),
            Json(SubmitReviewBody {
                status: "agree".to_string(),
                reviewer: Some("operator".to_string()),
                reviewer_verdict: None,
                note: None,
            }),
        )
        .await
        .expect_err("a submitted operator name cannot replace the token principal");
        assert_eq!(forged.0, StatusCode::FORBIDDEN);

        let self_review = submit_review(
            State(state),
            Path((company_id, review_id)),
            headers,
            Json(SubmitReviewBody {
                status: "agree".to_string(),
                reviewer: None,
                reviewer_verdict: None,
                note: None,
            }),
        )
        .await
        .expect_err("the authenticated candidate cannot review its own result");
        assert_eq!(self_review.0, StatusCode::FORBIDDEN);

        let reviewer_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'reviewer-b','reviewer','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("reviewer principal");
        let reviewer_token = "hsmp_eval_reviewer_b";
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'reviewer-b',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(hash_principal_token(reviewer_token))
        .bind(reviewer_id)
        .execute(&pool)
        .await
        .expect("reviewer token");
        let mut reviewer_headers = HeaderMap::new();
        reviewer_headers.insert(PRINCIPAL_TOKEN_HEADER, reviewer_token.parse().unwrap());
        let _ = submit_review(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-eval-verifier-auth-success"),
                Some(pool.clone()),
            )),
            Path((company_id, review_id)),
            reviewer_headers,
            Json(SubmitReviewBody {
                status: "agree".to_string(),
                reviewer: None,
                reviewer_verdict: None,
                note: None,
            }),
        )
        .await
        .expect("distinct authenticated reviewer succeeds");
        let stored: Option<String> =
            sqlx::query_scalar("SELECT reviewer FROM company_eval_reviews WHERE id=$1")
                .bind(review_id)
                .fetch_one(&pool)
                .await
                .expect("stored reviewer");
        assert_eq!(stored.as_deref(), Some("reviewer-b"));
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='eval_pack_review' AND actor='reviewer-b'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("review receipt");
        assert_eq!(receipt_count, 1);
    }

    async fn dataset_hash(pool: &PgPool, company_id: Uuid) -> String {
        sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .expect("dataset hash")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dataset_content_hash_pins_enabled_pack_content(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('dataset-hash-pin','Dataset Hash Pin') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");

        // Deterministic, well-formed, and stable on the empty pack set.
        let empty = dataset_hash(&pool, company_id).await;
        assert_eq!(empty.len(), 64);
        assert!(empty.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(empty, dataset_hash(&pool, company_id).await);

        sqlx::query(
            "INSERT INTO company_eval_packs (company_id,label,persona,prompt,scorer) VALUES ($1,'task-a','ops','Do the task','answer_keywords')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("pack");
        let v1 = dataset_hash(&pool, company_id).await;
        assert_ne!(v1, empty, "adding a pack must change the pin");
        assert_eq!(v1, dataset_hash(&pool, company_id).await);

        // Content edits move the pin; identity/timestamp churn must not.
        sqlx::query(
            "UPDATE company_eval_packs SET prompt='Do the task, carefully' WHERE company_id=$1",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("edit");
        let v2 = dataset_hash(&pool, company_id).await;
        assert_ne!(v2, v1, "a prompt edit must change the pin");
        sqlx::query("UPDATE company_eval_packs SET updated_at=now() WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("touch");
        assert_eq!(
            v2,
            dataset_hash(&pool, company_id).await,
            "timestamps are not content"
        );

        // Disabled packs leave the dataset.
        sqlx::query("UPDATE company_eval_packs SET enabled=false WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("disable");
        assert_eq!(dataset_hash(&pool, company_id).await, empty);

        // The run-writer path stamps the same canonical value, and drift is a
        // ledger query: the pin matches the live hash until content moves.
        sqlx::query("UPDATE company_eval_packs SET enabled=true WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("re-enable");
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_eval_runs
               (company_id,candidate,n_tasks,pass_threshold,passed,summary,dataset_content_hash)
               VALUES ($1,'cand-1',1,0.75,true,'{}'::jsonb,company_eval_dataset_content_hash($1))
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("run insert");
        let (pinned, drifted): (String, bool) = sqlx::query_as(
            r#"SELECT dataset_content_hash,
                      dataset_content_hash IS DISTINCT FROM company_eval_dataset_content_hash(company_id)
               FROM company_eval_runs WHERE id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("readback");
        assert_eq!(pinned, v2);
        assert!(!drifted, "freshly stamped run must not read as drifted");
        sqlx::query(
            "UPDATE company_eval_packs SET prompt='moved after the run' WHERE company_id=$1",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("post-run edit");
        let drifted_now: bool = sqlx::query_scalar(
            r#"SELECT dataset_content_hash IS DISTINCT FROM company_eval_dataset_content_hash(company_id)
               FROM company_eval_runs WHERE id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("drift check");
        assert!(drifted_now, "a post-run pack edit must surface as drift");
    }

    async fn seed_scored_run(
        pool: &PgPool,
        company_id: Uuid,
        candidate: &str,
        score: f64,
        pinned: bool,
    ) {
        sqlx::query(
            r#"INSERT INTO company_eval_runs
               (company_id,candidate,n_tasks,mean_score,pass_threshold,passed,summary,dataset_content_hash)
               VALUES ($1,$2,1,$3,0.75,$4,'{}'::jsonb,
                       CASE WHEN $5 THEN company_eval_dataset_content_hash($1) END)"#,
        )
        .bind(company_id)
        .bind(candidate)
        .bind(score)
        .bind(score >= 0.75)
        .bind(pinned)
        .execute(pool)
        .await
        .expect("seed run");
    }

    async fn firing_count(pool: &PgPool, company_id: Uuid) -> i32 {
        sqlx::query_scalar("SELECT eval_company_kill_criteria($1)")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .expect("kill criteria eval")
    }

    /// Kill criteria were pre-registered, evaluated by one shell script that
    /// printed a warning, and read by no gate. An absolute standard nothing
    /// consults is a dashboard field, not a standard.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_firing_criterion_is_surfaced_to_the_gates_and_to_the_tick(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('kc-enforced','KC Enforced') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");
        sqlx::query(
            r#"INSERT INTO company_eval_kill_criteria
               (company_id,label,metric,comparator,threshold,window_n)
               VALUES ($1,'mean-score-collapse','mean_score','lt',0.5,2)"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("criterion");

        // Not yet breaching: an empty window cannot fire.
        let mut tx = pool.begin().await.expect("tx");
        assert!(evaluate_and_list_firing_tx(&mut tx, company_id)
            .await
            .expect("firing")
            .is_empty());
        tx.commit().await.expect("commit");

        seed_scored_run(&pool, company_id, "cand", 0.2, true).await;
        seed_scored_run(&pool, company_id, "cand", 0.3, true).await;

        let mut tx = pool.begin().await.expect("tx");
        let firing = evaluate_and_list_firing_tx(&mut tx, company_id)
            .await
            .expect("firing");
        tx.commit().await.expect("commit");
        assert_eq!(
            firing,
            vec!["mean-score-collapse".to_string()],
            "the gate must be able to name the breached criterion"
        );

        // And the tick reaches it without anyone posting to an endpoint.
        let (evaluated, with_firing) = kill_criteria_tick(&pool).await.expect("tick");
        assert!(evaluated >= 1);
        assert!(with_firing >= 1, "the tick must see the breach");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn kill_criteria_windows_are_scoped_to_the_current_dataset(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('kc-dataset-scope','KC Dataset Scope') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");
        sqlx::query(
            r#"INSERT INTO company_eval_kill_criteria
               (company_id,label,metric,comparator,threshold,window_n)
               VALUES ($1,'mean-score-collapse','mean_score','lt',0.5,2)"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("criterion");

        // Two breaching runs on the current dataset → fires.
        seed_scored_run(&pool, company_id, "cand", 0.2, true).await;
        seed_scored_run(&pool, company_id, "cand", 0.3, true).await;
        assert_eq!(
            firing_count(&pool, company_id).await,
            1,
            "full breaching window must fire"
        );

        // Editing the pack set moves the dataset hash: old breaches are not
        // evidence about the new dataset — the window starves and un-fires.
        sqlx::query(
            "INSERT INTO company_eval_packs (company_id,label,persona,prompt,scorer) VALUES ($1,'task-a','ops','Do the task','answer_keywords')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("pack edit");
        assert_eq!(
            firing_count(&pool, company_id).await,
            0,
            "dataset change must reset the window"
        );

        // A legacy (NULL-pin) run plus one fresh run is still only half a
        // window — legacy rows never match an instrument.
        seed_scored_run(&pool, company_id, "cand", 0.1, false).await;
        seed_scored_run(&pool, company_id, "cand", 0.2, true).await;
        assert_eq!(
            firing_count(&pool, company_id).await,
            0,
            "legacy rows must not fill the window"
        );

        // A second fresh breaching run completes the window → fires again.
        seed_scored_run(&pool, company_id, "cand", 0.3, true).await;
        assert_eq!(
            firing_count(&pool, company_id).await,
            1,
            "fresh full window must fire"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn promotion_gate_rejects_cross_dataset_comparisons(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('promo-dataset-scope','Promo Dataset Scope') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");

        // Baseline measured on the original pack set…
        seed_scored_run(&pool, company_id, "iter-base", 0.80, true).await;
        // …then the pack set changes, and the candidate is measured on the new one.
        sqlx::query(
            "INSERT INTO company_eval_packs (company_id,label,persona,prompt,scorer) VALUES ($1,'task-a','ops','Do the task','answer_keywords')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("pack edit");
        seed_scored_run(&pool, company_id, "iter-cand", 0.95, true).await;

        let gate = |cand: &'static str, base: &'static str| {
            let pool = pool.clone();
            async move {
                let id: Uuid = sqlx::query_scalar("SELECT eval_company_promotion_gate($1,$2,$3)")
                    .bind(company_id)
                    .bind(cand)
                    .bind(base)
                    .fetch_one(&pool)
                    .await
                    .expect("gate");
                sqlx::query_as::<_, (String, SqlxJson<Value>)>(
                    "SELECT decision, gate_reasons FROM company_eval_promotions WHERE id=$1",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .expect("decision")
            }
        };

        // Different dataset pins → hard reject, even though the candidate
        // scores higher (a cross-instrument comparison is meaningless).
        let (decision, reasons) = gate("iter-cand", "iter-base").await;
        assert_eq!(decision, "reject");
        assert_eq!(reasons.0["cross_dataset"], json!(true));
        assert_eq!(reasons.0["cross_scorer_version"], json!(false));

        // Re-measure the baseline on the current pack set: same instrument,
        // no regression → the gate moves past validity to the review holds.
        seed_scored_run(&pool, company_id, "iter-base", 0.85, true).await;
        let (decision, reasons) = gate("iter-cand", "iter-base").await;
        assert_ne!(
            decision, "reject",
            "same-dataset comparison must not reject"
        );
        assert_eq!(reasons.0["cross_dataset"], json!(false));
    }
}

// ── Preload recorded fixtures into the eval cache ────────────────────────────

/// `POST /api/company/companies/:company_id/eval-pack/preload-fixtures`
///
/// Pulls every enabled pack's `recorded_fixtures` JSONB column and writes the
/// records into the on-disk eval cache (rooted at `HSM_EVAL_CACHE_DIR`).
/// Idempotent: existing entries on disk are left alone.
///
/// Returns: per-pack record counts + total records loaded + cache root path.
///
/// Fails with `503` and a helpful hint if `HSM_EVAL_CACHE_DIR` is unset —
/// the cache is opt-in, so we don't silently no-op when the caller asked for
/// a preload.
async fn preload_fixtures(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let Some(cache) = crate::llm::EvalCache::from_env() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "eval cache disabled — set HSM_EVAL_CACHE_DIR to enable preload",
                "hint": "export HSM_EVAL_CACHE_DIR=/path/to/cache && restart hsm_console",
            })),
        ));
    };

    #[derive(FromRow)]
    struct PackFixtureRow {
        label: String,
        recorded_fixtures: SqlxJson<Value>,
    }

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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let rows: Vec<PackFixtureRow> = sqlx::query_as::<_, PackFixtureRow>(
        r#"SELECT label, recorded_fixtures
           FROM company_eval_packs
           WHERE company_id = $1 AND enabled = true"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let mut per_pack = serde_json::Map::new();
    let mut total_loaded: usize = 0;
    let mut total_skipped: usize = 0;
    let mut total_invalid: usize = 0;

    for row in &rows {
        // The column is a JSON array; treat anything else as an empty list.
        let array = match &row.recorded_fixtures.0 {
            Value::Array(a) => a.clone(),
            _ => Vec::new(),
        };

        let mut records = Vec::with_capacity(array.len());
        let mut invalid_here = 0usize;
        for entry in array {
            match serde_json::from_value::<crate::llm::CacheRecord>(entry) {
                Ok(rec) => records.push(rec),
                Err(_) => invalid_here += 1,
            }
        }

        let loaded = cache.preload(&records).await.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string(), "pack": row.label })),
            )
        })?;
        let skipped = records.len().saturating_sub(loaded);

        per_pack.insert(
            row.label.clone(),
            json!({
                "records_in_pack": records.len() + invalid_here,
                "loaded": loaded,
                "skipped_existing": skipped,
                "invalid": invalid_here,
            }),
        );
        total_loaded += loaded;
        total_skipped += skipped;
        total_invalid += invalid_here;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "eval_pack_fixtures_preloaded",
        "company",
        &company_id.to_string(),
        json!({
            "packs_inspected": rows.len(),
            "total_loaded": total_loaded,
            "total_skipped_existing": total_skipped,
            "total_invalid_records": total_invalid,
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
        "ok": true,
        "company_id": company_id,
        "packs_inspected": rows.len(),
        "total_loaded": total_loaded,
        "total_skipped_existing": total_skipped,
        "total_invalid_records": total_invalid,
        "per_pack": per_pack,
        "cache_root": cache.root().to_string_lossy(),
        "cache_stats": cache.stats(),
    })))
}
