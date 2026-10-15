//! AgentChat draft resolution for Workflow Economics.
//!
//! The conversational layer may supply assumptions and sensitivity overrides,
//! but it cannot label them observed or author calculator outputs. This module
//! binds them to a company/task-scoped immutable snapshot and produces the exact
//! typed specification consumed by the existing Scenario Lab runner.

use super::economics::{WorkflowEconomicsScenarioSpec, WorkflowEconomicsSensitivitySpec};
use super::{bad_request, db_err, scenario_governance_tx, verify_company, Json, StatusCode};
use crate::company_os::workflow_economics::calculator::fixed_decimal::FixedDecimal;
use crate::company_os::workflow_economics::evidence::{
    load_evidence_snapshot_by_id_tx, WorkflowEvidenceSnapshot,
};
use crate::company_os::workflow_economics::{
    CohortDefinition, Confidence, DerivationRef, EconomicInput, EvidenceSource, EvidenceValue,
    Metric, ObservationWindow, ProvenanceClass, Unit, UnknownReason, WorkflowEconomicsContract,
    WorkflowIdentity, CONTRACT_VERSION, FORMULA_VERSION,
};
use crate::console::ConsoleState;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EconomicsAssumptions {
    #[serde(default)]
    workflow_volume: Option<String>,
    #[serde(default)]
    customer_value_per_workflow: Option<String>,
    #[serde(default)]
    variable_cost_per_workflow: Option<String>,
    #[serde(default)]
    fixed_cost_per_window: Option<String>,
    #[serde(default)]
    active_human_review_seconds_per_workflow: Option<String>,
    #[serde(default)]
    loaded_human_labor_cost_per_hour: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResolveEconomicsDraftRequest {
    workflow_key: String,
    #[serde(default)]
    workflow_version: Option<String>,
    #[serde(default)]
    evidence_snapshot_id: Option<Uuid>,
    source_task_id: Uuid,
    #[serde(default = "default_pricing_basis")]
    pricing_basis: String,
    #[serde(default)]
    assumptions: EconomicsAssumptions,
    #[serde(default)]
    sensitivity: Option<WorkflowEconomicsSensitivitySpec>,
    #[serde(default)]
    created_by: Option<String>,
}

fn default_pricing_basis() -> String {
    "customer_value_per_workflow".into()
}

pub(super) async fn resolve_economics_draft(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ResolveEconomicsDraftRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    verify_company(pool, company_id).await?;
    let workflow_key = clean_identity("workflow_key", &body.workflow_key)?;
    let workflow_version = body
        .workflow_version
        .as_deref()
        .map(|value| clean_identity("workflow_version", value))
        .transpose()?;
    if body.pricing_basis != "customer_value_per_workflow" {
        return Err(bad_request(
            "pricing_basis must be customer_value_per_workflow in workflow economics v1",
        ));
    }
    let actor_claim = body.created_by.as_deref().unwrap_or("operator");
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("scenario_lab.economics_draft.begin", error))?;
    let (actor, governance) =
        scenario_governance_tx(&mut tx, company_id, &headers, actor_claim).await?;

    let task_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND id=$2)")
            .bind(company_id)
            .bind(body.source_task_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| db_err("scenario_lab.economics_draft.task", error))?;
    if !task_exists {
        return Err(bad_request(
            "source_task_id must identify a task in the requested company",
        ));
    }

    let snapshot_id = if let Some(snapshot_id) = body.evidence_snapshot_id {
        Some(snapshot_id)
    } else {
        sqlx::query_scalar::<_, Uuid>(
            r#"SELECT snapshot.id
                 FROM company_workflow_economics_snapshots snapshot
                 JOIN company_workflow_states workflow
                   ON workflow.company_id=snapshot.company_id
                  AND workflow.id=snapshot.workflow_id
                WHERE snapshot.company_id=$1 AND workflow.workflow_key=$2
                  AND ($3::text IS NULL OR snapshot.workflow_version=$3)
                ORDER BY snapshot.as_of DESC,snapshot.created_at DESC,snapshot.id
                LIMIT 1"#,
        )
        .bind(company_id)
        .bind(&workflow_key)
        .bind(workflow_version.as_deref())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("scenario_lab.economics_draft.latest_snapshot", error))?
    };

    let snapshot = match snapshot_id {
        Some(snapshot_id) => load_evidence_snapshot_by_id_tx(&mut tx, company_id, snapshot_id)
            .await
            .map_err(|error| db_err("scenario_lab.economics_draft.snapshot", error))?,
        None => None,
    };
    let Some(snapshot) = snapshot else {
        let missing_fields = vec!["evidence_snapshot".to_string()];
        let response = json!({
            "status": "needs_input",
            "method": "workflow_economics",
            "company_id": company_id,
            "source_task_id": body.source_task_id,
            "resolved_workflow": {
                "workflow_key": workflow_key,
                "workflow_version": workflow_version,
                "evidence_snapshot": null
            },
            "missing_fields": missing_fields,
            "follow_up": "Choose a workflow/version with a materialized evidence snapshot before calculating.",
            "confirmation": {
                "required": true,
                "can_run": false,
                "creates_report": false,
                "creates_follow_up_tasks": false,
                "nonce": Value::Null
            },
            "authority": authority_boundary()
        });
        persist_resolution_receipt(
            &mut tx,
            company_id,
            &actor,
            body.source_task_id,
            None,
            "needs_input",
            &missing_fields,
            None,
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| db_err("scenario_lab.economics_draft.commit_missing", error))?;
        return Ok(Json(response));
    };
    if snapshot.workflow_key != workflow_key
        || workflow_version
            .as_ref()
            .is_some_and(|version| version != &snapshot.workflow_version)
    {
        return Err(bad_request(
            "evidence_snapshot_id does not match the requested workflow identity",
        ));
    }
    if !snapshot.has_valid_digests() {
        return Err(bad_request(
            "evidence snapshot failed its immutable digest verification",
        ));
    }

    let mut sensitivity = body.sensitivity;
    if let Some(specification) = &mut sensitivity {
        normalize_sensitivity(specification, body.source_task_id)?;
    }
    let contract = build_contract(
        company_id,
        body.source_task_id,
        &snapshot,
        &body.assumptions,
    )?;
    let assessment = contract.validate().map_err(|refusal| {
        bad_request(&format!(
            "workflow economics draft contract was refused: {refusal:?}"
        ))
    })?;
    let missing_fields = assessment
        .missing_or_unknown
        .iter()
        .map(metric_name)
        .collect::<Vec<_>>();
    let ready = missing_fields.is_empty();
    let specification = WorkflowEconomicsScenarioSpec {
        contract: contract.clone(),
        evidence_snapshot_id: snapshot.snapshot_id,
        evidence_snapshot_digest: snapshot.evidence_digest.clone(),
        currency_scale: 2,
        sensitivity,
    };
    let status = if ready { "ready" } else { "needs_input" };
    let confirmation_nonce = if ready {
        Some(
            issue_confirmation_nonce_tx(&mut tx, company_id, body.source_task_id, &specification)
                .await?,
        )
    } else {
        None
    };
    let follow_up = if ready {
        format!(
            "Review the resolved snapshot, assumptions, ranges, and task-creation choice; then confirm in a later turn by echoing confirmation_nonce {}.",
            confirmation_nonce.as_deref().unwrap_or_default()
        )
    } else {
        format!(
            "Provide only the decision-changing missing fields: {}.",
            missing_fields.join(", ")
        )
    };
    let response = json!({
        "status": status,
        "method": "workflow_economics",
        "company_id": company_id,
        "source_task_id": body.source_task_id,
        "pricing_basis": body.pricing_basis,
        "resolved_workflow": {
            "workflow_key": snapshot.workflow_key,
            "workflow_version": snapshot.workflow_version,
            "observation_window": {
                "starts_at": snapshot.starts_at,
                "ends_at": snapshot.ends_at,
                "as_of": snapshot.as_of,
                "cohort": snapshot.cohort_key
            },
            "evidence_snapshot": {
                "id": snapshot.snapshot_id,
                "digest": snapshot.evidence_digest,
                "attempted_runs": snapshot.evidence.attempted_runs,
                "terminal_runs": snapshot.evidence.terminal_runs,
                "successful_runs": snapshot.evidence.successful_runs,
                "spend_receipts": snapshot.evidence.spend.len(),
                "exclusions": snapshot.quality.exclusions
            }
        },
        "resolved_inputs": contract.inputs,
        "assumptions": assessment.assumption_metrics,
        "missing_fields": missing_fields,
        "completeness": assessment.completeness,
        "workflow_economics": specification,
        "follow_up": follow_up,
        "confirmation": {
            "required": true,
            "can_run": ready,
            "creates_report": ready,
            "creates_follow_up_tasks": "decided_by_agentchat_request",
            "nonce": confirmation_nonce,
            "nonce_binding": "company+source_task+specification_digest, single-use, must be echoed from a distinct turn"
        },
        "authority": authority_boundary()
    });
    persist_resolution_receipt(
        &mut tx,
        company_id,
        &actor,
        body.source_task_id,
        Some(&snapshot),
        status,
        &missing_fields,
        confirmation_nonce.as_deref(),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("scenario_lab.economics_draft.commit", error))?;
    Ok(Json(response))
}

fn build_contract(
    company_id: Uuid,
    task_id: Uuid,
    snapshot: &WorkflowEvidenceSnapshot,
    assumptions: &EconomicsAssumptions,
) -> Result<WorkflowEconomicsContract, (StatusCode, Json<Value>)> {
    let money = || Unit::Money {
        currency: snapshot.reporting_currency.clone(),
    };
    let inputs = vec![
        assumption_or_observed_volume(task_id, snapshot, assumptions.workflow_volume.as_deref())?,
        assumption_or_unknown(
            task_id,
            snapshot,
            Metric::CustomerValuePerWorkflow,
            assumptions.customer_value_per_workflow.as_deref(),
            money(),
        )?,
        assumption_or_snapshot_spend(
            task_id,
            snapshot,
            assumptions.variable_cost_per_workflow.as_deref(),
        )?,
        assumption_or_unknown(
            task_id,
            snapshot,
            Metric::FixedCostPerWindow,
            assumptions.fixed_cost_per_window.as_deref(),
            money(),
        )?,
        assumption_or_unknown(
            task_id,
            snapshot,
            Metric::ActiveHumanReviewSecondsPerWorkflow,
            assumptions
                .active_human_review_seconds_per_workflow
                .as_deref(),
            Unit::Seconds,
        )?,
        assumption_or_unknown(
            task_id,
            snapshot,
            Metric::LoadedHumanLaborCostPerHour,
            assumptions.loaded_human_labor_cost_per_hour.as_deref(),
            money(),
        )?,
    ];
    Ok(WorkflowEconomicsContract {
        contract_version: CONTRACT_VERSION.into(),
        formula_version: FORMULA_VERSION.into(),
        identity: WorkflowIdentity {
            company_id,
            workflow_key: snapshot.workflow_key.clone(),
            workflow_version: snapshot.workflow_version.clone(),
        },
        observation: ObservationWindow {
            starts_at: snapshot.starts_at,
            ends_at: snapshot.ends_at,
            as_of: snapshot.as_of,
            cohort: if snapshot.cohort_key == "completed" {
                CohortDefinition::CompletedRuns
            } else {
                CohortDefinition::Named {
                    key: snapshot.cohort_key.clone(),
                    revision: snapshot.evidence_digest.clone(),
                }
            },
        },
        reporting_currency: snapshot.reporting_currency.clone(),
        inputs,
    })
}

fn assumption_or_observed_volume(
    task_id: Uuid,
    snapshot: &WorkflowEvidenceSnapshot,
    assumption: Option<&str>,
) -> Result<EconomicInput, (StatusCode, Json<Value>)> {
    if let Some(value) = assumption {
        return assumption_input(
            task_id,
            snapshot,
            Metric::WorkflowVolume,
            value,
            Unit::Count {
                entity: "workflow".into(),
            },
        );
    }
    Ok(EconomicInput {
        metric: Metric::WorkflowVolume,
        value: EvidenceValue::Known {
            // Shared with the raw-API provenance quarantine so an observed
            // claim is always checked against exactly this derivation.
            decimal: super::economics::snapshot_observed_volume(snapshot),
        },
        unit: Unit::Count {
            entity: "workflow".into(),
        },
        source: EvidenceSource {
            provenance: ProvenanceClass::Observed,
            source_type: "workflow_evidence_snapshot".into(),
            source_id: snapshot.snapshot_id.to_string(),
            derivation: None,
        },
        as_of: snapshot.as_of,
        confidence: Confidence::Verified,
    })
}

fn assumption_or_snapshot_spend(
    task_id: Uuid,
    snapshot: &WorkflowEvidenceSnapshot,
    assumption: Option<&str>,
) -> Result<EconomicInput, (StatusCode, Json<Value>)> {
    let money = Unit::Money {
        currency: snapshot.reporting_currency.clone(),
    };
    if let Some(value) = assumption {
        return assumption_input(
            task_id,
            snapshot,
            Metric::VariableCostPerWorkflow,
            value,
            money,
        );
    }
    // Shared with the raw-API provenance quarantine so a derived claim is
    // always checked against exactly this attribution.
    let Some(per_workflow) = super::economics::snapshot_derived_spend(snapshot) else {
        return Ok(unknown_input(
            task_id,
            snapshot,
            Metric::VariableCostPerWorkflow,
            money,
            "settled, single-currency spend attribution is incomplete",
        ));
    };
    let source_ids = snapshot
        .evidence
        .spend
        .iter()
        .map(|spend| spend.spend_event_id.to_string())
        .collect::<Vec<_>>();
    Ok(EconomicInput {
        metric: Metric::VariableCostPerWorkflow,
        value: EvidenceValue::Known {
            decimal: per_workflow,
        },
        unit: money,
        source: EvidenceSource {
            provenance: ProvenanceClass::Derived,
            source_type: "workflow_evidence_snapshot_spend".into(),
            source_id: snapshot.snapshot_id.to_string(),
            derivation: Some(DerivationRef {
                formula_version: FORMULA_VERSION.into(),
                input_source_ids: source_ids,
            }),
        },
        as_of: snapshot.as_of,
        confidence: Confidence::Verified,
    })
}

fn assumption_or_unknown(
    task_id: Uuid,
    snapshot: &WorkflowEvidenceSnapshot,
    metric: Metric,
    assumption: Option<&str>,
    unit: Unit,
) -> Result<EconomicInput, (StatusCode, Json<Value>)> {
    match assumption {
        Some(value) => assumption_input(task_id, snapshot, metric, value, unit),
        None => Ok(unknown_input(
            task_id,
            snapshot,
            metric,
            unit,
            "no authoritative evidence or explicit operator assumption was resolved",
        )),
    }
}

fn assumption_input(
    task_id: Uuid,
    snapshot: &WorkflowEvidenceSnapshot,
    metric: Metric,
    value: &str,
    unit: Unit,
) -> Result<EconomicInput, (StatusCode, Json<Value>)> {
    let decimal = FixedDecimal::parse(value.trim())
        .ok_or_else(|| {
            bad_request(&format!(
                "{} must be a base-10 decimal",
                metric_name(&metric)
            ))
        })?
        .canonical_string();
    Ok(EconomicInput {
        metric: metric.clone(),
        value: EvidenceValue::Known { decimal },
        unit,
        source: EvidenceSource {
            provenance: ProvenanceClass::OperatorSupplied,
            source_type: "agentchat_operator_assumption".into(),
            source_id: format!("agentchat:{task_id}:{}", metric_name(&metric)),
            derivation: None,
        },
        as_of: snapshot.as_of,
        confidence: Confidence::Medium,
    })
}

fn unknown_input(
    task_id: Uuid,
    snapshot: &WorkflowEvidenceSnapshot,
    metric: Metric,
    unit: Unit,
    detail: &str,
) -> EconomicInput {
    EconomicInput {
        metric: metric.clone(),
        value: EvidenceValue::Unknown {
            reason: UnknownReason::NotObserved,
            detail: detail.into(),
        },
        unit,
        source: EvidenceSource {
            provenance: ProvenanceClass::OperatorSupplied,
            source_type: "agentchat_missing_input".into(),
            source_id: format!("agentchat:{task_id}:missing:{}", metric_name(&metric)),
            derivation: None,
        },
        as_of: snapshot.as_of,
        confidence: Confidence::Unknown,
    }
}

fn normalize_sensitivity(
    sensitivity: &mut WorkflowEconomicsSensitivitySpec,
    task_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    for axis in &mut sensitivity.axes {
        for point in &mut axis.points {
            point.axis_value = FixedDecimal::parse(&point.axis_value)
                .ok_or_else(|| bad_request("sensitivity axis values must be base-10 decimals"))?
                .canonical_string();
            for value_override in &mut point.overrides {
                value_override.decimal = FixedDecimal::parse(&value_override.decimal)
                    .ok_or_else(|| bad_request("sensitivity overrides must be base-10 decimals"))?
                    .canonical_string();
                value_override.source_id = format!(
                    "agentchat:{task_id}:sensitivity:{}:{}:{}",
                    axis.axis_key,
                    point.point_key,
                    metric_name(&value_override.metric)
                );
            }
        }
    }
    Ok(())
}

fn clean_identity(field: &str, value: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(bad_request(&format!(
            "{field} must be a non-empty stable identifier"
        )));
    }
    Ok(value.into())
}

fn metric_name(metric: &Metric) -> String {
    serde_json::to_value(metric)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{metric:?}"))
}

/// Digest binding a confirmation nonce to one exact resolved specification.
/// Both issue and consume compute it from the same serde serialization of
/// `WorkflowEconomicsScenarioSpec`, so JSON round-trips cannot skew it.
pub(super) fn specification_digest(specification: &WorkflowEconomicsScenarioSpec) -> String {
    let bytes =
        serde_json::to_vec(specification).expect("economics specification serializes to JSON");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Issue a single-use, cross-turn confirmation nonce for a ready draft.
/// The nonce is server-generated and bound to company + source task + the
/// exact specification digest; the model can only echo it in a later call.
pub(super) async fn issue_confirmation_nonce_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    source_task_id: Uuid,
    specification: &WorkflowEconomicsScenarioSpec,
) -> Result<String, (StatusCode, Json<Value>)> {
    let nonce = format!("wecn-{}", Uuid::new_v4());
    sqlx::query(
        r#"INSERT INTO company_scenario_economics_confirmations
           (company_id,source_task_id,nonce,specification_digest)
           VALUES($1,$2,$3,$4)"#,
    )
    .bind(company_id)
    .bind(source_task_id)
    .bind(&nonce)
    .bind(specification_digest(specification))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("scenario_lab.economics_confirmation.issue", error))?;
    Ok(nonce)
}

/// Consume a confirmation nonce for a run. Refuses when the nonce is absent,
/// unknown, already consumed, or bound to a different company, source task, or
/// specification digest. Consumption is atomic (guarded UPDATE), so a nonce
/// can never authorize two runs.
pub(super) async fn consume_confirmation_nonce_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    source_task_id: Option<Uuid>,
    nonce: Option<&str>,
    scenario_id: Uuid,
    specification: &WorkflowEconomicsScenarioSpec,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let Some(source_task_id) = source_task_id else {
        return Err(bad_request(
            "workflow_economics requires source_task_id; confirmation nonces are bound to the resolved draft's task",
        ));
    };
    let Some(nonce) = nonce.map(str::trim).filter(|value| !value.is_empty()) else {
        return Err(bad_request(
            "workflow_economics requires confirmation_nonce from a previously resolved draft; a draft cannot be confirmed by the same call that produced it",
        ));
    };
    let digest = specification_digest(specification);
    let consumed = sqlx::query_scalar::<_, Uuid>(
        r#"UPDATE company_scenario_economics_confirmations
           SET consumed_at=clock_timestamp(), consumed_by_scenario_id=$1
           WHERE company_id=$2 AND source_task_id=$3 AND nonce=$4
             AND specification_digest=$5 AND consumed_at IS NULL
           RETURNING id"#,
    )
    .bind(scenario_id)
    .bind(company_id)
    .bind(source_task_id)
    .bind(nonce)
    .bind(&digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("scenario_lab.economics_confirmation.consume", error))?;
    let Some(confirmation_id) = consumed else {
        return Err(bad_request(
            "confirmation_nonce is unknown, already consumed, or does not match the resolved company/task/specification; resolve the draft again and echo the fresh nonce from that distinct turn",
        ));
    };
    Ok(json!({
        "confirmation_id": confirmation_id,
        "nonce": nonce,
        "specification_digest": digest,
        "binding": "company+source_task+specification_digest",
        "single_use": true,
        "cross_turn": true
    }))
}

fn authority_boundary() -> Value {
    json!({
        "analytics_only": true,
        "model_may_supply_observed_evidence": false,
        "model_may_supply_formula_outputs": false,
        "can_approve": false,
        "can_dispatch": false,
        "can_mutate_operational_inputs": false
    })
}

#[allow(clippy::too_many_arguments)]
async fn persist_resolution_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    task_id: Uuid,
    snapshot: Option<&WorkflowEvidenceSnapshot>,
    status: &str,
    missing_fields: &[String],
    confirmation_nonce: Option<&str>,
    governance: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    let payload = super::super::work_package_governance::with_governance(
        json!({
            "method": "workflow_economics",
            "status": status,
            "source_task_id": task_id,
            "evidence_snapshot_id": snapshot.map(|value| value.snapshot_id),
            "evidence_snapshot_digest": snapshot.map(|value| &value.evidence_digest),
            "missing_fields": missing_fields,
            "confirmation_nonce_issued": confirmation_nonce.is_some(),
            "confirmation_nonce": confirmation_nonce,
            "authority": authority_boundary()
        }),
        governance,
    );
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'scenario_economics_draft_resolved','task',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("scenario_lab.economics_draft.receipt", error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::scenario_lab::{run_new_scenario, ScenarioRequest};
    use crate::company_os::workflow_economics::evidence::{
        materialize_evidence_snapshot, EvidenceSnapshotRequest,
    };
    use axum::extract::{Path, State};
    use chrono::TimeZone;
    use sqlx::PgPool;
    use std::path::PathBuf;

    fn ts(day: u32) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 7, day, 0, 0, 0).unwrap()
    }

    async fn insert_company(pool: &PgPool, suffix: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(format!("economics-chat-{suffix}-{}", Uuid::new_v4()))
            .bind(format!("Economics chat {suffix}"))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn task(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Economics chat','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn auth(pool: &PgPool, company_id: Uuid, suffix: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,$2,'owner') RETURNING id",
        )
        .bind(company_id)
        .bind(format!("economics-chat-{suffix}"))
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsm_principal_economics_chat_{suffix}_{}", Uuid::new_v4());
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'operator',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: seed the scenario-scope delegation.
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
               VALUES ($1,'delegation-root','operator',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(crate::company_os::work_package_governance::SCOPE_SCENARIO)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }

    async fn snapshot(pool: &PgPool, company_id: Uuid) -> WorkflowEvidenceSnapshot {
        // The grounding trigger (migration 20260730040000) refuses fabricated
        // snapshots, so seed one real settled run with one settled spend event
        // and materialize through the production path. The derived spend per
        // workflow stays 2 USD over 1 attempted run, matching the previous
        // fixture's economics.
        use crate::company_os::workflow_economics::evidence::test_support;
        let workflow_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,'invoice_reconciliation','Invoice reconciliation') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let sequence = test_support::next_lineage_sequence(pool, company_id).await;
        let run = test_support::seed_settled_workflow_run(
            pool,
            company_id,
            workflow_id,
            "v3",
            sequence,
            ts(20),
        )
        .await;
        test_support::seed_spend_link(pool, company_id, &run, "2", "usd", ts(20)).await;
        let request = EvidenceSnapshotRequest {
            company_id,
            workflow_key: "invoice_reconciliation".into(),
            workflow_version: "v3".into(),
            starts_at: ts(1),
            ends_at: ts(28),
            as_of: ts(29),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        };
        materialize_evidence_snapshot(pool, &request)
            .await
            .expect("seeded snapshot materializes")
    }

    fn assumptions(complete: bool) -> EconomicsAssumptions {
        EconomicsAssumptions {
            workflow_volume: None,
            customer_value_per_workflow: complete.then(|| "10".into()),
            variable_cost_per_workflow: None,
            fixed_cost_per_window: complete.then(|| "1".into()),
            active_human_review_seconds_per_workflow: complete.then(|| "60".into()),
            loaded_human_labor_cost_per_hour: complete.then(|| "60".into()),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn authenticated_draft_resolves_then_runs_without_new_execution_authority(pool: PgPool) {
        let company_a = insert_company(&pool, "a").await;
        let company_b = insert_company(&pool, "b").await;
        let task_a = task(&pool, company_a).await;
        let _task_b = task(&pool, company_b).await;
        let snapshot_a = snapshot(&pool, company_a).await;
        let headers_a = auth(&pool, company_a, "a").await;
        let headers_b = auth(&pool, company_b, "b").await;
        let state = ConsoleState::new(
            PathBuf::from("/tmp/hsm-scenario-economics-chat"),
            Some(pool.clone()),
        );

        let incomplete = resolve_economics_draft(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(ResolveEconomicsDraftRequest {
                workflow_key: "invoice_reconciliation".into(),
                workflow_version: None,
                evidence_snapshot_id: None,
                source_task_id: task_a,
                pricing_basis: default_pricing_basis(),
                assumptions: assumptions(false),
                sensitivity: None,
                created_by: Some("operator".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(incomplete["status"], "needs_input");
        assert!(incomplete["missing_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "fixed_cost_per_window"));
        assert_eq!(
            incomplete["authority"]["model_may_supply_observed_evidence"],
            false
        );

        let ready = resolve_economics_draft(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(ResolveEconomicsDraftRequest {
                workflow_key: "invoice_reconciliation".into(),
                workflow_version: Some("v3".into()),
                evidence_snapshot_id: Some(snapshot_a.snapshot_id),
                source_task_id: task_a,
                pricing_basis: default_pricing_basis(),
                assumptions: assumptions(true),
                sensitivity: None,
                created_by: Some("operator".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(ready["status"], "ready");
        assert_eq!(ready["company_id"], company_a.to_string());
        assert_eq!(ready["source_task_id"], task_a.to_string());
        assert_eq!(
            ready["resolved_workflow"]["evidence_snapshot"]["digest"],
            snapshot_a.evidence_digest
        );
        let resolved_inputs = ready["resolved_inputs"].as_array().unwrap();
        assert!(resolved_inputs.iter().any(|input| {
            input["metric"] == "workflow_volume" && input["source"]["provenance"] == "observed"
        }));
        assert!(resolved_inputs.iter().any(|input| {
            input["metric"] == "variable_cost_per_workflow"
                && input["source"]["provenance"] == "derived"
                && input["value"]["decimal"] == "2"
        }));
        assert!(resolved_inputs.iter().all(|input| {
            input["source"]["source_type"] != "llm_score"
                && input["source"]["source_type"] != "model_observation"
        }));

        let cross_tenant = resolve_economics_draft(
            State(state.clone()),
            Path(company_b),
            headers_b,
            Json(ResolveEconomicsDraftRequest {
                workflow_key: "invoice_reconciliation".into(),
                workflow_version: Some("v3".into()),
                evidence_snapshot_id: Some(snapshot_a.snapshot_id),
                source_task_id: task_a,
                pricing_basis: default_pricing_basis(),
                assumptions: assumptions(true),
                sensitivity: None,
                created_by: Some("operator".into()),
            }),
        )
        .await;
        assert!(matches!(cross_tenant, Err((StatusCode::BAD_REQUEST, _))));

        // The ready draft carries a server-issued, single-use confirmation
        // nonce. Only echoing it in a later call may run the calculator.
        let confirmation_nonce = ready["confirmation"]["nonce"]
            .as_str()
            .expect("ready draft issues a confirmation nonce")
            .to_owned();
        assert!(
            confirmation_nonce.starts_with("wecn-"),
            "nonce must be server-shaped: {confirmation_nonce}"
        );

        let specification: WorkflowEconomicsScenarioSpec =
            serde_json::from_value(ready["workflow_economics"].clone()).unwrap();
        let run_request =
            |nonce: Option<String>, specification: WorkflowEconomicsScenarioSpec| ScenarioRequest {
                title: Some("Conversational economics".into()),
                prompt: Some("Confirmed deterministic economics run.".into()),
                scenario_type: Some("workflow_economics".into()),
                source_task_id: Some(task_a),
                assumptions: Some(json!([])),
                data_inputs: Some(json!([])),
                created_by: Some("operator".into()),
                create_tasks: Some(false),
                workflow_economics: Some(specification),
                confirmation_nonce: nonce,
            };

        // A model-settable flag can no longer confirm: no nonce, no run.
        let unconfirmed = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(run_request(None, specification.clone())),
        )
        .await;
        assert!(matches!(unconfirmed, Err((StatusCode::BAD_REQUEST, _))));

        // A fabricated nonce that was never issued by a resolve is refused.
        let forged = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(run_request(
                Some(format!("wecn-{}", Uuid::new_v4())),
                specification.clone(),
            )),
        )
        .await;
        assert!(matches!(forged, Err((StatusCode::BAD_REQUEST, _))));

        // A nonce bound to a different resolved specification is refused: the
        // confirmation covers exactly one draft digest.
        let other_draft = resolve_economics_draft(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(ResolveEconomicsDraftRequest {
                workflow_key: "invoice_reconciliation".into(),
                workflow_version: Some("v3".into()),
                evidence_snapshot_id: Some(snapshot_a.snapshot_id),
                source_task_id: task_a,
                pricing_basis: default_pricing_basis(),
                assumptions: EconomicsAssumptions {
                    customer_value_per_workflow: Some("11".into()),
                    ..assumptions(true)
                },
                sensitivity: None,
                created_by: Some("operator".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        let mismatched_nonce = other_draft["confirmation"]["nonce"]
            .as_str()
            .unwrap()
            .to_owned();
        let mismatched = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(run_request(Some(mismatched_nonce), specification.clone())),
        )
        .await;
        assert!(matches!(mismatched, Err((StatusCode::BAD_REQUEST, _))));

        // Echoing the issued nonce from this later, distinct call runs it.
        let run = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(run_request(
                Some(confirmation_nonce.clone()),
                specification.clone(),
            )),
        )
        .await
        .unwrap()
        .1
         .0;
        assert_eq!(run["run"]["status"], "completed");

        // The nonce is single-use: replaying it cannot authorize a second run.
        let replayed = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            headers_a.clone(),
            Json(run_request(Some(confirmation_nonce), specification)),
        )
        .await;
        assert!(matches!(replayed, Err((StatusCode::BAD_REQUEST, _))));
        assert_eq!(
            run["proof"]["authority"]["can_mutate_operational_inputs"],
            false
        );
        let agent_runs: i64 =
            sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1")
                .bind(company_a)
                .fetch_one(&pool)
                .await
                .unwrap();
        let approvals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_approval_requests WHERE company_id=$1",
        )
        .bind(company_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        // The seeded evidence lineage legitimately contains settled agent runs;
        // the conversational economics path itself must not have created any
        // more, and must never create approvals.
        let seeded_runs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND status='success' AND finished_at IS NOT NULL",
        )
        .bind(company_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            agent_runs, seeded_runs,
            "economics chat must not create execution runs"
        );
        assert_eq!(approvals, 0);
    }
}
