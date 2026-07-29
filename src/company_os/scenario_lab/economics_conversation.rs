//! AgentChat draft resolution for Workflow Economics.
//!
//! The conversational layer may supply assumptions and sensitivity overrides,
//! but it cannot label them observed or author calculator outputs. This module
//! binds them to a company/task-scoped immutable snapshot and produces the exact
//! typed specification consumed by the existing Scenario Lab runner.

use super::economics::{WorkflowEconomicsScenarioSpec, WorkflowEconomicsSensitivitySpec};
use super::{bad_request, db_err, scenario_governance_tx, verify_company, Json, StatusCode};
use crate::company_os::workflow_economics::calculator::fixed_decimal::{FixedDecimal, Rounding};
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
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("scenario_lab.economics_draft.begin", error))?;
    let (actor, governance) =
        scenario_governance_tx(&mut tx, company_id, &headers, actor_claim).await?;
    company_os_core::tenant::set_tenant_guc(&mut tx, company_id)
        .await
        .map_err(|error| db_err("scenario_lab.economics_draft.tenant", error))?;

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
                "creates_follow_up_tasks": false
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
    let follow_up = if ready {
        "Review the resolved snapshot, assumptions, ranges, and task-creation choice; then explicitly confirm the run.".to_string()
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
            "creates_follow_up_tasks": "decided_by_agentchat_request"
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
            decimal: snapshot.evidence.attempted_runs.to_string(),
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
    if snapshot.evidence.attempted_runs == 0
        || snapshot.evidence.spend.is_empty()
        || snapshot.quality.unresolved_spend_count > 0
        || snapshot.quality.mixed_unit_spend_count > 0
        || snapshot.quality.source_digest_mismatch_count > 0
    {
        return Ok(unknown_input(
            task_id,
            snapshot,
            Metric::VariableCostPerWorkflow,
            money,
            "settled, single-currency spend attribution is incomplete",
        ));
    }
    let mut total = FixedDecimal::ZERO;
    for spend in &snapshot.evidence.spend {
        if !spend
            .currency
            .eq_ignore_ascii_case(&snapshot.reporting_currency)
        {
            return Ok(unknown_input(
                task_id,
                snapshot,
                Metric::VariableCostPerWorkflow,
                money,
                "spend currency differs from the reporting currency",
            ));
        }
        let amount = FixedDecimal::parse(&spend.amount)
            .ok_or_else(|| bad_request("snapshot contains a noncanonical spend amount"))?;
        total = total.checked_add(amount).map_err(|_| {
            bad_request("snapshot spend total exceeds deterministic decimal bounds")
        })?;
    }
    let per_workflow = total
        .checked_div(
            FixedDecimal::from_u64(snapshot.evidence.attempted_runs),
            6,
            Rounding::HalfEven,
        )
        .map_err(|_| bad_request("snapshot spend cannot be divided by workflow volume"))?;
    let source_ids = snapshot
        .evidence
        .spend
        .iter()
        .map(|spend| spend.spend_event_id.to_string())
        .collect::<Vec<_>>();
    Ok(EconomicInput {
        metric: Metric::VariableCostPerWorkflow,
        value: EvidenceValue::Known {
            decimal: per_workflow.canonical_string(),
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
            FixedDecimal::parse(&point.axis_value)
                .ok_or_else(|| bad_request("sensitivity axis values must be base-10 decimals"))?;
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
        snapshot_digests, EvidenceSnapshotRequest, OutcomeLineage, SnapshotEvidence,
        SnapshotQuality, SpendLineage,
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
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Economics chat','ready',1) RETURNING id",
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
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }

    async fn snapshot(pool: &PgPool, company_id: Uuid) -> WorkflowEvidenceSnapshot {
        let workflow_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,'invoice_reconciliation','Invoice reconciliation') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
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
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let evidence = SnapshotEvidence {
            admitted_runs: 1,
            attempted_runs: 1,
            terminal_runs: 1,
            successful_runs: 1,
            failed_runs: 0,
            cancelled_runs: 0,
            retried_runs: 0,
            recovered_runs: 0,
            reconciled_runs: 0,
            reopened_generations: 0,
            censored_runs: 0,
            outcomes: vec![OutcomeLineage {
                event_id: Uuid::new_v4(),
                task_id,
                run_id,
                terminal_generation: 1,
                outcome: "success".into(),
                outcome_code: "settled_success".into(),
                source_table: "company_terminal_receipts".into(),
                source_id: Uuid::new_v4(),
                source_digest: "a".repeat(64),
                occurred_at: ts(20),
                reconciled: false,
            }],
            spend: vec![SpendLineage {
                spend_event_id: Uuid::new_v4(),
                link_id: Uuid::new_v4(),
                task_id,
                run_id,
                company_agent_id: None,
                kind: "llm".into(),
                amount: "2".into(),
                currency: "USD".into(),
                occurred_at: ts(20),
            }],
        };
        let quality = SnapshotQuality {
            latest_source_at: Some(ts(20)),
            outcome_source_count: 1,
            spend_source_count: 1,
            exclusions: vec![],
            unresolved_spend_count: 0,
            mixed_unit_spend_count: 0,
            source_digest_mismatch_count: 0,
        };
        let (request_digest, evidence_digest) = snapshot_digests(&request, &evidence, &quality);
        let snapshot_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO company_workflow_economics_snapshots(
                   id,company_id,workflow_id,workflow_version,starts_at,ends_at,as_of,
                   cohort_key,reporting_currency,request_digest,evidence_digest,evidence,quality)
               VALUES($1,$2,$3,'v3',$4,$5,$6,'completed','USD',$7,$8,$9,$10)"#,
        )
        .bind(snapshot_id)
        .bind(company_id)
        .bind(workflow_id)
        .bind(request.starts_at)
        .bind(request.ends_at)
        .bind(request.as_of)
        .bind(&request_digest)
        .bind(&evidence_digest)
        .bind(SqlxJson(&evidence))
        .bind(SqlxJson(&quality))
        .execute(pool)
        .await
        .unwrap();
        WorkflowEvidenceSnapshot {
            snapshot_id,
            company_id,
            workflow_id,
            workflow_key: request.workflow_key,
            workflow_version: request.workflow_version,
            starts_at: request.starts_at,
            ends_at: request.ends_at,
            as_of: request.as_of,
            cohort_key: request.cohort_key,
            reporting_currency: request.reporting_currency,
            request_digest,
            evidence_digest,
            evidence,
            quality,
        }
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

    #[sqlx::test(migrations = "./migrations")]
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

        let specification: WorkflowEconomicsScenarioSpec =
            serde_json::from_value(ready["workflow_economics"].clone()).unwrap();
        let run = run_new_scenario(
            State(state),
            Path(company_a),
            headers_a,
            Json(ScenarioRequest {
                title: Some("Conversational economics".into()),
                prompt: Some("Confirmed deterministic economics run.".into()),
                scenario_type: Some("workflow_economics".into()),
                source_task_id: Some(task_a),
                assumptions: Some(json!([])),
                data_inputs: Some(json!([])),
                created_by: Some("operator".into()),
                create_tasks: Some(false),
                workflow_economics: Some(specification),
            }),
        )
        .await
        .unwrap()
        .1
         .0;
        assert_eq!(run["run"]["status"], "completed");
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
        assert_eq!(agent_runs, 0);
        assert_eq!(approvals, 0);
    }
}
