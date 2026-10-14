//! Typed Workflow Economics method for the existing Scenario Lab runner.

use super::{db_err, Json, StatusCode};
use crate::company_os::workflow_economics::calculator::fixed_decimal::{FixedDecimal, Rounding};
use crate::company_os::workflow_economics::calculator::{
    calculate, CalculatorRefusal, CalculatorRequest,
};
use crate::company_os::workflow_economics::evidence::{
    load_evidence_snapshot_by_id_tx, WorkflowEvidenceSnapshot,
};
use crate::company_os::workflow_economics::sensitivity::{
    evaluate_sensitivity, FailurePolicy, SensitivityAxis, SensitivityRefusal, SensitivityReport,
    SensitivityRequest,
};
use crate::company_os::workflow_economics::{
    CalculationReceipt, CompletenessGrade, Confidence, ContractRefusal, EconomicInput,
    EvidenceValue, Metric, ProvenanceClass, WorkflowEconomicsContract, FORMULA_VERSION,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

pub(super) const METHOD: &str = "workflow_economics";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct WorkflowEconomicsSensitivitySpec {
    pub axes: Vec<SensitivityAxis>,
    pub failure_policy: FailurePolicy,
    #[serde(default = "default_max_cells")]
    pub max_cells: usize,
    #[serde(default)]
    pub cancel_after_cells: Option<usize>,
}

fn default_max_cells() -> usize {
    200
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct WorkflowEconomicsScenarioSpec {
    pub contract: WorkflowEconomicsContract,
    pub evidence_snapshot_id: Uuid,
    pub evidence_snapshot_digest: String,
    #[serde(default = "default_currency_scale")]
    pub currency_scale: u32,
    #[serde(default)]
    pub sensitivity: Option<WorkflowEconomicsSensitivitySpec>,
}

fn default_currency_scale() -> u32 {
    2
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum EconomicsRunStatus {
    Completed,
    NeedsInput,
    Refused,
}

impl EconomicsRunStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::NeedsInput => "needs_input",
            Self::Refused => "refused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub(super) enum EconomicsRefusal {
    CompanyMismatch,
    SnapshotNotFound,
    SnapshotDigestMismatch,
    MissingEvidence { metrics: Vec<String> },
    Contract { refusal: ContractRefusal },
    Calculator { refusal: CalculatorRefusal },
    Sensitivity { refusal: SensitivityRefusal },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct EconomicsCitation {
    pub source_type: String,
    pub source_id: String,
    pub digest: Option<String>,
    pub as_of: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct EconomicsAnalysis {
    pub status: EconomicsRunStatus,
    pub method: String,
    pub specification: WorkflowEconomicsScenarioSpec,
    pub evidence_snapshot_id: Option<Uuid>,
    pub evidence_snapshot_digest: String,
    pub formula_version: String,
    pub calculator: Option<CalculationReceipt>,
    pub sensitivity: Option<SensitivityReport>,
    pub completeness: CompletenessGrade,
    pub refusals: Vec<EconomicsRefusal>,
    pub citations: Vec<EconomicsCitation>,
    pub report_digest: String,
}

impl EconomicsAnalysis {
    pub(super) fn recommendations(&self) -> Value {
        match self.status {
            EconomicsRunStatus::Completed => json!([{
                "title": "Review deterministic workflow economics",
                "owner": "business-analyst",
                "priority": 2,
                "why": "The cited calculator and threshold receipts are ready for operator review.",
                "authority": "advisory_only"
            }]),
            EconomicsRunStatus::NeedsInput => json!([{
                "title": "Supply missing workflow economics evidence",
                "owner": "operator",
                "priority": 3,
                "why": "The deterministic calculator refused to coerce unknown evidence to zero.",
                "authority": "follow_up_task_only"
            }]),
            EconomicsRunStatus::Refused => json!([{
                "title": "Resolve the typed workflow economics refusal",
                "owner": "operator",
                "priority": 3,
                "why": "The persisted refusal must be corrected before calculation.",
                "authority": "follow_up_task_only"
            }]),
        }
    }

    pub(super) fn summary(&self) -> String {
        match self.status {
            EconomicsRunStatus::Completed => {
                "Deterministic workflow economics calculation completed from cited evidence."
            }
            EconomicsRunStatus::NeedsInput => {
                "Workflow economics needs explicit evidence before calculation."
            }
            EconomicsRunStatus::Refused => {
                "Workflow economics was refused by the typed deterministic boundary."
            }
        }
        .into()
    }

    pub(super) fn markdown(&self, title: &str) -> String {
        let mut lines = vec![
            format!("# Scenario report: {title}"),
            String::new(),
            self.summary(),
            String::new(),
            "## Authoritative deterministic outputs".into(),
        ];
        if let Some(receipt) = &self.calculator {
            lines.push("| Metric | Value | Unit | Formula |".into());
            lines.push("|---|---:|---|---|".into());
            for output in &receipt.outputs {
                let metric = serde_json::to_value(&output.metric)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "output".into());
                let value = match &output.value {
                    EvidenceValue::Known { decimal } => decimal.clone(),
                    EvidenceValue::Unknown { detail, .. } => format!("unknown ({detail})"),
                };
                let unit = serde_json::to_string(&output.unit).unwrap_or_else(|_| "null".into());
                lines.push(format!(
                    "| {metric} | {value} | `{unit}` | {} |",
                    output.explanation.replace('|', "\\|")
                ));
            }
        } else {
            lines.push("No calculator output was produced. Missing inputs and refusals remain authoritative.".into());
        }
        lines.extend([
            String::new(),
            "## Integrity".into(),
            format!("- Method: `{}`", self.method),
            format!("- Formula version: `{}`", self.formula_version),
            format!(
                "- Evidence snapshot digest: `{}`",
                self.evidence_snapshot_digest
            ),
            format!("- Report digest: `{}`", self.report_digest),
            "- Authority: advisory analytics only; cannot approve or dispatch work.".into(),
        ]);
        lines.join("\n")
    }

    pub(super) fn proof(
        &self,
        data_used: Value,
        tasks_created: Value,
        ledger_task_id: Uuid,
    ) -> Value {
        json!({
            "method": self.method,
            "assumptions": self.specification,
            "authoritative_calculation": self,
            "narrative": {
                "summary": self.summary(),
                "numeric_authority": false
            },
            "data_used": data_used,
            "recommendations": self.recommendations(),
            "tasks_created": tasks_created,
            "ledger_task_id": ledger_task_id,
            "authority": {
                "analytics_only": true,
                "can_approve": false,
                "can_dispatch": false,
                "can_mutate_operational_inputs": false
            }
        })
    }

    pub(super) fn timeline(
        &self,
        prompt: &str,
        source_task_id: Option<Uuid>,
        task_count: usize,
    ) -> Value {
        json!([
            {
                "code": "intent_captured",
                "label": "Economics intent captured",
                "detail": super::truncate(prompt, 220)
            },
            {
                "code": "evidence_snapshot_bound",
                "label": "Immutable evidence snapshot bound",
                "detail": self.evidence_snapshot_digest
            },
            {
                "code": "deterministic_calculation_recorded",
                "label": "Deterministic calculation recorded",
                "detail": self.calculator.as_ref().map(|value| value.output_digest.clone())
            },
            {
                "code": "ledger_linked",
                "label": "Task ledger linked",
                "detail": source_task_id.map(|id| id.to_string())
            },
            {
                "code": "follow_up_tasks_recorded",
                "label": "Governed follow-up work recorded",
                "detail": {"task_count": task_count}
            },
            {
                "code": "report_saved",
                "label": "Cited economics report saved",
                "detail": self.report_digest
            }
        ])
    }

    pub(super) fn receipt(&self, scenario_id: Uuid, run_id: Uuid, task_id: Uuid) -> Value {
        json!({
            "kind": "company_scenario_run",
            "method": self.method,
            "scenario_id": scenario_id,
            "run_id": run_id,
            "task_id": task_id,
            "formula_version": self.formula_version,
            "evidence_snapshot_digest": self.evidence_snapshot_digest,
            "calculator_input_digest": self.calculator.as_ref().map(|value| &value.input_digest),
            "calculator_output_digest": self.calculator.as_ref().map(|value| &value.output_digest),
            "sensitivity_output_digest": self.sensitivity.as_ref().map(|value| &value.output_digest),
            "report_digest": self.report_digest,
            "completeness": self.completeness,
            "status": self.status,
            "calculation_authority": "deterministic_engine",
            "can_approve": false,
            "can_dispatch": false
        })
    }
}

pub(super) async fn prepare_analysis_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scenario_key: &str,
    specification: &WorkflowEconomicsScenarioSpec,
    calculated_at: DateTime<Utc>,
) -> Result<EconomicsAnalysis, (StatusCode, Json<Value>)> {
    let assessment = match specification.contract.validate() {
        Ok(assessment) => assessment,
        Err(refusal) => {
            return Ok(finalize_analysis(
                specification,
                None,
                CompletenessGrade::Insufficient,
                EconomicsRunStatus::Refused,
                vec![EconomicsRefusal::Contract { refusal }],
                None,
                None,
            ));
        }
    };
    if specification.contract.identity.company_id != company_id {
        return Ok(finalize_analysis(
            specification,
            None,
            assessment.completeness,
            EconomicsRunStatus::Refused,
            vec![EconomicsRefusal::CompanyMismatch],
            None,
            None,
        ));
    }
    let snapshot =
        load_evidence_snapshot_by_id_tx(tx, company_id, specification.evidence_snapshot_id)
            .await
            .map_err(|error| db_err("scenario_lab.economics.snapshot", error))?;
    let Some(snapshot) = snapshot else {
        return Ok(finalize_analysis(
            specification,
            None,
            assessment.completeness,
            EconomicsRunStatus::Refused,
            vec![EconomicsRefusal::SnapshotNotFound],
            None,
            None,
        ));
    };
    if snapshot.evidence_digest != specification.evidence_snapshot_digest {
        return Ok(finalize_analysis(
            specification,
            Some(&snapshot),
            assessment.completeness,
            EconomicsRunStatus::Refused,
            vec![EconomicsRefusal::SnapshotDigestMismatch],
            None,
            None,
        ));
    }
    // Trust boundary: quarantine caller-claimed provenance before anything is
    // graded, calculated, or persisted, and re-assess the sanitized contract
    // so completeness reflects server-verifiable evidence only.
    let specification = match quarantine_caller_provenance(specification, &snapshot) {
        Ok(sanitized) => sanitized,
        Err(refusal) => {
            return Ok(finalize_analysis(
                specification,
                Some(&snapshot),
                assessment.completeness,
                EconomicsRunStatus::Refused,
                vec![EconomicsRefusal::Contract { refusal }],
                None,
                None,
            ));
        }
    };
    let specification = &specification;
    let assessment = match specification.contract.validate() {
        Ok(assessment) => assessment,
        Err(refusal) => {
            return Ok(finalize_analysis(
                specification,
                Some(&snapshot),
                CompletenessGrade::Insufficient,
                EconomicsRunStatus::Refused,
                vec![EconomicsRefusal::Contract { refusal }],
                None,
                None,
            ));
        }
    };
    if !assessment.missing_or_unknown.is_empty() {
        return Ok(finalize_analysis(
            specification,
            Some(&snapshot),
            assessment.completeness,
            EconomicsRunStatus::NeedsInput,
            vec![EconomicsRefusal::MissingEvidence {
                metrics: assessment
                    .missing_or_unknown
                    .iter()
                    .map(|metric| format!("{metric:?}"))
                    .collect(),
            }],
            None,
            None,
        ));
    }
    let calculator = match calculate(&CalculatorRequest {
        contract: &specification.contract,
        evidence_snapshot: &snapshot,
        scenario_key,
        calculated_at,
        currency_scale: specification.currency_scale,
    }) {
        Ok(receipt) => receipt,
        Err(refusal) => {
            return Ok(finalize_analysis(
                specification,
                Some(&snapshot),
                assessment.completeness,
                EconomicsRunStatus::Refused,
                vec![EconomicsRefusal::Calculator { refusal }],
                None,
                None,
            ));
        }
    };
    let sensitivity = if let Some(sensitivity) = &specification.sensitivity {
        match evaluate_sensitivity(&SensitivityRequest {
            contract: &specification.contract,
            evidence_snapshot: &snapshot,
            scenario_key,
            axes: sensitivity.axes.clone(),
            failure_policy: sensitivity.failure_policy.clone(),
            currency_scale: specification.currency_scale,
            max_cells: sensitivity.max_cells,
            cancel_after_cells: sensitivity.cancel_after_cells,
            calculated_at,
        }) {
            Ok(report) => Some(report),
            Err(refusal) => {
                return Ok(finalize_analysis(
                    specification,
                    Some(&snapshot),
                    assessment.completeness,
                    EconomicsRunStatus::Refused,
                    vec![EconomicsRefusal::Sensitivity { refusal }],
                    Some(calculator),
                    None,
                ));
            }
        }
    } else {
        None
    };
    Ok(finalize_analysis(
        specification,
        Some(&snapshot),
        assessment.completeness,
        EconomicsRunStatus::Completed,
        Vec::new(),
        Some(calculator),
        sensitivity,
    ))
}

/// The one server-verifiable observed volume for a cited snapshot. Shared with
/// the conversational resolver so a caller-claimed observed volume is checked
/// against exactly the value the server itself would derive.
pub(super) fn snapshot_observed_volume(snapshot: &WorkflowEvidenceSnapshot) -> String {
    snapshot.evidence.attempted_runs.to_string()
}

/// The one server-verifiable derived spend-per-workflow for a cited snapshot,
/// or `None` when the snapshot's spend attribution cannot support a derived
/// claim. Shared with the conversational resolver for the same reason as
/// [`snapshot_observed_volume`].
pub(super) fn snapshot_derived_spend(snapshot: &WorkflowEvidenceSnapshot) -> Option<String> {
    if snapshot.evidence.attempted_runs == 0
        || snapshot.evidence.spend.is_empty()
        || snapshot.quality.unresolved_spend_count > 0
        || snapshot.quality.mixed_unit_spend_count > 0
        || snapshot.quality.source_digest_mismatch_count > 0
    {
        return None;
    }
    let mut total = FixedDecimal::ZERO;
    for spend in &snapshot.evidence.spend {
        if !spend
            .currency
            .eq_ignore_ascii_case(&snapshot.reporting_currency)
        {
            return None;
        }
        total = total
            .checked_add(FixedDecimal::parse(&spend.amount)?)
            .ok()?;
    }
    total
        .checked_div(
            FixedDecimal::from_u64(snapshot.evidence.attempted_runs),
            6,
            Rounding::HalfEven,
        )
        .ok()
        .map(|value| value.canonical_string())
}

/// Persistence trust boundary for caller-supplied contracts (6jr.10 review
/// finding I-3): `observed`/`derived` provenance and `verified` confidence are
/// kept only when this server can verify the claim against the cited snapshot.
/// Every other claim is quarantined to operator-supplied authority, and a
/// value that contradicts its claimed snapshot source is refused outright, so
/// a persisted `complete_observed` grade always reflects server-verifiable
/// evidence rather than caller assertion.
fn quarantine_caller_provenance(
    specification: &WorkflowEconomicsScenarioSpec,
    snapshot: &WorkflowEvidenceSnapshot,
) -> Result<WorkflowEconomicsScenarioSpec, ContractRefusal> {
    let mut sanitized = specification.clone();
    let snapshot_source = snapshot.snapshot_id.to_string();
    for input in &mut sanitized.contract.inputs {
        let quarantine = |input: &mut EconomicInput| {
            input.source.provenance = ProvenanceClass::OperatorSupplied;
            input.source.derivation = None;
            if input.confidence == Confidence::Verified {
                input.confidence = Confidence::High;
            }
        };
        match input.source.provenance {
            ProvenanceClass::Observed => {
                let snapshot_bound = input.source.source_type == "workflow_evidence_snapshot"
                    && input.source.source_id == snapshot_source
                    && input.metric == Metric::WorkflowVolume;
                if snapshot_bound {
                    let expected = snapshot_observed_volume(snapshot);
                    let matches = matches!(
                        &input.value,
                        EvidenceValue::Known { decimal } if *decimal == expected
                    );
                    if !matches {
                        return Err(ContractRefusal::InvalidSource {
                            metric: input.metric.clone(),
                            detail: "claimed observed volume does not match the cited snapshot"
                                .into(),
                        });
                    }
                } else {
                    quarantine(input);
                }
            }
            ProvenanceClass::Derived => {
                let spend_bound = input.source.source_type == "workflow_evidence_snapshot_spend"
                    && input.source.source_id == snapshot_source
                    && input.metric == Metric::VariableCostPerWorkflow;
                if spend_bound {
                    let expected = snapshot_derived_spend(snapshot);
                    let matches = matches!(
                        (&input.value, &expected),
                        (EvidenceValue::Known { decimal }, Some(value)) if decimal == value
                    );
                    if !matches {
                        return Err(ContractRefusal::InvalidSource {
                            metric: input.metric.clone(),
                            detail:
                                "claimed derived spend does not match the cited snapshot's attribution"
                                    .into(),
                        });
                    }
                } else {
                    quarantine(input);
                }
            }
            ProvenanceClass::OperatorSupplied | ProvenanceClass::Estimated => {
                if input.confidence == Confidence::Verified {
                    input.confidence = Confidence::High;
                }
            }
        }
    }
    Ok(sanitized)
}

#[allow(clippy::too_many_arguments)]
fn finalize_analysis(
    specification: &WorkflowEconomicsScenarioSpec,
    snapshot: Option<&WorkflowEvidenceSnapshot>,
    completeness: CompletenessGrade,
    status: EconomicsRunStatus,
    refusals: Vec<EconomicsRefusal>,
    calculator: Option<CalculationReceipt>,
    sensitivity: Option<SensitivityReport>,
) -> EconomicsAnalysis {
    let citations = citations(snapshot, calculator.as_ref());
    let report_digest = digest(&(
        METHOD,
        &status,
        specification,
        FORMULA_VERSION,
        calculator.as_ref().map(|value| &value.input_digest),
        calculator.as_ref().map(|value| &value.output_digest),
        sensitivity.as_ref().map(|value| &value.output_digest),
        &completeness,
        &refusals,
        &citations,
    ));
    EconomicsAnalysis {
        status,
        method: METHOD.into(),
        specification: specification.clone(),
        evidence_snapshot_id: snapshot.map(|value| value.snapshot_id),
        // This is the CLAIMED digest from the caller's specification. On a
        // refused run (e.g. SnapshotDigestMismatch) it deliberately preserves
        // the wrong claim beside the real snapshot id as the refusal record;
        // on a completed run the digest check above proves it matches.
        evidence_snapshot_digest: specification.evidence_snapshot_digest.clone(),
        formula_version: FORMULA_VERSION.into(),
        calculator,
        sensitivity,
        completeness,
        refusals,
        citations,
        report_digest,
    }
}

fn citations(
    snapshot: Option<&WorkflowEvidenceSnapshot>,
    calculator: Option<&CalculationReceipt>,
) -> Vec<EconomicsCitation> {
    let mut citations = Vec::new();
    if let Some(snapshot) = snapshot {
        citations.push(EconomicsCitation {
            source_type: "workflow_evidence_snapshot".into(),
            source_id: snapshot.snapshot_id.to_string(),
            digest: Some(snapshot.evidence_digest.clone()),
            as_of: snapshot.as_of,
        });
    }
    let mut sources = BTreeSet::new();
    if let Some(calculator) = calculator {
        for output in &calculator.outputs {
            sources.extend(output.derivation.input_source_ids.iter().cloned());
        }
        for source_id in sources {
            citations.push(EconomicsCitation {
                source_type: "calculator_input".into(),
                source_id,
                digest: Some(calculator.input_digest.clone()),
                as_of: calculator.observation_as_of,
            });
        }
    }
    citations
}

pub(super) async fn persist_analysis_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scenario_id: Uuid,
    scenario_run_id: Uuid,
    analysis: &EconomicsAnalysis,
) -> Result<(), (StatusCode, Json<Value>)> {
    let specification = serde_json::to_value(&analysis.specification)
        .map_err(|error| db_err("scenario_lab.economics.serialize_spec", error))?;
    let calculator = analysis
        .calculator
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| db_err("scenario_lab.economics.serialize_calculator", error))?;
    let sensitivity = analysis
        .sensitivity
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| db_err("scenario_lab.economics.serialize_sensitivity", error))?;
    sqlx::query(
        r#"INSERT INTO company_scenario_workflow_economics_runs(
               scenario_run_id,company_id,scenario_id,evidence_snapshot_id,method,status,
               specification,evidence_snapshot_digest,formula_version,
               calculator_input_digest,calculator_output_digest,calculator_output,
               sensitivity_output,completeness,refusals,citations,report_digest)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)"#,
    )
    .bind(scenario_run_id)
    .bind(company_id)
    .bind(scenario_id)
    .bind(analysis.evidence_snapshot_id)
    .bind(&analysis.method)
    .bind(analysis.status.as_str())
    .bind(SqlxJson(specification))
    .bind(&analysis.evidence_snapshot_digest)
    .bind(&analysis.formula_version)
    .bind(
        analysis
            .calculator
            .as_ref()
            .map(|value| &value.input_digest),
    )
    .bind(
        analysis
            .calculator
            .as_ref()
            .map(|value| &value.output_digest),
    )
    .bind(calculator.map(SqlxJson))
    .bind(sensitivity.map(SqlxJson))
    .bind(completeness_name(&analysis.completeness))
    .bind(SqlxJson(json!(analysis.refusals)))
    .bind(SqlxJson(json!(analysis.citations)))
    .bind(&analysis.report_digest)
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("scenario_lab.economics.persist", error))?;
    Ok(())
}

fn completeness_name(value: &CompletenessGrade) -> &'static str {
    match value {
        CompletenessGrade::CompleteObserved => "complete_observed",
        CompletenessGrade::CompleteWithAssumptions => "complete_with_assumptions",
        CompletenessGrade::Partial => "partial",
        CompletenessGrade::Insufficient => "insufficient",
    }
}

fn digest<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).expect("economics analysis values serialize");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::scenario_lab::{
        run_existing_scenario, run_new_scenario, ScenarioRequest,
    };
    use crate::company_os::workflow_economics::evidence::{
        materialize_evidence_snapshot, EvidenceSnapshotRequest,
    };
    use crate::company_os::workflow_economics::{
        CohortDefinition, Confidence, EconomicInput, EvidenceSource, Metric, ObservationWindow,
        ProvenanceClass, Unit, UnknownReason, WorkflowIdentity, CONTRACT_VERSION,
    };
    use crate::console::ConsoleState;
    use axum::extract::{Path, State};
    use axum::http::HeaderMap;
    use chrono::TimeZone;
    use sqlx::{postgres::PgPoolOptions, PgPool};
    use std::path::PathBuf;

    fn ts(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 7, day, 0, 0, 0).unwrap()
    }

    async fn insert_company(pool: &PgPool, suffix: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(format!("scenario-economics-{suffix}-{}", Uuid::new_v4()))
            .bind(format!("Scenario economics {suffix}"))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn headers(pool: &PgPool, company_id: Uuid, suffix: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,$2,'owner') RETURNING id",
        )
        .bind(company_id)
        .bind(format!("economics-operator-{suffix}"))
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsm_principal_economics_{suffix}_{}", Uuid::new_v4());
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

    async fn insert_workflow(pool: &PgPool, company_id: Uuid, key: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,$2,'Economics workflow') RETURNING id",
        )
        .bind(company_id)
        .bind(key)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn persist_snapshot(
        pool: &PgPool,
        company_id: Uuid,
        workflow_id: Uuid,
        as_of: DateTime<Utc>,
        successful_runs: u64,
    ) -> WorkflowEvidenceSnapshot {
        // The grounding trigger (migration 20260730040000) refuses fabricated
        // snapshots, so seed real settled runs and materialize through the
        // production path instead of minting evidence.
        use crate::company_os::workflow_economics::evidence::test_support;
        for index in 0..successful_runs {
            let sequence = test_support::next_lineage_sequence(pool, company_id).await;
            test_support::seed_settled_workflow_run(
                pool,
                company_id,
                workflow_id,
                "v3",
                sequence,
                ts(20) + chrono::Duration::seconds(index as i64),
            )
            .await;
        }
        let request = EvidenceSnapshotRequest {
            company_id,
            workflow_key: "invoice_reconciliation".into(),
            workflow_version: "v3".into(),
            starts_at: ts(1),
            ends_at: ts(28),
            as_of,
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
        };
        materialize_evidence_snapshot(pool, &request)
            .await
            .expect("seeded snapshot materializes")
    }
    fn known(metric: Metric, decimal: &str, unit: Unit, source_id: &str) -> EconomicInput {
        EconomicInput {
            metric,
            value: EvidenceValue::Known {
                decimal: decimal.into(),
            },
            unit,
            source: EvidenceSource {
                provenance: ProvenanceClass::Observed,
                source_type: "test_fixture".into(),
                source_id: source_id.into(),
                derivation: None,
            },
            as_of: ts(28),
            confidence: Confidence::Verified,
        }
    }

    fn contract(
        company_id: Uuid,
        snapshot: &WorkflowEvidenceSnapshot,
    ) -> WorkflowEconomicsContract {
        let money = || Unit::Money {
            currency: "USD".into(),
        };
        WorkflowEconomicsContract {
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
                cohort: CohortDefinition::CompletedRuns,
            },
            reporting_currency: "USD".into(),
            inputs: vec![
                known(
                    Metric::WorkflowVolume,
                    "1",
                    Unit::Count {
                        entity: "workflow".into(),
                    },
                    "snapshot:volume",
                ),
                known(
                    Metric::CustomerValuePerWorkflow,
                    "10",
                    money(),
                    "contract:value",
                ),
                known(
                    Metric::VariableCostPerWorkflow,
                    "2",
                    money(),
                    "snapshot:spend",
                ),
                known(Metric::FixedCostPerWindow, "1", money(), "allocation:fixed"),
                known(
                    Metric::ActiveHumanReviewSecondsPerWorkflow,
                    "60",
                    Unit::Seconds,
                    "review:active",
                ),
                known(
                    Metric::LoadedHumanLaborCostPerHour,
                    "60",
                    money(),
                    "assumption:labor-rate",
                ),
            ],
        }
    }

    fn specification(
        company_id: Uuid,
        snapshot: &WorkflowEvidenceSnapshot,
    ) -> WorkflowEconomicsScenarioSpec {
        WorkflowEconomicsScenarioSpec {
            contract: contract(company_id, snapshot),
            evidence_snapshot_id: snapshot.snapshot_id,
            evidence_snapshot_digest: snapshot.evidence_digest.clone(),
            currency_scale: 2,
            sensitivity: None,
        }
    }

    fn body(
        specification: WorkflowEconomicsScenarioSpec,
        source_task_id: Uuid,
        confirmation_nonce: String,
    ) -> ScenarioRequest {
        ScenarioRequest {
            title: Some("Invoice reconciliation economics".into()),
            prompt: Some("Stress test the invoice reconciliation workflow economics.".into()),
            scenario_type: Some(METHOD.into()),
            source_task_id: Some(source_task_id),
            assumptions: Some(json!([])),
            data_inputs: Some(json!([])),
            created_by: Some("operator".into()),
            create_tasks: Some(false),
            workflow_economics: Some(specification),
            confirmation_nonce: Some(confirmation_nonce),
        }
    }

    fn rerun_body(specification: Option<WorkflowEconomicsScenarioSpec>) -> ScenarioRequest {
        ScenarioRequest {
            title: None,
            prompt: None,
            scenario_type: None,
            source_task_id: None,
            assumptions: None,
            data_inputs: None,
            created_by: Some("operator".into()),
            create_tasks: Some(false),
            workflow_economics: specification,
            confirmation_nonce: None,
        }
    }

    async fn insert_task(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,state,display_number)
               VALUES($1,'Economics run','open',
                      (SELECT COALESCE(MAX(display_number),0)+1 FROM tasks WHERE company_id=$1))
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn issue_nonce(
        pool: &PgPool,
        company_id: Uuid,
        source_task_id: Uuid,
        specification: &WorkflowEconomicsScenarioSpec,
    ) -> String {
        let mut tx = pool.begin().await.unwrap();
        let nonce = super::super::economics_conversation::issue_confirmation_nonce_tx(
            &mut tx,
            company_id,
            source_task_id,
            specification,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        nonce
    }

    /// Request body carrying a real cross-turn confirmation: a task plus a
    /// server-issued nonce bound to exactly this specification.
    async fn confirmed_body(
        pool: &PgPool,
        company_id: Uuid,
        specification: WorkflowEconomicsScenarioSpec,
    ) -> ScenarioRequest {
        let source_task_id = insert_task(pool, company_id).await;
        let nonce = issue_nonce(pool, company_id, source_task_id, &specification).await;
        body(specification, source_task_id, nonce)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn completed_run_replays_persisted_receipts_and_numeric_markdown_exactly(pool: PgPool) {
        let company_id = insert_company(&pool, "replay").await;
        let workflow_id = insert_workflow(&pool, company_id, "invoice_reconciliation").await;
        let snapshot = persist_snapshot(&pool, company_id, workflow_id, ts(29), 1).await;
        let spec = specification(company_id, &snapshot);
        let auth = headers(&pool, company_id, "replay").await;
        let state = ConsoleState::new(
            PathBuf::from("/tmp/hsm-scenario-economics-replay"),
            Some(pool.clone()),
        );

        let first = run_new_scenario(
            State(state.clone()),
            Path(company_id),
            auth.clone(),
            Json(confirmed_body(&pool, company_id, spec.clone()).await),
        )
        .await
        .expect("completed economics scenario")
        .1
         .0;
        assert_eq!(first["run"]["status"], "completed");
        assert_eq!(first["run"]["method"], METHOD);
        assert_eq!(first["proof"]["authority"]["analytics_only"], true);
        assert_eq!(first["proof"]["authority"]["can_approve"], false);
        assert_eq!(first["proof"]["authority"]["can_dispatch"], false);
        assert_eq!(
            first["proof"]["authority"]["can_mutate_operational_inputs"],
            false
        );
        let economics = &first["run"]["workflow_economics"];
        assert_eq!(economics["formula_version"], FORMULA_VERSION);
        assert_eq!(
            economics["evidence_snapshot_digest"],
            snapshot.evidence_digest
        );
        let markdown = first["report"]["markdown"].as_str().unwrap();
        for output in economics["calculator_output"]["outputs"]
            .as_array()
            .unwrap()
        {
            if let Some(decimal) = output["value"]["decimal"].as_str() {
                let metric = output["metric"].as_str().unwrap();
                assert!(
                    markdown.contains(&format!("| {metric} | {decimal} |")),
                    "markdown must quote calculator field {metric}={decimal}"
                );
            }
        }

        // A later snapshot is new evidence, never a rewrite of the bound snapshot.
        let _future_snapshot = persist_snapshot(&pool, company_id, workflow_id, ts(30), 2).await;
        let scenario_id = Uuid::parse_str(first["scenario"]["id"].as_str().unwrap()).unwrap();
        let source_task_id =
            Uuid::parse_str(first["proof"]["ledger_task_id"].as_str().unwrap()).unwrap();
        let replay_nonce = issue_nonce(&pool, company_id, source_task_id, &spec).await;
        let mut replay_request = rerun_body(None);
        replay_request.source_task_id = Some(source_task_id);
        replay_request.confirmation_nonce = Some(replay_nonce);
        let replay = run_existing_scenario(
            State(state.clone()),
            Path((company_id, scenario_id)),
            auth.clone(),
            Json(replay_request),
        )
        .await
        .expect("persisted scenario replays")
        .0;
        assert_eq!(
            replay["run"]["workflow_economics"]["evidence_snapshot_digest"],
            economics["evidence_snapshot_digest"]
        );
        assert_eq!(
            replay["run"]["workflow_economics"]["calculator_input_digest"],
            economics["calculator_input_digest"]
        );
        assert_eq!(
            replay["run"]["workflow_economics"]["calculator_output_digest"],
            economics["calculator_output_digest"]
        );
        assert_eq!(
            replay["run"]["workflow_economics"]["report_digest"],
            economics["report_digest"]
        );
        assert_eq!(replay["report"]["markdown"], first["report"]["markdown"]);

        let mut changed = spec;
        changed.contract.inputs[0].value = EvidenceValue::Known {
            decimal: "2".into(),
        };
        let override_attempt = run_existing_scenario(
            State(state),
            Path((company_id, scenario_id)),
            auth,
            Json(rerun_body(Some(changed))),
        )
        .await;
        assert!(matches!(
            override_attempt,
            Err((StatusCode::BAD_REQUEST, _))
        ));

        let agent_runs: i64 =
            sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let approvals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_approval_requests WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // The seeded evidence lineage legitimately contains settled agent runs;
        // the scenario/economics path itself must not have created any more,
        // and must never create approvals.
        let seeded_runs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND status='success' AND finished_at IS NOT NULL",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            agent_runs, seeded_runs,
            "economics runs must not create execution runs"
        );
        assert_eq!(approvals, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn missing_and_mismatched_inputs_persist_typed_non_numeric_outcomes(pool: PgPool) {
        let company_a = insert_company(&pool, "refusal-a").await;
        let company_b = insert_company(&pool, "refusal-b").await;
        let workflow_a = insert_workflow(&pool, company_a, "invoice_reconciliation").await;
        let workflow_b = insert_workflow(&pool, company_b, "invoice_reconciliation").await;
        let snapshot_a = persist_snapshot(&pool, company_a, workflow_a, ts(29), 1).await;
        let snapshot_b = persist_snapshot(&pool, company_b, workflow_b, ts(29), 1).await;
        let auth_a = headers(&pool, company_a, "refusal-a").await;
        let auth_b = headers(&pool, company_b, "refusal-b").await;
        let state = ConsoleState::new(
            PathBuf::from("/tmp/hsm-scenario-economics-refusal"),
            Some(pool.clone()),
        );

        let mut missing = specification(company_a, &snapshot_a);
        let variable_cost = missing
            .contract
            .inputs
            .iter_mut()
            .find(|input| input.metric == Metric::VariableCostPerWorkflow)
            .unwrap();
        variable_cost.value = EvidenceValue::Unknown {
            reason: UnknownReason::NotObserved,
            detail: "spend receipts have not settled".into(),
        };
        let needs_input = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            auth_a.clone(),
            Json(confirmed_body(&pool, company_a, missing).await),
        )
        .await
        .expect("missing evidence is a persisted outcome")
        .1
         .0;
        assert_eq!(needs_input["run"]["status"], "needs_input");
        assert!(needs_input["run"]["workflow_economics"]["calculator_output"].is_null());
        assert_eq!(
            needs_input["run"]["workflow_economics"]["refusals"][0]["code"],
            "missing_evidence"
        );

        let mut wrong_digest = specification(company_a, &snapshot_a);
        wrong_digest.evidence_snapshot_digest = format!("sha256:{}", "0".repeat(64));
        let refused_digest = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            auth_a.clone(),
            Json(confirmed_body(&pool, company_a, wrong_digest).await),
        )
        .await
        .expect("digest mismatch is a persisted refusal")
        .1
         .0;
        assert_eq!(refused_digest["run"]["status"], "refused");
        assert_eq!(
            refused_digest["run"]["workflow_economics"]["refusals"][0]["code"],
            "snapshot_digest_mismatch"
        );

        let wrong_company = specification(company_b, &snapshot_b);
        let refused_company = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            auth_a,
            Json(confirmed_body(&pool, company_a, wrong_company).await),
        )
        .await
        .expect("company mismatch is a persisted refusal")
        .1
         .0;
        assert_eq!(refused_company["run"]["status"], "refused");
        assert_eq!(
            refused_company["run"]["workflow_economics"]["refusals"][0]["code"],
            "company_mismatch"
        );

        let completed_b = run_new_scenario(
            State(state),
            Path(company_b),
            auth_b,
            Json(confirmed_body(&pool, company_b, specification(company_b, &snapshot_b)).await),
        )
        .await
        .expect("second tenant has its own result")
        .1
         .0;
        assert_eq!(completed_b["run"]["status"], "completed");

        let run_id = Uuid::parse_str(
            needs_input["run"]["workflow_economics"]["scenario_run_id"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mutation = sqlx::query(
            "UPDATE company_scenario_workflow_economics_runs SET status='completed' WHERE scenario_run_id=$1",
        )
        .bind(run_id)
        .execute(&pool)
        .await;
        assert!(
            mutation.is_err(),
            "economics result ledger must be append-only"
        );

        let mut runtime = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *runtime)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_a)
            .execute(&mut *runtime)
            .await
            .unwrap();
        let visible_a: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_scenario_workflow_economics_runs WHERE company_id=$1",
        )
        .bind(company_a)
        .fetch_one(&mut *runtime)
        .await
        .unwrap();
        let visible_b: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_scenario_workflow_economics_runs WHERE company_id=$1",
        )
        .bind(company_b)
        .fetch_one(&mut *runtime)
        .await
        .unwrap();
        assert_eq!(visible_a, 3);
        assert_eq!(visible_b, 0);
        runtime.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_role_persist_requires_signed_tenant_context(pool: PgPool) {
        let company_id = insert_company(&pool, "runtime-role-persist").await;
        let workflow_id = insert_workflow(&pool, company_id, "invoice_reconciliation").await;
        let snapshot = persist_snapshot(&pool, company_id, workflow_id, ts(29), 1).await;
        let auth = headers(&pool, company_id, "runtime-role-persist").await;
        let request = confirmed_body(&pool, company_id, specification(company_id, &snapshot)).await;

        // Mirror the locked-down production connection: every checked-out
        // connection assumes hsm_company_runtime before the Scenario Lab
        // handler owns and initializes its transaction.
        let runtime_pool = PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .expect("connect runtime-role pool");

        // Validate the test harness before exercising the handler: the
        // production role is active, and the legacy one-GUC setup is invisible
        // to the signed RLS accessor.
        let mut unsigned = runtime_pool.begin().await.unwrap();
        let current_role: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(&mut *unsigned)
            .await
            .unwrap();
        assert_eq!(current_role, "hsm_company_runtime");
        // Deliberately install only the legacy unsigned GUC here: the
        // database accessor must reject it, proving a caller cannot spoof a
        // signed tenant context without company_set_tenant_context().
        sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
            .bind(company_id.to_string())
            .execute(&mut *unsigned)
            .await
            .unwrap();
        let unsigned_tenant: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
            .fetch_one(&mut *unsigned)
            .await
            .unwrap();
        assert_eq!(unsigned_tenant, None);
        unsigned.rollback().await.unwrap();

        let state = ConsoleState::new(
            PathBuf::from("/tmp/hsm-scenario-economics-runtime-role"),
            Some(runtime_pool.clone()),
        );

        let response = run_new_scenario(State(state), Path(company_id), auth, Json(request))
            .await
            .expect("runtime role persists through the production economics path")
            .1
             .0;
        assert_eq!(response["run"]["status"], "completed");

        let mut tenant_tx =
            company_os_core::database::begin_tenant_transaction(&runtime_pool, company_id)
                .await
                .expect("runtime tenant transaction");
        let persisted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_scenario_workflow_economics_runs WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&mut *tenant_tx)
        .await
        .expect("runtime role reads persisted economics result");
        assert_eq!(persisted, 1);
        tenant_tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stolen_snapshot_citation_and_future_evidence_are_refused(pool: PgPool) {
        let company_a = insert_company(&pool, "lineage-a").await;
        let company_b = insert_company(&pool, "lineage-b").await;
        let workflow_a = insert_workflow(&pool, company_a, "invoice_reconciliation").await;
        let workflow_b = insert_workflow(&pool, company_b, "invoice_reconciliation").await;
        let snapshot_a = persist_snapshot(&pool, company_a, workflow_a, ts(29), 1).await;
        let snapshot_b = persist_snapshot(&pool, company_b, workflow_b, ts(29), 1).await;
        let auth_a = headers(&pool, company_a, "lineage-a").await;
        let state = ConsoleState::new(
            PathBuf::from("/tmp/hsm-scenario-economics-lineage"),
            Some(pool.clone()),
        );

        // Lineage attack: company A's own identity citing company B's snapshot
        // id and digest. The tenant-scoped snapshot load must not find it, and
        // the refusal must persist without any calculator output.
        let stolen = specification(company_a, &snapshot_b);
        let refused_citation = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            auth_a.clone(),
            Json(confirmed_body(&pool, company_a, stolen).await),
        )
        .await
        .expect("a stolen snapshot citation is a persisted refusal")
        .1
         .0;
        assert_eq!(refused_citation["run"]["status"], "refused");
        assert_eq!(
            refused_citation["run"]["workflow_economics"]["refusals"][0]["code"],
            "snapshot_not_found"
        );
        assert!(refused_citation["run"]["workflow_economics"]["calculator_output"].is_null());

        // Future-data attack: an input observed after the contract's as-of
        // boundary must be refused by the typed contract, not silently used.
        let mut future = specification(company_a, &snapshot_a);
        let value = future
            .contract
            .inputs
            .iter_mut()
            .find(|input| input.metric == Metric::CustomerValuePerWorkflow)
            .unwrap();
        value.as_of = ts(30);
        let refused_future = run_new_scenario(
            State(state.clone()),
            Path(company_a),
            auth_a.clone(),
            Json(confirmed_body(&pool, company_a, future).await),
        )
        .await
        .expect("future-dated evidence is a persisted refusal")
        .1
         .0;
        assert_eq!(refused_future["run"]["status"], "refused");
        let refusal = &refused_future["run"]["workflow_economics"]["refusals"][0];
        assert_eq!(refusal["code"], "contract");
        assert_eq!(refusal["refusal"]["code"], "evidence_after_as_of");
        assert_eq!(
            refusal["refusal"]["metric"], "customer_value_per_workflow",
            "the refusal must name the offending metric"
        );
        assert!(refused_future["run"]["workflow_economics"]["calculator_output"].is_null());

        // The untouched specification still calculates, proving the refusals
        // above came from the attacks and not from fixture drift.
        let completed = run_new_scenario(
            State(state),
            Path(company_a),
            auth_a,
            Json(confirmed_body(&pool, company_a, specification(company_a, &snapshot_a)).await),
        )
        .await
        .expect("the honest specification still calculates")
        .1
         .0;
        assert_eq!(completed["run"]["status"], "completed");
    }
}
