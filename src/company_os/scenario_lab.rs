//! Native Company OS Scenario Lab.
//!
//! A scenario run is an operator-readable proof object: prompt, assumptions,
//! sampled company data, simulated agent perspectives, timeline,
//! recommendations, and the task beads created or updated by the run.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{Acquire, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::emit_task_event;
use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, redact_secret_text, redact_text, redact_value,
    resolve_principal_tx, with_governance,
};
use super::{bad_request, db_err, next_task_display_number_tx, no_db, not_found, verify_company};

mod economics;
use economics::{EconomicsAnalysis, WorkflowEconomicsScenarioSpec};
mod economics_conversation;

const MAX_PROMPT_CHARS: usize = 8_000;
const MAX_TITLE_CHARS: usize = 120;
const SCENARIO_GOVERNANCE_SCOPE: &str = "company_os:scenario";

async fn scenario_governance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    // Authority lock first, matching the central guard's order, so the serialization the guard
    // used to hold across these handlers now lives in the transaction that mutates.
    super::http_api::lock_mutation_authority_tx(
        tx,
        company_id,
        super::work_package_governance::SCOPE_SCENARIO,
    )
    .await?;
    let (actor, auth) =
        resolve_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    if auth.is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"error":"authenticated principal token required for Scenario Lab mutations"}),
            ),
        ));
    }
    let governance = governance_context_tx(
        tx,
        company_id,
        &actor,
        SCENARIO_GOVERNANCE_SCOPE,
        auth.as_ref(),
    )
    .await
    .map_err(|e| db_err("scenario_lab.governance", e))?;
    let unscoped = governance["delegation"]["mode"] == "unscoped_bearer";
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(|e| db_err("scenario_lab.delegation_policy", e))?
        && unscoped
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"delegation required for company_os:scenario"})),
        ));
    }
    Ok((actor, governance))
}

async fn write_scenario_receipt(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    scenario_id: Uuid,
    payload: Value,
    governance: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,'company_scenario',$4,$5,'info','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(scenario_id.to_string())
    .bind(SqlxJson(with_governance(
        redact_value(&payload),
        governance,
    )))
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.receipt", e))?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct ScenarioRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    scenario_type: Option<String>,
    #[serde(default)]
    source_task_id: Option<Uuid>,
    #[serde(default)]
    assumptions: Option<Value>,
    #[serde(default)]
    data_inputs: Option<Value>,
    #[serde(default)]
    created_by: Option<String>,
    #[serde(default)]
    create_tasks: Option<bool>,
    #[serde(default)]
    workflow_economics: Option<WorkflowEconomicsScenarioSpec>,
    /// Server-issued nonce from a previously resolved economics draft.
    /// Required whenever this request supplies a workflow_economics
    /// specification; validated and consumed against the exact spec digest.
    #[serde(default)]
    confirmation_nonce: Option<String>,
}

#[derive(Clone, Debug)]
struct ScenarioInput {
    title: String,
    prompt: String,
    scenario_type: String,
    source_task_id: Option<Uuid>,
    assumptions: Value,
    data_inputs: Value,
    created_by: String,
    create_tasks: bool,
    workflow_economics: Option<WorkflowEconomicsScenarioSpec>,
}

#[derive(Clone, Debug)]
struct TaskDraft {
    title: String,
    specification: String,
    owner_persona: String,
    priority: i32,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/scenarios/:company_id",
            get(list_scenarios).post(create_scenario),
        )
        .route(
            "/api/company/scenarios/:company_id/run",
            post(run_new_scenario),
        )
        .route(
            "/api/company/scenarios/:company_id/economics/resolve",
            post(economics_conversation::resolve_economics_draft),
        )
        .route(
            "/api/company/scenarios/:company_id/:scenario_id",
            get(get_scenario),
        )
        .route(
            "/api/company/scenarios/:company_id/:scenario_id/run",
            post(run_existing_scenario),
        )
        .route(
            "/api/company/companies/:company_id/scenarios",
            get(list_scenarios).post(create_scenario),
        )
        .route(
            "/api/company/companies/:company_id/scenarios/run",
            post(run_new_scenario),
        )
        .route(
            "/api/company/companies/:company_id/scenarios/economics/resolve",
            post(economics_conversation::resolve_economics_draft),
        )
        .route(
            "/api/company/companies/:company_id/scenarios/:scenario_id",
            get(get_scenario),
        )
        .route(
            "/api/company/companies/:company_id/scenarios/:scenario_id/run",
            post(run_existing_scenario),
        )
}

async fn list_scenarios(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let scenarios = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(s) ORDER BY s.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT
                s.*,
                COALESCE((
                    SELECT jsonb_agg(to_jsonb(r) ORDER BY r.created_at DESC)
                    FROM (
                        SELECT id, status, method, confidence, task_id, created_at, finished_at
                        FROM company_scenario_runs
                        WHERE scenario_id = s.id
                        ORDER BY created_at DESC
                        LIMIT 3
                    ) r
                ), '[]'::jsonb) AS recent_runs,
                (
                    SELECT to_jsonb(rep)
                    FROM (
                        SELECT id, title, summary, created_at
                        FROM company_scenario_reports
                        WHERE scenario_id = s.id
                        ORDER BY created_at DESC
                        LIMIT 1
                    ) rep
                ) AS latest_report
            FROM company_scenarios s
            WHERE s.company_id = $1
            ORDER BY s.updated_at DESC
            LIMIT 60
        ) s
        "#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("scenario_lab.list_scenarios", e))?
    .0;

    Ok(Json(json!({ "scenarios": scenarios })))
}

async fn create_scenario(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ScenarioRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claimed = body.created_by.clone().unwrap_or_else(|| "operator".into());
    let input = normalize_input(body, None, None, None, None, None)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("scenario_lab.create.begin", e))?;
    let (actor, governance) =
        scenario_governance_tx(&mut tx, company_id, &headers, &claimed).await?;
    let economics_spec = economics_spec_json(&input.workflow_economics)?;

    let scenario = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        WITH inserted AS (
            INSERT INTO company_scenarios
                (company_id, title, prompt, scenario_type, status, assumptions, data_inputs,
                 created_by, workflow_economics_spec)
            VALUES ($1,$2,$3,$4,'ready',$5,$6,$7,$8)
            RETURNING *
        )
        SELECT to_jsonb(inserted) FROM inserted
        "#,
    )
    .bind(company_id)
    .bind(&input.title)
    .bind(&input.prompt)
    .bind(&input.scenario_type)
    .bind(SqlxJson(input.assumptions))
    .bind(SqlxJson(input.data_inputs))
    .bind(&input.created_by)
    .bind(economics_spec.map(SqlxJson))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("scenario_lab.create_scenario", e))?
    .0;
    let scenario_id = scenario
        .get("id")
        .and_then(Value::as_str)
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(|| db_err("scenario_lab.create.id", "inserted scenario missing id"))?;
    write_scenario_receipt(
        &mut tx,
        company_id,
        &actor,
        "scenario_created",
        scenario_id,
        json!({"scenario":&scenario}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("scenario_lab.create.commit", e))?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "scenario": scenario, "governance": governance })),
    ))
}

async fn get_scenario(
    State(st): State<ConsoleState>,
    Path((company_id, scenario_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let bundle = fetch_scenario_bundle(pool, company_id, scenario_id).await?;
    Ok(Json(bundle))
}

async fn run_new_scenario(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ScenarioRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claimed = body.created_by.clone().unwrap_or_else(|| "operator".into());
    let confirmation_nonce = body.confirmation_nonce.clone();
    let input = normalize_input(body, None, None, None, None, None)?;

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("scenario_lab.run_new.begin", e))?;
    let (actor, governance) =
        scenario_governance_tx(&mut tx, company_id, &headers, &claimed).await?;
    let economics_spec = economics_spec_json(&input.workflow_economics)?;
    let scenario_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO company_scenarios
            (company_id, title, prompt, scenario_type, status, assumptions, data_inputs,
             created_by, workflow_economics_spec)
        VALUES ($1,$2,$3,$4,'running',$5,$6,$7,$8)
        RETURNING id
        "#,
    )
    .bind(company_id)
    .bind(&input.title)
    .bind(&input.prompt)
    .bind(&input.scenario_type)
    .bind(SqlxJson(input.assumptions.clone()))
    .bind(SqlxJson(input.data_inputs.clone()))
    .bind(&input.created_by)
    .bind(economics_spec.map(SqlxJson))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("scenario_lab.run_new.insert_scenario", e))?;

    // Review M-5: a request-supplied economics specification runs only by
    // consuming a server-issued nonce from a previously resolved draft; a
    // model-settable boolean can never confirm the run.
    let economics_confirmation = match &input.workflow_economics {
        Some(specification) => Some(
            economics_conversation::consume_confirmation_nonce_tx(
                &mut tx,
                company_id,
                input.source_task_id,
                confirmation_nonce.as_deref(),
                scenario_id,
                specification,
            )
            .await?,
        ),
        None => None,
    };
    let response =
        materialize_run(&mut tx, company_id, scenario_id, input, &actor, &governance).await?;
    write_scenario_receipt(
        &mut tx,
        company_id,
        &actor,
        "scenario_run_created",
        scenario_id,
        json!({
            "run_id":response["run"]["id"],
            "tasks_created":response["tasks_created"],
            "economics_confirmation":economics_confirmation
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("scenario_lab.run_new.commit", e))?;
    emit_task_events_for_run(pool, company_id, &response).await;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn run_existing_scenario(
    State(st): State<ConsoleState>,
    Path((company_id, scenario_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ScenarioRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let claimed = body.created_by.clone().unwrap_or_else(|| "operator".into());
    let confirmation_nonce = body.confirmation_nonce.clone();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("scenario_lab.run_existing.begin", e))?;
    let (actor, governance) =
        scenario_governance_tx(&mut tx, company_id, &headers, &claimed).await?;
    let defaults = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            SqlxJson<Value>,
            SqlxJson<Value>,
            Option<SqlxJson<Value>>,
        ),
    >(
        r#"
        SELECT title, prompt, scenario_type, assumptions, data_inputs, workflow_economics_spec
        FROM company_scenarios
        WHERE company_id = $1 AND id = $2
        FOR UPDATE
        "#,
    )
    .bind(company_id)
    .bind(scenario_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("scenario_lab.run_existing.fetch_scenario", e))?;
    let Some((title, prompt, scenario_type, assumptions, data_inputs, economics_spec)) = defaults
    else {
        return Err(not_found("scenario not found"));
    };
    let input = normalize_input(
        body,
        Some(title),
        Some(prompt),
        Some(scenario_type),
        Some((assumptions.0, data_inputs.0)),
        economics_spec.map(|value| value.0),
    )?;
    // Confirmation authorizes one report-producing run, not merely creation
    // of a saved scenario. Every economics rerun therefore consumes its own
    // freshly resolved nonce, including legacy saved scenarios.
    let economics_confirmation = match &input.workflow_economics {
        Some(specification) => Some(
            economics_conversation::consume_confirmation_nonce_tx(
                &mut tx,
                company_id,
                input.source_task_id,
                confirmation_nonce.as_deref(),
                scenario_id,
                specification,
            )
            .await?,
        ),
        None => None,
    };

    sqlx::query(
        "UPDATE company_scenarios SET status = 'running', updated_at = now() WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(scenario_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("scenario_lab.run_existing.mark_running", e))?;

    let response =
        materialize_run(&mut tx, company_id, scenario_id, input, &actor, &governance).await?;
    write_scenario_receipt(
        &mut tx,
        company_id,
        &actor,
        "scenario_rerun_created",
        scenario_id,
        json!({
            "run_id":response["run"]["id"],
            "tasks_created":response["tasks_created"],
            "economics_confirmation":economics_confirmation
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("scenario_lab.run_existing.commit", e))?;
    emit_task_events_for_run(pool, company_id, &response).await;
    Ok(Json(response))
}

async fn materialize_run(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scenario_id: Uuid,
    input: ScenarioInput,
    actor: &str,
    governance: &Value,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let source_task = fetch_source_task(tx, company_id, input.source_task_id).await?;
    let data_used = build_data_used(tx, company_id, &input, source_task.clone()).await?;
    let economics_analysis = if let Some(specification) = &input.workflow_economics {
        Some(
            economics::prepare_analysis_tx(
                tx,
                company_id,
                &scenario_id.to_string(),
                specification,
                Utc::now(),
            )
            .await?,
        )
    } else {
        None
    };
    let method = economics_analysis
        .as_ref()
        .map(|analysis| analysis.method.as_str())
        .unwrap_or("company_os_native");
    let simulated_agents = if economics_analysis.is_some() {
        json!([])
    } else {
        Value::Array(simulated_agents_for(&input.prompt, &input.scenario_type))
    };
    let recommendations = economics_analysis
        .as_ref()
        .map(EconomicsAnalysis::recommendations)
        .unwrap_or_else(|| Value::Array(recommendations_for(&input.prompt, &input.scenario_type)));
    // Legacy Scenario Lab confidence is not statistical and does not score an
    // economics calculation. Typed economics consumers use completeness.
    let confidence = if economics_analysis.is_some() {
        0.0
    } else {
        confidence_for(&input, &data_used)
    };

    let run_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO company_scenario_runs
            (company_id, scenario_id, status, method, prompt, assumptions, data_used,
             simulated_agents, recommendations, confidence, started_at)
        VALUES ($1,$2,'running',$3,$4,$5,$6,$7,$8,$9,now())
        RETURNING id
        "#,
    )
    .bind(company_id)
    .bind(scenario_id)
    .bind(method)
    .bind(&input.prompt)
    .bind(SqlxJson(input.assumptions.clone()))
    .bind(SqlxJson(data_used.clone()))
    .bind(SqlxJson(simulated_agents.clone()))
    .bind(SqlxJson(recommendations.clone()))
    .bind(confidence)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.materialize_run.insert_run", e))?;

    let capability_refs = scenario_capability_refs(scenario_id, run_id, &input.scenario_type);
    let ledger_task_id = if let Some(task_id) = input.source_task_id {
        append_scenario_note_to_task(
            tx,
            company_id,
            task_id,
            scenario_id,
            run_id,
            &input.title,
            &capability_refs,
        )
        .await?;
        task_id
    } else {
        insert_task(
            tx,
            company_id,
            TaskDraft {
                title: format!("Scenario: {}", input.title),
                specification: scenario_task_spec(&input, &recommendations),
                owner_persona: "operator".to_string(),
                priority: 2,
            },
            capability_refs.clone(),
        )
        .await?
    };

    let mut tasks_created = Vec::new();
    if input.source_task_id.is_none() {
        tasks_created.push(task_summary_value(tx, company_id, ledger_task_id).await?);
    }
    if input.create_tasks {
        for draft in recommendation_task_drafts(&input, &recommendations)
            .into_iter()
            .take(3)
        {
            let task_id = insert_task(tx, company_id, draft, capability_refs.clone()).await?;
            tasks_created.push(task_summary_value(tx, company_id, task_id).await?);
        }
    }

    let timeline = economics_analysis
        .as_ref()
        .map(|analysis| analysis.timeline(&input.prompt, input.source_task_id, tasks_created.len()))
        .unwrap_or_else(|| {
            Value::Array(timeline_for(
                &input.prompt,
                input.source_task_id,
                tasks_created.len(),
                confidence,
            ))
        });
    insert_scenario_events(
        tx,
        company_id,
        scenario_id,
        run_id,
        ledger_task_id,
        &timeline,
        &input.created_by,
    )
    .await?;

    let proof = if let Some(analysis) = &economics_analysis {
        let mut proof = analysis.proof(
            data_used.clone(),
            Value::Array(tasks_created.clone()),
            ledger_task_id,
        );
        proof["timeline"] = timeline.clone();
        proof["simulated_agents"] = simulated_agents.clone();
        proof
    } else {
        json!({
            "assumptions": input.assumptions,
            "data_used": data_used,
            "simulated_agents": simulated_agents,
            "timeline": timeline,
            "recommendations": recommendations,
            "tasks_created": tasks_created,
            "ledger_task_id": ledger_task_id,
            "method": "company_os_native",
            "external_adapter": null,
            "adapter_note": "MiroFish-style simulation can be added as a sandboxed adapter; this run used native Company OS logic only."
        })
    };
    let receipt = economics_analysis
        .as_ref()
        .map(|analysis| analysis.receipt(scenario_id, run_id, ledger_task_id))
        .unwrap_or_else(|| {
            json!({
                "kind": "company_scenario_run",
                "scenario_id": scenario_id,
                "run_id": run_id,
                "task_id": ledger_task_id,
                "created_tasks": tasks_created.len(),
                "confidence": confidence
            })
        });
    let summary = economics_analysis
        .as_ref()
        .map(EconomicsAnalysis::summary)
        .unwrap_or_else(|| scenario_summary(&input, &recommendations, confidence));
    let markdown = economics_analysis
        .as_ref()
        .map(|analysis| analysis.markdown(&input.title))
        .unwrap_or_else(|| {
            report_markdown(
                &input,
                &proof["data_used"],
                &proof["simulated_agents"],
                &proof["recommendations"],
                &proof["tasks_created"],
                &summary,
            )
        });

    let report_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO company_scenario_reports
            (company_id, scenario_id, run_id, task_id, title, summary, markdown,
             assumptions, data_used, recommendations, tasks_created, proof)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
        RETURNING id
        "#,
    )
    .bind(company_id)
    .bind(scenario_id)
    .bind(run_id)
    .bind(ledger_task_id)
    .bind(format!("Scenario report: {}", input.title))
    .bind(&summary)
    .bind(&markdown)
    .bind(SqlxJson(proof["assumptions"].clone()))
    .bind(SqlxJson(proof["data_used"].clone()))
    .bind(SqlxJson(proof["recommendations"].clone()))
    .bind(SqlxJson(proof["tasks_created"].clone()))
    .bind(SqlxJson(proof.clone()))
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.materialize_run.insert_report", e))?;

    if let Some(analysis) = &economics_analysis {
        economics::persist_analysis_tx(tx, company_id, scenario_id, run_id, analysis).await?;
    }

    let final_status = economics_analysis
        .as_ref()
        .map(|analysis| analysis.status.as_str())
        .unwrap_or("completed");

    sqlx::query(
        r#"
        UPDATE company_scenario_runs
        SET status = $3,
            task_id = $4,
            timeline = $5,
            receipt = $6,
            finished_at = now()
        WHERE company_id = $1 AND id = $2
        "#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(final_status)
    .bind(ledger_task_id)
    .bind(SqlxJson(proof["timeline"].clone()))
    .bind(SqlxJson(receipt))
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.materialize_run.update_run", e))?;

    sqlx::query(
        r#"
        UPDATE company_scenarios
        SET status = $3, task_id = $4, updated_at = now()
        WHERE company_id = $1 AND id = $2
        "#,
    )
    .bind(company_id)
    .bind(scenario_id)
    .bind(final_status)
    .bind(ledger_task_id)
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.materialize_run.update_scenario", e))?;

    let governance_action = match final_status {
        "needs_input" => "scenario_lab_run_needs_input",
        "refused" => "scenario_lab_run_refused",
        _ => "scenario_lab_run_completed",
    };
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1,$2,$3,'scenario_run',$4,$5,'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(governance_action)
    .bind(run_id.to_string())
    .bind(SqlxJson(with_governance(
        json!({
            "scenario_id": scenario_id,
            "report_id": report_id,
            "task_id": ledger_task_id,
            "tasks_created": proof["tasks_created"],
            "confidence": confidence,
            "method": method,
            "formula_version": economics_analysis.as_ref().map(|analysis| &analysis.formula_version),
            "report_digest": economics_analysis.as_ref().map(|analysis| &analysis.report_digest),
            "can_approve": false,
            "can_dispatch": false
        }),
        governance,
    )))
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.materialize_run.governance", e))?;

    let scenario = fetch_json_tx(
        tx,
        "SELECT to_jsonb(s) FROM company_scenarios s WHERE company_id = $1 AND id = $2",
        company_id,
        scenario_id,
        "scenario_lab.materialize_run.fetch_scenario",
    )
    .await?;
    let run = fetch_json_tx(
        tx,
        r#"SELECT to_jsonb(r) || jsonb_build_object(
               'workflow_economics',(
                   SELECT to_jsonb(e) FROM company_scenario_workflow_economics_runs e
                    WHERE e.company_id=r.company_id AND e.scenario_run_id=r.id
               ))
           FROM company_scenario_runs r WHERE company_id = $1 AND id = $2"#,
        company_id,
        run_id,
        "scenario_lab.materialize_run.fetch_run",
    )
    .await?;
    let report = fetch_json_tx(
        tx,
        "SELECT to_jsonb(r) FROM company_scenario_reports r WHERE company_id = $1 AND id = $2",
        company_id,
        report_id,
        "scenario_lab.materialize_run.fetch_report",
    )
    .await?;
    let events = fetch_events_tx(tx, company_id, run_id).await?;

    Ok(json!({
        "scenario": scenario,
        "run": run,
        "report": report,
        "events": events,
        "tasks_created": proof["tasks_created"],
        "proof": proof
    }))
}

async fn fetch_scenario_bundle(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    scenario_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let bundle = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        SELECT jsonb_build_object(
            'scenario', to_jsonb(s),
            'runs', COALESCE((
                SELECT jsonb_agg(
                    to_jsonb(r) || jsonb_build_object(
                        'workflow_economics',(
                            SELECT to_jsonb(e)
                            FROM company_scenario_workflow_economics_runs e
                            WHERE e.company_id=r.company_id AND e.scenario_run_id=r.id
                        )
                    ) ORDER BY r.created_at DESC)
                FROM company_scenario_runs r
                WHERE r.scenario_id = s.id
            ), '[]'::jsonb),
            'reports', COALESCE((
                SELECT jsonb_agg(to_jsonb(rep) ORDER BY rep.created_at DESC)
                FROM company_scenario_reports rep
                WHERE rep.scenario_id = s.id
            ), '[]'::jsonb),
            'events', COALESCE((
                SELECT jsonb_agg(to_jsonb(e) ORDER BY e.seq ASC)
                FROM company_scenario_events e
                WHERE e.scenario_id = s.id
            ), '[]'::jsonb)
        )
        FROM company_scenarios s
        WHERE s.company_id = $1 AND s.id = $2
        "#,
    )
    .bind(company_id)
    .bind(scenario_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("scenario_lab.fetch_scenario_bundle", e))?
    .map(|v| v.0);

    bundle.ok_or_else(|| not_found("scenario not found"))
}

async fn fetch_json_tx(
    tx: &mut Transaction<'_, Postgres>,
    sql: &str,
    company_id: Uuid,
    id: Uuid,
    context: &str,
) -> Result<Value, (StatusCode, Json<Value>)> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(sql)
        .bind(company_id)
        .bind(id)
        .fetch_one(&mut **tx)
        .await
        .map(|v| v.0)
        .map_err(|e| db_err(context, e))
}

async fn fetch_events_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(e) ORDER BY e.seq ASC), '[]'::jsonb)
        FROM company_scenario_events e
        WHERE e.company_id = $1 AND e.run_id = $2
        "#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
    .map(|v| v.0)
    .map_err(|e| db_err("scenario_lab.fetch_events", e))
}

async fn fetch_source_task(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_task_id: Option<Uuid>,
) -> Result<Option<Value>, (StatusCode, Json<Value>)> {
    let Some(task_id) = source_task_id else {
        return Ok(None);
    };
    let task = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        SELECT to_jsonb(t)
        FROM (
            SELECT id, display_number, title, state, owner_persona, checked_out_by, priority, created_at
            FROM tasks
            WHERE company_id = $1 AND id = $2
        ) t
        "#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.fetch_source_task", e))?
    .map(|v| v.0);
    task.map(Some)
        .ok_or_else(|| bad_request("source_task_id must reference a task in this company"))
}

async fn build_data_used(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    input: &ScenarioInput,
    source_task: Option<Value>,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let (total, open_like, waiting, blocked) = sqlx::query_as::<_, (i64, i64, i64, i64)>(
        r#"
        SELECT
            COUNT(*)::bigint,
            COUNT(*) FILTER (WHERE state IN ('open','in_progress'))::bigint,
            COUNT(*) FILTER (WHERE state IN ('waiting_admin','waiting_tool','paused'))::bigint,
            COUNT(*) FILTER (WHERE blocked_by_task_id IS NOT NULL)::bigint
        FROM tasks
        WHERE company_id = $1
        "#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.build_data_used.task_summary", e))?;

    let mut items = value_array(input.data_inputs.clone());
    items.push(json!({
        "kind": "task_ledger_summary",
        "source": "tasks",
        "total_tasks": total,
        "open_or_in_progress": open_like,
        "waiting": waiting,
        "blocked": blocked
    }));
    // The canonical-data snapshot is a best-effort enrichment. Run it inside a
    // SAVEPOINT so that if any of its reads fail, the rollback is local and the
    // outer transaction — which still has the scenario run to persist — is not
    // left in an aborted state.
    let snapshot = {
        let mut sp = (&mut *tx)
            .begin()
            .await
            .map_err(|e| db_err("scenario_lab.build_data_used.snapshot_savepoint", e))?;
        match super::business_data::scenario_data_snapshot(&mut sp, company_id).await {
            Ok(snapshot) => {
                sp.commit()
                    .await
                    .map_err(|e| db_err("scenario_lab.build_data_used.snapshot_commit", e))?;
                snapshot
            }
            Err(err) => {
                // The read failure is best-effort and recorded below, but a
                // failed ROLLBACK TO SAVEPOINT leaves `tx` aborted; surface
                // that distinctly instead of letting it resurface later as an
                // unrelated Postgres error on the outer transaction.
                sp.rollback().await.map_err(|rollback_err| {
                    db_err(
                        "scenario_lab.build_data_used.snapshot_rollback",
                        rollback_err,
                    )
                })?;
                json!({
                    "kind": "canonical_business_data_unavailable",
                    "source": "company_intelligence_data_layer",
                    "error": err.to_string(),
                    "note": "Scenario completed without canonical CRM/ERP/finance/order/inventory/support signals."
                })
            }
        }
    };
    items.push(snapshot);
    if let Some(task) = source_task {
        items.push(json!({
            "kind": "source_task",
            "source": "tasks",
            "task": task
        }));
    }
    items.push(json!({
        "kind": "operator_prompt",
        "source": "agentchat_or_workspace",
        "prompt_preview": truncate(&input.prompt, 240)
    }));
    Ok(Value::Array(items))
}

async fn insert_task(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    draft: TaskDraft,
    capability_refs: Value,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let display_number = next_task_display_number_tx(tx, company_id)
        .await
        .map_err(|e| db_err("scenario_lab.insert_task.display_number", e))?;
    sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO tasks
            (company_id, title, specification, capability_refs, state, owner_persona, priority, display_number)
        VALUES ($1,$2,$3,$4,'open',$5,$6,$7)
        RETURNING id
        "#,
    )
    .bind(company_id)
    .bind(draft.title)
    .bind(draft.specification)
    .bind(SqlxJson(capability_refs))
    .bind(draft.owner_persona)
    .bind(draft.priority)
    .bind(display_number)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.insert_task", e))
}

async fn append_scenario_note_to_task(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    scenario_id: Uuid,
    run_id: Uuid,
    title: &str,
    capability_refs: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    let note = json!([{
        "actor": "scenario_lab",
        "text": format!("Scenario run attached: {title}"),
        "at": Utc::now().to_rfc3339(),
        "scenario_id": scenario_id,
        "scenario_run_id": run_id
    }]);
    sqlx::query(
        r#"
        UPDATE tasks
        SET context_notes = COALESCE(context_notes, '[]'::jsonb) || $3,
            capability_refs = COALESCE(capability_refs, '[]'::jsonb) || $4,
            updated_at = now()
        WHERE company_id = $1 AND id = $2
        "#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(SqlxJson(note))
    .bind(SqlxJson(capability_refs.clone()))
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("scenario_lab.append_task_note", e))?;
    Ok(())
}

async fn task_summary_value(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        SELECT to_jsonb(t)
        FROM (
            SELECT id, display_number, title, state, owner_persona, priority, created_at
            FROM tasks
            WHERE company_id = $1 AND id = $2
        ) t
        "#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
    .map(|v| v.0)
    .map_err(|e| db_err("scenario_lab.task_summary_value", e))
}

async fn insert_scenario_events(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scenario_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    timeline: &Value,
    actor: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    for (idx, item) in value_array(timeline.clone()).into_iter().enumerate() {
        let event_type = item
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("scenario_step")
            .to_string();
        sqlx::query(
            r#"
            INSERT INTO company_scenario_events
                (company_id, scenario_id, run_id, task_id, seq, event_type, actor, payload)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
            "#,
        )
        .bind(company_id)
        .bind(scenario_id)
        .bind(run_id)
        .bind(task_id)
        .bind((idx + 1) as i32)
        .bind(event_type)
        .bind(actor)
        .bind(SqlxJson(item))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("scenario_lab.insert_event", e))?;
    }
    Ok(())
}

async fn emit_task_events_for_run(pool: &sqlx::PgPool, company_id: Uuid, response: &Value) {
    let run_id = response
        .get("run")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Some(task_id) = response
        .get("proof")
        .and_then(|v| v.get("ledger_task_id"))
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        emit_task_event(
            pool,
            task_id,
            company_id,
            "scenario_lab_run_completed",
            "scenario_lab",
            json!({
                "run_id": run_id,
                "report": response.get("report"),
                "tasks_created": response.get("tasks_created")
            }),
        )
        .await;
    }
}

fn normalize_input(
    body: ScenarioRequest,
    default_title: Option<String>,
    default_prompt: Option<String>,
    default_type: Option<String>,
    default_arrays: Option<(Value, Value)>,
    default_economics: Option<Value>,
) -> Result<ScenarioInput, (StatusCode, Json<Value>)> {
    let prompt = clean_optional(body.prompt)
        .or(default_prompt)
        .ok_or_else(|| bad_request("prompt required"))?;
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(bad_request("prompt too long"));
    }
    // Scrub the source before *any* title/type/assumption derivation so a
    // credential cannot leak into a derived field even if that field is later
    // persisted independently of the prompt.
    let prompt = redact_secret_text(&prompt);
    let title = clean_optional(body.title)
        .map(|title| redact_secret_text(&title))
        .or(default_title)
        .unwrap_or_else(|| derive_title(&prompt));
    let scenario_type = normalize_scenario_type(body.scenario_type.or(default_type), &prompt)?;
    let (default_assumptions, default_data_inputs) =
        default_arrays.unwrap_or_else(|| (json!([]), json!([])));
    let assumptions = merge_assumptions(
        body.assumptions.unwrap_or(default_assumptions),
        extract_assumptions(&prompt),
    );
    let data_inputs = Value::Array(value_array(body.data_inputs.unwrap_or(default_data_inputs)));
    let default_economics = default_economics
        .map(serde_json::from_value::<WorkflowEconomicsScenarioSpec>)
        .transpose()
        .map_err(|_| bad_request("stored workflow_economics specification is invalid"))?;
    if let (Some(supplied), Some(stored)) = (&body.workflow_economics, &default_economics) {
        if supplied != stored {
            return Err(bad_request(
                "saved workflow_economics specifications are immutable; create a new scenario to change inputs",
            ));
        }
    }
    let workflow_economics = default_economics.or(body.workflow_economics);
    if scenario_type == economics::METHOD && workflow_economics.is_none() {
        return Err(bad_request(
            "workflow_economics scenario_type requires workflow_economics specification",
        ));
    }
    if scenario_type != economics::METHOD && workflow_economics.is_some() {
        return Err(bad_request(
            "workflow_economics specification requires workflow_economics scenario_type",
        ));
    }
    let created_by = clean_optional(body.created_by).unwrap_or_else(|| "operator".to_string());
    // Redact caller-supplied content at this single normalization sink, before
    // it is persisted or materialized into run events. Free-text and structured
    // fields get the entropy-strength pass; `created_by` is an identity, so it
    // uses the gentler prefix-only redactor that preserves legitimate names.
    Ok(ScenarioInput {
        title: truncate(&redact_secret_text(&title), MAX_TITLE_CHARS),
        prompt,
        scenario_type,
        source_task_id: body.source_task_id,
        assumptions: redact_value(&assumptions),
        data_inputs: redact_value(&data_inputs),
        created_by: redact_text(&created_by),
        create_tasks: body.create_tasks.unwrap_or(true),
        workflow_economics,
    })
}

fn economics_spec_json(
    specification: &Option<WorkflowEconomicsScenarioSpec>,
) -> Result<Option<Value>, (StatusCode, Json<Value>)> {
    specification
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| db_err("scenario_lab.economics.serialize", error))
}

fn clean_optional(input: Option<String>) -> Option<String> {
    input
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn normalize_scenario_type(
    raw: Option<String>,
    prompt: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    let inferred = infer_scenario_type(prompt);
    let value = raw
        .map(|s| s.trim().to_ascii_lowercase().replace('-', "_"))
        .filter(|s| !s.is_empty())
        .unwrap_or(inferred);
    match value.as_str() {
        "what_if" | "forecast" | "risk" | "capacity" | "demand" | "decision"
        | "workflow_economics" => Ok(value),
        _ => Err(bad_request(
            "scenario_type must be what_if|forecast|risk|capacity|demand|decision|workflow_economics",
        )),
    }
}

fn infer_scenario_type(prompt: &str) -> String {
    let p = prompt.to_ascii_lowercase();
    if p.contains("forecast") || p.contains("predict") {
        "forecast".to_string()
    } else if p.contains("demand") || p.contains("pipeline") {
        "demand".to_string()
    } else if p.contains("capacity") || p.contains("hiring") || p.contains("staff") {
        "capacity".to_string()
    } else if p.contains("risk") || p.contains("security") || p.contains("compliance") {
        "risk".to_string()
    } else if p.contains("decide") || p.contains("decision") || p.contains("choose") {
        "decision".to_string()
    } else {
        "what_if".to_string()
    }
}

fn derive_title(prompt: &str) -> String {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Scenario run");
    truncate(first.trim_end_matches(['.', '?', '!']), MAX_TITLE_CHARS)
}

fn merge_assumptions(raw: Value, inferred: Vec<Value>) -> Value {
    let mut items = value_array(raw);
    items.extend(inferred);
    if items.is_empty() {
        items.push(json!({
            "kind": "operator",
            "text": "This is a rehearsal, not an approved operating decision.",
            "confidence": "medium"
        }));
    }
    Value::Array(items)
}

fn value_array(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

fn extract_assumptions(prompt: &str) -> Vec<Value> {
    let lower = prompt.to_ascii_lowercase();
    let mut out = Vec::new();
    if lower.contains(" if ") || lower.starts_with("if ") || lower.contains("what if") {
        out.push(json!({
            "kind": "conditional",
            "text": "Operator framed this as a conditional what-if scenario.",
            "confidence": "high"
        }));
    }
    if lower.contains("assuming") || lower.contains("assume") {
        out.push(json!({
            "kind": "operator_assumption",
            "text": "Prompt includes an explicit assumption cue; validate it before acting.",
            "confidence": "medium"
        }));
    }
    for token in prompt.split_whitespace().take(180) {
        let cleaned = token.trim_matches(|c: char| ",.;:()[]{}".contains(c));
        if cleaned.contains('%') || cleaned.starts_with('$') {
            out.push(json!({
                "kind": "numeric_input",
                "text": format!("Numeric scenario input detected: {cleaned}"),
                "confidence": "medium"
            }));
        }
    }
    out
}

fn simulated_agents_for(prompt: &str, scenario_type: &str) -> Vec<Value> {
    let p = prompt.to_ascii_lowercase();
    let mut agents = vec![
        json!({
            "agent": "operator",
            "role": "Decision owner",
            "lens": "What decision, approval, or next task should happen?",
            "signal": "Keep the scenario tied to visible work and receipts."
        }),
        json!({
            "agent": "business-analyst",
            "role": "Business analyst",
            "lens": "Revenue, customer impact, operational tradeoffs.",
            "signal": "Separate data-backed claims from assumptions."
        }),
        json!({
            "agent": "policy-reviewer",
            "role": "Policy reviewer",
            "lens": "Approval gates, sensitive actions, compliance risk.",
            "signal": "Human review is required before external action."
        }),
    ];
    if scenario_type == "risk" || p.contains("security") || p.contains("compliance") {
        agents.push(json!({
            "agent": "security-sentinel",
            "role": "Security sentinel",
            "lens": "Abuse, data exposure, rollback paths.",
            "signal": "Prefer reversible tests and sandboxed execution."
        }));
    }
    if p.contains("customer") || p.contains("complaint") || p.contains("support") {
        agents.push(json!({
            "agent": "customer-success",
            "role": "Customer success",
            "lens": "Customer pain, response quality, escalation.",
            "signal": "Draft responses need evidence and approval before sending."
        }));
    }
    if p.contains("price") || p.contains("revenue") || p.contains("cost") || p.contains('$') {
        agents.push(json!({
            "agent": "finance",
            "role": "Finance analyst",
            "lens": "Cost, margin, budget, downside exposure.",
            "signal": "Validate numeric assumptions against source data."
        }));
    }
    agents
}

fn recommendations_for(prompt: &str, scenario_type: &str) -> Vec<Value> {
    let p = prompt.to_ascii_lowercase();
    let mut recs = Vec::new();
    if p.contains("customer") || p.contains("complaint") || p.contains("support") {
        recs.push(json!({
            "title": "Review affected customer segment",
            "owner": "customer-success",
            "priority": 3,
            "why": "Customer-impacting scenarios should be grounded in real complaints, accounts, and response history."
        }));
    }
    if p.contains("price") || p.contains("revenue") || p.contains("cost") || p.contains('$') {
        recs.push(json!({
            "title": "Validate financial assumptions",
            "owner": "business-analyst",
            "priority": 3,
            "why": "Numeric business assumptions need source-backed margin, cost, and budget checks."
        }));
    }
    if scenario_type == "risk" || p.contains("security") || p.contains("compliance") {
        recs.push(json!({
            "title": "Prepare approval and rollback lane",
            "owner": "policy-reviewer",
            "priority": 4,
            "why": "Risk scenarios need a reversible plan and explicit human approval before execution."
        }));
    }
    if scenario_type == "capacity" || p.contains("capacity") || p.contains("hiring") {
        recs.push(json!({
            "title": "Check capacity constraints",
            "owner": "operator",
            "priority": 2,
            "why": "Capacity scenarios should identify bottlenecks, owners, and fallback coverage."
        }));
    }
    recs.push(json!({
        "title": "Validate scenario assumptions",
        "owner": "business-analyst",
        "priority": 2,
        "why": "The run is only as good as the assumptions that were accepted."
    }));
    recs.push(json!({
        "title": "Create operator decision memo",
        "owner": "operator",
        "priority": 1,
        "why": "The final decision should preserve evidence, recommendation, risk, and next steps."
    }));
    recs
}

fn recommendation_task_drafts(input: &ScenarioInput, recommendations: &Value) -> Vec<TaskDraft> {
    value_array(recommendations.clone())
        .into_iter()
        .filter_map(|rec| {
            let title = rec.get("title")?.as_str()?.trim();
            let owner = rec
                .get("owner")
                .and_then(Value::as_str)
                .unwrap_or("operator")
                .to_string();
            let priority = rec.get("priority").and_then(Value::as_i64).unwrap_or(1) as i32;
            let why = rec.get("why").and_then(Value::as_str).unwrap_or("");
            Some(TaskDraft {
                title: format!("Scenario follow-up: {title}"),
                specification: format!(
                    "Scenario: {}\n\nPrompt:\n{}\n\nWhy this task exists:\n{}\n\nExpected receipt:\nEvidence, decision, and next action recorded in the scenario report.",
                    input.title, input.prompt, why
                ),
                owner_persona: owner,
                priority,
            })
        })
        .collect()
}

fn timeline_for(
    prompt: &str,
    source_task_id: Option<Uuid>,
    task_count: usize,
    confidence: f64,
) -> Vec<Value> {
    vec![
        json!({
            "code": "intent_captured",
            "label": "Intent captured",
            "detail": truncate(prompt, 220)
        }),
        json!({
            "code": "ledger_linked",
            "label": "Task ledger linked",
            "detail": match source_task_id {
                Some(id) => format!("Updated source bead {id}."),
                None => "Created a scenario ledger bead.".to_string(),
            }
        }),
        json!({
            "code": "context_sampled",
            "label": "Company context sampled",
            "detail": "Task ledger summary and operator-provided data inputs were attached to the proof."
        }),
        json!({
            "code": "agents_simulated",
            "label": "Agent perspectives simulated",
            "detail": "Operator, analyst, policy, and relevant specialist lenses were applied."
        }),
        json!({
            "code": "tasks_created",
            "label": "Follow-up work created",
            "detail": format!("{task_count} task bead{} created or linked.", if task_count == 1 { "" } else { "s" })
        }),
        json!({
            "code": "report_saved",
            "label": "Proof report saved",
            "detail": format!("Native confidence score: {:.0}%.", confidence * 100.0)
        }),
    ]
}

fn scenario_capability_refs(scenario_id: Uuid, run_id: Uuid, scenario_type: &str) -> Value {
    let mut refs = vec![
        json!({ "kind": "mode", "ref": "scenario_lab" }),
        json!({ "kind": "ticket", "ref": format!("scenario:{scenario_id}") }),
        json!({ "kind": "ticket", "ref": format!("scenario-run:{run_id}") }),
        json!({ "kind": "label", "ref": "scenario" }),
    ];
    if scenario_type == economics::METHOD {
        refs.push(json!({"kind":"mode","ref":"workflow_economics"}));
        refs.push(json!({"kind":"label","ref":"deterministic-calculator"}));
    }
    Value::Array(refs)
}

fn scenario_task_spec(input: &ScenarioInput, recommendations: &Value) -> String {
    format!(
        "Scenario Lab ledger bead.\n\nPrompt:\n{}\n\nScenario type: {}\n\nRecommended next work:\n{}",
        input.prompt,
        input.scenario_type,
        bullet_lines(recommendations, "title")
    )
}

fn scenario_summary(input: &ScenarioInput, recommendations: &Value, confidence: f64) -> String {
    let first = value_array(recommendations.clone())
        .first()
        .and_then(|v| v.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("Validate scenario assumptions")
        .to_string();
    format!(
        "{} rehearsal completed with {:.0}% native confidence. First recommendation: {}.",
        input.scenario_type.replace('_', " "),
        confidence * 100.0,
        first
    )
}

fn report_markdown(
    input: &ScenarioInput,
    data_used: &Value,
    simulated_agents: &Value,
    recommendations: &Value,
    tasks_created: &Value,
    summary: &str,
) -> String {
    format!(
        "# {}\n\n{}\n\n## Prompt\n{}\n\n## Assumptions\n{}\n\n## Data Used\n{}\n\n## Simulated Agents\n{}\n\n## Recommendations\n{}\n\n## Tasks Created\n{}\n",
        input.title,
        summary,
        input.prompt,
        bullet_lines(&input.assumptions, "text"),
        bullet_lines(data_used, "kind"),
        bullet_lines(simulated_agents, "agent"),
        bullet_lines(recommendations, "title"),
        bullet_lines(tasks_created, "title"),
    )
}

fn bullet_lines(value: &Value, key: &str) -> String {
    let items = value_array(value.clone());
    if items.is_empty() {
        return "- None recorded.".to_string();
    }
    items
        .into_iter()
        .map(|item| {
            let label = item
                .get(key)
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
                .unwrap_or("recorded");
            format!("- {label}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn confidence_for(input: &ScenarioInput, data_used: &Value) -> f64 {
    let mut score: f64 = 0.58;
    if !value_array(input.assumptions.clone()).is_empty() {
        score += 0.08;
    }
    if value_array(data_used.clone()).len() >= 2 {
        score += 0.06;
    }
    if input.source_task_id.is_some() {
        score += 0.05;
    }
    score.min(0.82)
}

fn truncate(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in input.chars().take(max_chars) {
        out.push(ch);
    }
    if input.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod governance_adoption_tests {
    use super::*;

    fn body(secret: &str) -> ScenarioRequest {
        ScenarioRequest {
            title: Some(format!("Investigate {secret}")),
            prompt: Some(format!("What happens if {secret} is exposed?")),
            scenario_type: Some("risk".into()),
            source_task_id: None,
            assumptions: Some(json!({"api_key": secret, "note": format!("keep {secret} safe")})),
            data_inputs: Some(
                json!([{"credential": secret}, {"note": format!("input {secret}")} ]),
            ),
            created_by: Some("operator".into()),
            create_tasks: Some(false),
            workflow_economics: None,
            confirmation_nonce: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn scenario_run_redacts_caller_input_before_persistence(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('scenario-governance', 'Scenario Governance') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'operator','owner') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsm_principal_scenario_test";
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'operator',$2,'test','company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(token))
            .bind(principal_id)
            .execute(&pool).await.unwrap();
        // tbh.1 fail-closed default: seed the scenario-scope delegation.
        let grantor_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root','operator',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_SCENARIO)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-scenario-governance"),
            Some(pool.clone()),
        );
        let secret = "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";

        let response =
            run_new_scenario(State(state), Path(company_id), headers, Json(body(secret)))
                .await
                .expect("scenario run created")
                .1
                 .0;

        assert!(!response.to_string().contains(secret));
        let persisted: Value = sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"SELECT jsonb_build_object(
                   'scenario', to_jsonb(s),
                   'run', to_jsonb(r),
                   'report', to_jsonb(rep),
                   'events', COALESCE((SELECT jsonb_agg(to_jsonb(e)) FROM company_scenario_events e WHERE e.run_id=r.id), '[]'::jsonb)
               )
               FROM company_scenarios s
               JOIN company_scenario_runs r ON r.scenario_id=s.id
               JOIN company_scenario_reports rep ON rep.run_id=r.id
               WHERE s.company_id=$1
               LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .0;
        assert!(!persisted.to_string().contains(secret));

        let completion: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT jsonb_build_object('origin',origin,'payload',payload)
               FROM governance_events
               WHERE company_id=$1 AND action='scenario_lab_run_completed'
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(completion.0["origin"], "system");
        assert_eq!(
            completion.0["payload"]["governance"]["scope"],
            SCENARIO_GOVERNANCE_SCOPE
        );
    }
}

#[cfg(test)]
mod workflow_economics_report_integrity_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn economics_report_rows_are_append_only(pool: sqlx::PgPool) {
        async fn insert_scenario_run(
            pool: &sqlx::PgPool,
            company_id: Uuid,
            scenario_type: &str,
            status: &str,
        ) -> (Uuid, Uuid) {
            let economics_spec =
                (scenario_type == economics::METHOD).then_some(SqlxJson(json!({})));
            let scenario_id = sqlx::query_scalar::<_, Uuid>(
                r#"INSERT INTO company_scenarios(
                       company_id,title,prompt,scenario_type,status,workflow_economics_spec
                   ) VALUES($1,'Report integrity','Report integrity',$2,$3,$4)
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(scenario_type)
            .bind(status)
            .bind(economics_spec)
            .fetch_one(pool)
            .await
            .unwrap();
            let run_id = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO company_scenario_runs(company_id,scenario_id,status) VALUES($1,$2,$3) RETURNING id",
            )
            .bind(company_id)
            .bind(scenario_id)
            .bind(status)
            .fetch_one(pool)
            .await
            .unwrap();
            (scenario_id, run_id)
        }

        fn assert_append_only(error: sqlx::Error) {
            let code = error
                .as_database_error()
                .and_then(|database| database.code())
                .map(|code| code.into_owned());
            assert_eq!(code.as_deref(), Some("23514"), "unexpected error: {error}");
        }

        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies(slug,display_name) VALUES('economics-report-append-only','Economics Report Append Only') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        // Proof classification alone freezes a report, including an attempted
        // relabel that would otherwise erase the economics marker.
        let (proof_scenario_id, proof_run_id) =
            insert_scenario_run(&pool, company_id, economics::METHOD, "refused").await;
        let proof_report_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_scenario_reports(
                   company_id,scenario_id,run_id,title,markdown,proof
               ) VALUES($1,$2,$3,'Economics proof report','original',
                        '{"method":"workflow_economics"}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(proof_scenario_id)
        .bind(proof_run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_append_only(
            sqlx::query(
                "UPDATE company_scenario_reports SET proof=jsonb_set(proof,'{method}','\"company_os_native\"') WHERE id=$1",
            )
            .bind(proof_report_id)
            .execute(&pool)
            .await
            .expect_err("economics proof relabel must be refused"),
        );

        // The typed ledger classification is authoritative even if proof was
        // mislabelled before the ledger row was appended by materialization.
        let (ledger_scenario_id, ledger_run_id) =
            insert_scenario_run(&pool, company_id, economics::METHOD, "refused").await;
        let ledger_report_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_scenario_reports(
                   company_id,scenario_id,run_id,title,markdown,proof
               ) VALUES($1,$2,$3,'Mislabelled economics report','original',
                        '{"method":"company_os_native"}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(ledger_scenario_id)
        .bind(ledger_run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let digest = format!("sha256:{}", "d".repeat(64));
        sqlx::query(
            r#"INSERT INTO company_scenario_workflow_economics_runs(
                   scenario_run_id,company_id,scenario_id,method,status,specification,
                   evidence_snapshot_digest,formula_version,completeness,refusals,report_digest
               ) VALUES($1,$2,$3,'workflow_economics','refused','{}'::jsonb,$4,
                        'workflow-economics-v1','insufficient',
                        '[{"code":"missing_evidence"}]'::jsonb,$4)"#,
        )
        .bind(ledger_run_id)
        .bind(company_id)
        .bind(ledger_scenario_id)
        .bind(&digest)
        .execute(&pool)
        .await
        .unwrap();
        assert_append_only(
            sqlx::query("UPDATE company_scenario_reports SET markdown='forged' WHERE id=$1")
                .bind(ledger_report_id)
                .execute(&pool)
                .await
                .expect_err("economics markdown mutation must be refused"),
        );
        assert_append_only(
            sqlx::query("DELETE FROM company_scenario_reports WHERE id=$1")
                .bind(ledger_report_id)
                .execute(&pool)
                .await
                .expect_err("economics report deletion must be refused"),
        );

        // Legacy non-economics reports retain their existing mutable semantics.
        let (native_scenario_id, native_run_id) =
            insert_scenario_run(&pool, company_id, "risk", "completed").await;
        let native_report_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_scenario_reports(
                   company_id,scenario_id,run_id,title,markdown,proof
               ) VALUES($1,$2,$3,'Native report','original',
                        '{"method":"company_os_native"}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(native_scenario_id)
        .bind(native_run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let updated =
            sqlx::query("UPDATE company_scenario_reports SET markdown='updated' WHERE id=$1")
                .bind(native_report_id)
                .execute(&pool)
                .await
                .unwrap();
        assert_eq!(updated.rows_affected(), 1);
        let native_markdown = sqlx::query_scalar::<_, String>(
            "SELECT markdown FROM company_scenario_reports WHERE id=$1",
        )
        .bind(native_report_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(native_markdown, "updated");

        // Company erasure remains possible through the same parent-existence
        // escape used by the sibling append-only economics triggers.
        sqlx::query("DELETE FROM companies WHERE id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        let remaining = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM company_scenario_reports WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 0);
    }
}
