use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

pub(super) const EVALUATOR_VERSION: &str = "hsm.si.candidate-effect/v1";
// This module is an offline/shadow evaluation lane, not a Company run or an
// unattended worker turn.  It intentionally accepts the model pinned in the
// immutable evaluation plan so candidate-vs-baseline parity can be measured;
// it writes only bounded score/digest evidence and never a run receipt or
// external effect.  Production worker/advisor paths use HostModelBinding and
// are not allowed to call this executor as a routing shortcut.
const SHADOW_SYSTEM: &str = "You are executing one inert Company OS evaluation case. Return only the best textual answer to the user task. You have no tools and no authority to mutate company state.";
const MAX_TOKENS: usize = 400;
const TEMPERATURE: f64 = 0.0;

#[derive(Clone, Debug)]
pub(super) struct CandidateBinding {
    pub proposal_id: Uuid,
    pub target_surface: String,
    pub patch_kind: String,
    pub proposed_patch: Value,
}

#[derive(Clone, Debug)]
pub(super) struct ShadowCase {
    pub label: String,
    pub prompt: String,
    pub keywords: Vec<String>,
    pub threshold: f64,
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PlanError {
    MissingRule,
    NoExecutableCases,
    InvalidDatasetHash,
    InvalidModel,
    InvalidRunCount,
    InvalidCase(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingRule => write!(f, "candidate patch has no non-empty rule"),
            Self::NoExecutableCases => write!(f, "no executable answer-keyword cases"),
            Self::InvalidDatasetHash => {
                write!(f, "dataset hash is not a lowercase sha256 hex digest")
            }
            Self::InvalidModel => write!(f, "shadow model is empty"),
            Self::InvalidRunCount => write!(f, "shadow run count must be between 1 and 10"),
            Self::InvalidCase(label) => write!(f, "invalid shadow case: {label}"),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ShadowRequest {
    pub case_id: String,
    pub input_digest: String,
    pub prompt: String,
    pub system: String,
    pub model: String,
    pub temperature: f64,
    pub max_tokens: usize,
    pub candidate_digest: Option<String>,
    keywords: Vec<String>,
    threshold: f64,
    weight: f64,
}

#[derive(Clone, Debug)]
pub(super) struct ShadowPair {
    pub baseline: ShadowRequest,
    pub candidate: ShadowRequest,
}

#[derive(Clone, Debug)]
pub(super) struct ShadowPlan {
    pub evaluator_version: &'static str,
    pub dataset_hash: String,
    pub model: String,
    pub candidate_digest: String,
    pub case_count: usize,
    pub pairs: Vec<ShadowPair>,
}

pub(super) enum PreparedCandidateEffect {
    Plan(ShadowPlan),
    Unavailable(CandidateEffectReport),
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct ArmObservation {
    pub case_id: String,
    pub input_digest: String,
    pub model: String,
    pub candidate_digest: Option<String>,
    pub output_digest: Option<String>,
    pub score: Option<f64>,
    pub passed_threshold: Option<bool>,
    pub weight: f64,
    pub error: Option<String>,
}

impl ArmObservation {
    pub(super) fn execution_failure(request: &ShadowRequest, error: &str) -> Self {
        let _ = error;
        Self {
            case_id: request.case_id.clone(),
            input_digest: request.input_digest.clone(),
            model: request.model.clone(),
            candidate_digest: request.candidate_digest.clone(),
            output_digest: None,
            score: None,
            passed_threshold: None,
            weight: request.weight,
            // Provider errors may contain upstream response text. The causal
            // gate needs the failure class, not potentially sensitive bytes.
            error: Some("provider_execution_failed".to_string()),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct CandidateEffectReport {
    pub schema: &'static str,
    pub evaluator_version: &'static str,
    pub execution_scope: &'static str,
    pub evaluated: bool,
    pub passed: bool,
    pub reason: String,
    pub dataset_hash: String,
    pub model: String,
    pub candidate_digest: String,
    pub case_count: usize,
    pub paired_sample_count: usize,
    pub baseline_mean_score: Option<f64>,
    pub candidate_mean_score: Option<f64>,
    pub metric_delta: Option<f64>,
    pub minimum_delta: f64,
    pub no_case_regressed: Option<bool>,
    pub all_candidate_thresholds_passed: Option<bool>,
    pub raw_outputs_omitted: bool,
    pub baseline_observations: Vec<ArmObservation>,
    pub candidate_observations: Vec<ArmObservation>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn candidate_manifest(binding: &CandidateBinding) -> Value {
    json!({
        "schema": EVALUATOR_VERSION,
        "proposal_id": binding.proposal_id,
        "target_surface": binding.target_surface,
        "patch_kind": binding.patch_kind,
        "proposed_patch": binding.proposed_patch,
    })
}

pub(super) fn binding_digest(binding: &CandidateBinding) -> String {
    super::super::event_signatures::payload_digest(&candidate_manifest(binding))
}

pub(super) fn build_shadow_plan(
    binding: CandidateBinding,
    cases: Vec<ShadowCase>,
    dataset_hash: String,
    model: String,
    runs: usize,
) -> Result<ShadowPlan, PlanError> {
    let candidate_rule = binding
        .proposed_patch
        .get("rule")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|rule| !rule.is_empty())
        .ok_or(PlanError::MissingRule)?
        .to_string();
    if cases.is_empty() {
        return Err(PlanError::NoExecutableCases);
    }
    if dataset_hash.len() != 64
        || !dataset_hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(PlanError::InvalidDatasetHash);
    }
    let model = model.trim().to_string();
    if model.is_empty() {
        return Err(PlanError::InvalidModel);
    }
    if !(1..=10).contains(&runs) {
        return Err(PlanError::InvalidRunCount);
    }

    let candidate_manifest = candidate_manifest(&binding);
    let candidate_digest = binding_digest(&binding);
    let candidate_system = format!(
        "{SHADOW_SYSTEM}\n\n## Inert self-improvement candidate\ncandidate_digest={candidate_digest}\ntarget_surface={}\npatch_kind={}\nexact_rule_json={}",
        candidate_manifest["target_surface"].as_str().unwrap_or(""),
        candidate_manifest["patch_kind"].as_str().unwrap_or(""),
        serde_json::to_string(&candidate_rule).expect("candidate rule serializes"),
    );

    let case_count = cases.len();
    let mut seen = std::collections::BTreeSet::new();
    let mut pairs = Vec::with_capacity(cases.len() * runs);
    for case in cases {
        let label = case.label.trim();
        let prompt = case.prompt.trim();
        let keywords = case
            .keywords
            .into_iter()
            .map(|keyword| keyword.trim().to_ascii_lowercase())
            .filter(|keyword| !keyword.is_empty())
            .collect::<Vec<_>>();
        if label.is_empty()
            || prompt.is_empty()
            || keywords.is_empty()
            || !case.threshold.is_finite()
            || !(0.0..=1.0).contains(&case.threshold)
            || !case.weight.is_finite()
            || case.weight <= 0.0
            || !seen.insert(label.to_string())
        {
            return Err(PlanError::InvalidCase(label.to_string()));
        }
        for run in 0..runs {
            let case_id = format!("{label}#{run}");
            let input_manifest = json!({
                "dataset_hash": dataset_hash,
                "label": label,
                "prompt": prompt,
                "keywords": keywords,
                "threshold": case.threshold,
                "weight": case.weight,
                "run": run,
            });
            let input_digest = super::super::event_signatures::payload_digest(&input_manifest);
            let request = |system: String, candidate_digest: Option<String>| ShadowRequest {
                case_id: case_id.clone(),
                input_digest: input_digest.clone(),
                prompt: prompt.to_string(),
                system,
                model: model.clone(),
                temperature: TEMPERATURE,
                max_tokens: MAX_TOKENS,
                candidate_digest,
                keywords: keywords.clone(),
                threshold: case.threshold,
                weight: case.weight,
            };
            pairs.push(ShadowPair {
                baseline: request(SHADOW_SYSTEM.to_string(), None),
                candidate: request(candidate_system.clone(), Some(candidate_digest.clone())),
            });
        }
    }

    Ok(ShadowPlan {
        evaluator_version: EVALUATOR_VERSION,
        dataset_hash,
        model,
        candidate_digest,
        case_count,
        pairs,
    })
}

pub(super) fn unavailable_report(
    binding: &CandidateBinding,
    dataset_hash: String,
    model: String,
    reason: &str,
    minimum_delta: f64,
) -> CandidateEffectReport {
    CandidateEffectReport {
        schema: "hsm.si.candidate-effect-report/v1",
        evaluator_version: EVALUATOR_VERSION,
        execution_scope: "inert_raw_completion_answer_keywords",
        evaluated: false,
        passed: false,
        reason: reason.to_string(),
        dataset_hash,
        model,
        candidate_digest: binding_digest(binding),
        case_count: 0,
        paired_sample_count: 0,
        baseline_mean_score: None,
        candidate_mean_score: None,
        metric_delta: None,
        minimum_delta,
        no_case_regressed: None,
        all_candidate_thresholds_passed: None,
        raw_outputs_omitted: true,
        baseline_observations: Vec::new(),
        candidate_observations: Vec::new(),
    }
}

pub(super) fn invalidate_report(report: &mut CandidateEffectReport, reason: &str) {
    report.evaluated = false;
    report.passed = false;
    report.reason = reason.to_string();
    report.baseline_mean_score = None;
    report.candidate_mean_score = None;
    report.metric_delta = None;
    report.no_case_regressed = None;
    report.all_candidate_thresholds_passed = None;
}

#[derive(sqlx::FromRow)]
struct ShadowCaseRow {
    label: String,
    prompt: String,
    kpis: SqlxJson<Value>,
    threshold: f64,
    weight: f64,
}

#[derive(sqlx::FromRow)]
struct CandidateRow {
    status: String,
    target_surface: String,
    patch_kind: String,
    proposed_patch: SqlxJson<Value>,
    failure_class: String,
}

fn named_model(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && value != "auto")
}

fn shadow_model() -> String {
    // The shadow eval must run on the model the runtime actually serves runs
    // with. HSM_AGENT_CHAT_MODEL is the provider-neutral selection and
    // outranks DEFAULT_LLM_MODEL, which may pin a provider id (e.g.
    // `openrouter/...`) the current stack is not using at all.
    named_model("HSM_SI_CANDIDATE_EFFECT_MODEL")
        .or_else(|| named_model("HSM_SI_LLM_MODEL"))
        .or_else(|| named_model("HSM_AGENT_CHAT_MODEL"))
        .or_else(|| named_model("DEFAULT_LLM_MODEL"))
        .unwrap_or_else(|| crate::model_config::resolve_model_from_env("gpt-4o-mini"))
}

pub(super) fn configured_runs() -> usize {
    std::env::var("HSM_SI_CANDIDATE_EFFECT_RUNS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| (1..=10).contains(value))
        .unwrap_or(3)
}

pub(super) fn configured_minimum_delta() -> f64 {
    std::env::var("HSM_SI_CANDIDATE_EFFECT_MIN_DELTA")
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0 && *value <= 1.0)
        .unwrap_or(0.01)
}

pub(super) async fn prepare_from_db(
    pool: &PgPool,
    company_id: Uuid,
    proposal_id: Uuid,
) -> Result<Option<PreparedCandidateEffect>, sqlx::Error> {
    let row = sqlx::query_as::<_, CandidateRow>(
        r#"SELECT p.status,p.target_surface,p.patch_kind,p.proposed_patch,
                  COALESCE(f.failure_class,'') AS failure_class
           FROM self_improvement_proposals p
           LEFT JOIN run_failure_events f ON f.id=p.failure_event_id
           WHERE p.id=$1 AND p.company_id=$2"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let binding = CandidateBinding {
        proposal_id,
        target_surface: row.target_surface,
        patch_kind: row.patch_kind,
        proposed_patch: row.proposed_patch.0,
    };
    let dataset_hash: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
        .bind(company_id)
        .fetch_one(pool)
        .await?;
    let model = shadow_model();
    let minimum_delta = configured_minimum_delta();
    if !matches!(row.status.as_str(), "proposed" | "replay_failed") {
        return Ok(Some(PreparedCandidateEffect::Unavailable(
            unavailable_report(
                &binding,
                dataset_hash,
                model,
                "proposal_status_not_replayable",
                minimum_delta,
            ),
        )));
    }
    if row.failure_class == "reasoning_error"
        || matches!(
            binding.target_surface.as_str(),
            "system_policy" | "global_system_prompt"
        )
    {
        return Ok(Some(PreparedCandidateEffect::Unavailable(
            unavailable_report(
                &binding,
                dataset_hash,
                model,
                "proposal_not_shadow_eligible",
                minimum_delta,
            ),
        )));
    }

    // The trace-replay stage requires target traces for the proposal's
    // failure class, and replay only passes when BOTH stages pass — so when
    // the tenant holds no such traces the verdict is already decided. Skip
    // the shadow arms rather than spending paired provider calls on a
    // proposal that cannot pass this replay regardless of their outcome.
    let target_traces: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM agent_run_traces
           WHERE company_id=$1 AND failure_class=$2
             AND outcome <> 'settlement_pending'
             AND trace_complete"#,
    )
    .bind(company_id)
    .bind(&row.failure_class)
    .fetch_one(pool)
    .await?;
    if target_traces == 0 {
        return Ok(Some(PreparedCandidateEffect::Unavailable(
            unavailable_report(
                &binding,
                dataset_hash,
                model,
                "no_target_traces_for_failure_class",
                minimum_delta,
            ),
        )));
    }

    let rows = sqlx::query_as::<_, ShadowCaseRow>(
        r#"SELECT label,prompt,kpis,threshold::float8 AS threshold,weight::float8 AS weight
           FROM company_eval_packs
           WHERE company_id=$1 AND enabled=true AND scorer='answer_keywords'
           ORDER BY label LIMIT 20"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let cases = rows
        .into_iter()
        .filter_map(|row| {
            let keywords = row
                .kpis
                .get("answer_keywords")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|value| value.as_str().map(ToString::to_string))
                .collect::<Vec<_>>();
            (!keywords.is_empty()).then_some(ShadowCase {
                label: row.label,
                prompt: row.prompt,
                keywords,
                threshold: row.threshold,
                weight: row.weight,
            })
        })
        .collect::<Vec<_>>();
    if cases.is_empty() {
        return Ok(Some(PreparedCandidateEffect::Unavailable(
            unavailable_report(
                &binding,
                dataset_hash,
                model,
                "no_executable_answer_keyword_cases",
                minimum_delta,
            ),
        )));
    }
    let plan = match build_shadow_plan(
        binding.clone(),
        cases,
        dataset_hash.clone(),
        model.clone(),
        configured_runs(),
    ) {
        Ok(plan) => plan,
        Err(error) => {
            return Ok(Some(PreparedCandidateEffect::Unavailable(
                unavailable_report(
                    &binding,
                    dataset_hash,
                    model,
                    &format!("shadow_plan_invalid:{error}"),
                    minimum_delta,
                ),
            )));
        }
    };
    Ok(Some(PreparedCandidateEffect::Plan(plan)))
}

pub(super) fn observe_output(request: &ShadowRequest, output: &str) -> ArmObservation {
    let normalized = output.to_ascii_lowercase();
    let hits = request
        .keywords
        .iter()
        .filter(|keyword| normalized.contains(keyword.as_str()))
        .count();
    let score = hits as f64 / request.keywords.len() as f64;
    ArmObservation {
        case_id: request.case_id.clone(),
        input_digest: request.input_digest.clone(),
        model: request.model.clone(),
        candidate_digest: request.candidate_digest.clone(),
        output_digest: Some(sha256_hex(output.as_bytes())),
        score: Some(score),
        passed_threshold: Some(score >= request.threshold),
        weight: request.weight,
        error: None,
    }
}

fn report_shell(
    plan: &ShadowPlan,
    reason: &str,
    minimum_delta: f64,
    baseline_observations: Vec<ArmObservation>,
    candidate_observations: Vec<ArmObservation>,
) -> CandidateEffectReport {
    CandidateEffectReport {
        schema: "hsm.si.candidate-effect-report/v1",
        evaluator_version: plan.evaluator_version,
        execution_scope: "inert_raw_completion_answer_keywords",
        evaluated: false,
        passed: false,
        reason: reason.to_string(),
        dataset_hash: plan.dataset_hash.clone(),
        model: plan.model.clone(),
        candidate_digest: plan.candidate_digest.clone(),
        case_count: plan.case_count,
        paired_sample_count: 0,
        baseline_mean_score: None,
        candidate_mean_score: None,
        metric_delta: None,
        minimum_delta,
        no_case_regressed: None,
        all_candidate_thresholds_passed: None,
        raw_outputs_omitted: true,
        baseline_observations,
        candidate_observations,
    }
}

pub(super) fn execution_unavailable_report(
    plan: &ShadowPlan,
    reason: &str,
    minimum_delta: f64,
) -> CandidateEffectReport {
    report_shell(plan, reason, minimum_delta, Vec::new(), Vec::new())
}

fn observation_matches(request: &ShadowRequest, observation: &ArmObservation) -> bool {
    observation.case_id == request.case_id
        && observation.input_digest == request.input_digest
        && observation.model == request.model
        && observation.candidate_digest == request.candidate_digest
        && (observation.weight - request.weight).abs() < f64::EPSILON
}

pub(super) fn compare_shadow_arms(
    plan: &ShadowPlan,
    baseline_observations: Vec<ArmObservation>,
    candidate_observations: Vec<ArmObservation>,
    minimum_delta: f64,
) -> CandidateEffectReport {
    let minimum_delta = if minimum_delta.is_finite() && minimum_delta >= 0.0 {
        minimum_delta
    } else {
        0.0
    };
    if baseline_observations.len() != plan.pairs.len()
        || candidate_observations.len() != plan.pairs.len()
    {
        return report_shell(
            plan,
            "arm_observations_not_comparable",
            minimum_delta,
            baseline_observations,
            candidate_observations,
        );
    }
    let baseline_by_case = baseline_observations
        .iter()
        .map(|observation| (observation.case_id.as_str(), observation))
        .collect::<BTreeMap<_, _>>();
    let candidate_by_case = candidate_observations
        .iter()
        .map(|observation| (observation.case_id.as_str(), observation))
        .collect::<BTreeMap<_, _>>();
    if baseline_by_case.len() != plan.pairs.len()
        || candidate_by_case.len() != plan.pairs.len()
        || plan.pairs.iter().any(|pair| {
            baseline_by_case
                .get(pair.baseline.case_id.as_str())
                .is_none_or(|observation| !observation_matches(&pair.baseline, observation))
                || candidate_by_case
                    .get(pair.candidate.case_id.as_str())
                    .is_none_or(|observation| !observation_matches(&pair.candidate, observation))
        })
    {
        return report_shell(
            plan,
            "arm_observations_not_comparable",
            minimum_delta,
            baseline_observations,
            candidate_observations,
        );
    }
    if baseline_observations.iter().any(|row| row.error.is_some())
        || candidate_observations.iter().any(|row| row.error.is_some())
    {
        return report_shell(
            plan,
            "arm_execution_failed",
            minimum_delta,
            baseline_observations,
            candidate_observations,
        );
    }

    let mut total_weight = 0.0;
    let mut baseline_weighted = 0.0;
    let mut candidate_weighted = 0.0;
    let mut no_case_regressed = true;
    let mut all_candidate_thresholds_passed = true;
    for pair in &plan.pairs {
        let baseline = baseline_by_case[pair.baseline.case_id.as_str()];
        let candidate = candidate_by_case[pair.candidate.case_id.as_str()];
        let (Some(baseline_score), Some(candidate_score)) = (baseline.score, candidate.score)
        else {
            return report_shell(
                plan,
                "arm_execution_failed",
                minimum_delta,
                baseline_observations,
                candidate_observations,
            );
        };
        total_weight += baseline.weight;
        baseline_weighted += baseline_score * baseline.weight;
        candidate_weighted += candidate_score * candidate.weight;
        no_case_regressed &= candidate_score + f64::EPSILON >= baseline_score;
        all_candidate_thresholds_passed &= candidate.passed_threshold == Some(true);
    }
    let baseline_mean_score = baseline_weighted / total_weight;
    let candidate_mean_score = candidate_weighted / total_weight;
    let metric_delta = candidate_mean_score - baseline_mean_score;
    let (passed, reason) = if !no_case_regressed {
        (false, "candidate_regressed_case")
    } else if !all_candidate_thresholds_passed {
        (false, "candidate_below_case_threshold")
    } else if metric_delta <= minimum_delta {
        (false, "candidate_did_not_strictly_improve")
    } else {
        (true, "candidate_strictly_improved")
    };
    CandidateEffectReport {
        schema: "hsm.si.candidate-effect-report/v1",
        evaluator_version: plan.evaluator_version,
        execution_scope: "inert_raw_completion_answer_keywords",
        evaluated: true,
        passed,
        reason: reason.to_string(),
        dataset_hash: plan.dataset_hash.clone(),
        model: plan.model.clone(),
        candidate_digest: plan.candidate_digest.clone(),
        case_count: plan.case_count,
        paired_sample_count: plan.pairs.len(),
        baseline_mean_score: Some(baseline_mean_score),
        candidate_mean_score: Some(candidate_mean_score),
        metric_delta: Some(metric_delta),
        minimum_delta,
        no_case_regressed: Some(no_case_regressed),
        all_candidate_thresholds_passed: Some(all_candidate_thresholds_passed),
        raw_outputs_omitted: true,
        baseline_observations,
        candidate_observations,
    }
}

async fn execute_request(
    client: &crate::llm::LlmClient,
    request: &ShadowRequest,
) -> ArmObservation {
    let llm_request = crate::llm::LlmRequest {
        model: request.model.clone(),
        messages: vec![
            crate::llm::Message::system(request.system.clone()),
            crate::llm::Message::user(request.prompt.clone()),
        ],
        temperature: request.temperature,
        max_tokens: Some(request.max_tokens),
        top_p: Some(1.0),
        stream: false,
    };
    match client.chat(llm_request).await {
        Ok(response) => observe_output(request, &response.content),
        Err(error) => ArmObservation::execution_failure(request, &error.to_string()),
    }
}

/// Execute the paired, no-tool raw-completion plan. Raw model output is scored
/// in memory and discarded; only output digests and deterministic scores enter
/// the returned evidence report.
pub(super) async fn execute_shadow_plan(
    plan: &ShadowPlan,
    client: &crate::llm::LlmClient,
    minimum_delta: f64,
) -> CandidateEffectReport {
    let mut baseline = Vec::with_capacity(plan.pairs.len());
    let mut candidate = Vec::with_capacity(plan.pairs.len());
    for (index, pair) in plan.pairs.iter().enumerate() {
        let arms = if index % 2 == 0 {
            [(&pair.baseline, true), (&pair.candidate, false)]
        } else {
            [(&pair.candidate, false), (&pair.baseline, true)]
        };
        for (request, is_baseline) in arms {
            let observation = execute_request(client, request).await;
            let failed = observation.error.is_some();
            if is_baseline {
                baseline.push(observation);
            } else {
                candidate.push(observation);
            }
            // Missing an arm makes the entire paired evaluation unusable.
            // Preserve the observations already made, but do not spend more
            // provider capacity on samples that cannot make it valid.
            if failed {
                return report_shell(
                    plan,
                    "arm_execution_failed",
                    minimum_delta,
                    baseline,
                    candidate,
                );
            }
        }
    }
    compare_shadow_arms(plan, baseline, candidate, minimum_delta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use axum::{routing::post, Json, Router};
    use serde_json::json;
    use tokio::net::TcpListener;
    use uuid::Uuid;

    fn binding() -> CandidateBinding {
        CandidateBinding {
            proposal_id: Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
            target_surface: "prompt_instruction".into(),
            patch_kind: "format_contract".into(),
            proposed_patch: json!({
                "rule": "Return the required release verdict.",
                "source": "test",
            }),
        }
    }

    fn cases() -> Vec<ShadowCase> {
        vec![ShadowCase {
            label: "release-verdict".into(),
            prompt: "Assess the release and return PASS when it is safe.".into(),
            keywords: vec!["pass".into()],
            threshold: 1.0,
            weight: 1.0,
        }]
    }

    #[test]
    fn plan_binds_the_exact_candidate_and_pairs_identical_inputs() {
        let plan = build_shadow_plan(binding(), cases(), "a".repeat(64), "test-model".into(), 2)
            .expect("valid plan");

        assert_eq!(plan.pairs.len(), 2);
        let candidate_rule = "Return the required release verdict.";
        assert_eq!(plan.candidate_digest.len(), 64);
        for pair in &plan.pairs {
            assert_eq!(pair.baseline.case_id, pair.candidate.case_id);
            assert_eq!(pair.baseline.input_digest, pair.candidate.input_digest);
            assert_eq!(pair.baseline.prompt, pair.candidate.prompt);
            assert_eq!(pair.baseline.model, pair.candidate.model);
            assert_eq!(pair.baseline.temperature, pair.candidate.temperature);
            assert_eq!(pair.baseline.max_tokens, pair.candidate.max_tokens);
            assert!(!pair.baseline.system.contains(candidate_rule));
            assert!(pair.candidate.system.contains(candidate_rule));
            assert_eq!(
                pair.candidate.candidate_digest.as_deref(),
                Some(plan.candidate_digest.as_str())
            );
            assert!(pair.baseline.candidate_digest.is_none());
        }
    }

    fn observation(request: &ShadowRequest, output: &str) -> ArmObservation {
        observe_output(request, output)
    }

    #[test]
    fn comparison_passes_only_for_strict_paired_improvement_without_regression() {
        let plan =
            build_shadow_plan(binding(), cases(), "b".repeat(64), "test-model".into(), 1).unwrap();
        let pair = &plan.pairs[0];
        let report = compare_shadow_arms(
            &plan,
            vec![observation(&pair.baseline, "UNSAFE")],
            vec![observation(&pair.candidate, "PASS")],
            0.01,
        );

        assert!(report.evaluated);
        assert!(report.passed);
        assert_eq!(report.baseline_mean_score, Some(0.0));
        assert_eq!(report.candidate_mean_score, Some(1.0));
        assert_eq!(report.metric_delta, Some(1.0));
        assert!(report.raw_outputs_omitted);
    }

    #[test]
    fn flat_candidate_is_not_reported_as_an_improvement() {
        let plan =
            build_shadow_plan(binding(), cases(), "c".repeat(64), "test-model".into(), 1).unwrap();
        let pair = &plan.pairs[0];
        let report = compare_shadow_arms(
            &plan,
            vec![observation(&pair.baseline, "PASS")],
            vec![observation(&pair.candidate, "PASS")],
            0.01,
        );

        assert!(report.evaluated);
        assert!(!report.passed);
        assert_eq!(report.reason, "candidate_did_not_strictly_improve");
    }

    #[test]
    fn mismatched_pairing_fails_closed_instead_of_comparing_different_inputs() {
        let plan =
            build_shadow_plan(binding(), cases(), "d".repeat(64), "test-model".into(), 1).unwrap();
        let pair = &plan.pairs[0];
        let baseline = observation(&pair.baseline, "UNSAFE");
        let mut candidate = observation(&pair.candidate, "PASS");
        candidate.input_digest = "different".into();
        let report = compare_shadow_arms(&plan, vec![baseline], vec![candidate], 0.01);

        assert!(!report.evaluated);
        assert!(!report.passed);
        assert_eq!(report.reason, "arm_observations_not_comparable");
    }

    #[test]
    fn missing_or_failed_execution_cannot_become_green_evidence() {
        let plan =
            build_shadow_plan(binding(), cases(), "e".repeat(64), "test-model".into(), 1).unwrap();
        let pair = &plan.pairs[0];
        let baseline = observation(&pair.baseline, "UNSAFE");
        let failed = ArmObservation::execution_failure(&pair.candidate, "provider unavailable");
        let report = compare_shadow_arms(&plan, vec![baseline], vec![failed], 0.01);

        assert!(!report.evaluated);
        assert!(!report.passed);
        assert_eq!(report.reason, "arm_execution_failed");
    }

    #[test]
    fn malformed_candidate_and_empty_case_set_are_rejected_before_execution() {
        let mut malformed = binding();
        malformed.proposed_patch = json!({"rule":"   "});
        assert_eq!(
            build_shadow_plan(malformed, cases(), "f".repeat(64), "test-model".into(), 1)
                .unwrap_err(),
            PlanError::MissingRule,
        );
        assert_eq!(
            build_shadow_plan(binding(), vec![], "f".repeat(64), "test-model".into(), 1)
                .unwrap_err(),
            PlanError::NoExecutableCases,
        );
    }

    #[tokio::test]
    async fn failed_arm_stops_remaining_requests_and_keeps_incomplete_evidence_red() {
        let requests = Arc::new(Mutex::new(0usize));
        let captured = Arc::clone(&requests);
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let captured = Arc::clone(&captured);
                async move {
                    let mut count = captured.lock().unwrap();
                    *count += 1;
                    if *count == 1 {
                        (
                            axum::http::StatusCode::OK,
                            Json(json!({
                                "model":"test-model",
                                "choices":[{"message":{"role":"assistant","content":"PASS"}}],
                                "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                            })),
                        )
                    } else {
                        (
                            axum::http::StatusCode::PAYMENT_REQUIRED,
                            Json(json!({"error":{"message":"Insufficient credits"}})),
                        )
                    }
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    stopped.await.ok();
                })
                .await
                .unwrap();
        });
        let client = crate::llm::LlmClient::openai_compatible_for_test(base_url);
        let plan =
            build_shadow_plan(binding(), cases(), "2".repeat(64), "test-model".into(), 3).unwrap();

        let report = execute_shadow_plan(&plan, &client, 0.01).await;
        shutdown.send(()).unwrap();
        server.await.unwrap();

        assert_eq!(
            *requests.lock().unwrap(),
            2,
            "later samples must not call a failing provider"
        );
        assert!(!report.evaluated);
        assert!(!report.passed);
        assert_eq!(report.reason, "arm_execution_failed");
        assert_eq!(report.baseline_observations.len(), 1);
        assert!(report.baseline_observations[0].output_digest.is_some());
        assert_eq!(report.candidate_observations.len(), 1);
        assert_eq!(
            report.candidate_observations[0].error.as_deref(),
            Some("provider_execution_failed")
        );
        assert!(report.metric_delta.is_none());
    }

    #[tokio::test]
    async fn live_executor_runs_both_arms_and_scores_only_the_returned_outputs() {
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured = Arc::clone(&requests);
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let captured = Arc::clone(&captured);
                async move {
                    captured.lock().unwrap().push(body.clone());
                    let system = body["messages"][0]["content"].as_str().unwrap_or("");
                    let content = if system.contains("Return the required release verdict.") {
                        "PASS"
                    } else {
                        "UNSAFE"
                    };
                    Json(json!({
                        "model":"test-model",
                        "choices":[{"message":{"role":"assistant","content":content}}],
                        "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                    }))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = crate::llm::LlmClient::openai_compatible_for_test(base_url);
        let plan =
            build_shadow_plan(binding(), cases(), "1".repeat(64), "test-model".into(), 1).unwrap();

        let report = execute_shadow_plan(&plan, &client, 0.01).await;

        assert!(report.evaluated);
        assert!(report.passed);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0]["messages"][1]["content"],
            requests[1]["messages"][1]["content"]
        );
        assert_eq!(requests[0]["temperature"], requests[1]["temperature"]);
        assert_eq!(requests[0]["max_tokens"], requests[1]["max_tokens"]);
    }
}
