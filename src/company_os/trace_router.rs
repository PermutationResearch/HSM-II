//! Trace router lane — small-model routing from production traces (not an LLM router).
//!
//! Unified export → offline train → delta/activate → serve `{decision, confidence}` → gate frontier model band.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::llm::client::resolve_risk_based_model;
use crate::worker_intent;

use super::env_flags;
use super::no_db;

pub const EXPORT_SCHEMA_VERSION: i32 = 2;
pub(crate) const TRACE_ROUTER_DECISION_PROJECTION_SCHEMA: &str =
    "hsm.company_os.trace_router_decision_projection.v1";

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/trace-router/active",
            get(get_active_trace_router),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/activate",
            post(activate_trace_router),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/deltas",
            get(list_trace_router_deltas).post(create_trace_router_delta),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/deltas/:delta_id/activate",
            post(activate_trace_router_delta_route),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/deltas/:delta_id/review",
            post(review_trace_router_delta),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/versions/:version_id/rollback",
            post(rollback_trace_router_version),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/export",
            post(post_export_traces),
        )
        .route(
            "/api/company/companies/:company_id/trace-router/route",
            post(post_route_preview),
        )
}

pub fn trace_router_enabled() -> bool {
    env_flags::trace_router_enabled()
}

fn confidence_threshold(policy: &Value) -> f64 {
    policy
        .get("confidence_threshold")
        .and_then(|v| v.as_f64())
        .unwrap_or_else(|| {
            std::env::var("HSM_TRACE_ROUTER_CONFIDENCE")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.72)
        })
}

pub(crate) fn export_root() -> PathBuf {
    std::env::var("HSM_TRACE_ROUTER_EXPORT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs_or_home().join(".hsm/trace-router/exports"))
}

fn dirs_or_home() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
}

/// JSON blob merged into `agent_run_traces.context_snapshot.trace_router`.
pub fn router_context_json(d: &TraceRouterDecision) -> Value {
    json!({
        "head": d.head,
        "decision": d.decision,
        "confidence": d.confidence,
        "escalate_to_frontier": d.escalate_to_frontier,
        "model_band": d.model_band,
        "frontier_model": d.frontier_model,
        "router_version_id": d.router_version_id,
        "learned_policy": d.learned_policy,
    })
}

/// Enrich disposable trace context only with evidence whose authoritative
/// decision row was successfully inserted.
pub(crate) fn router_context_json_with_receipt(
    d: &TraceRouterDecision,
    receipt: Option<&PersistedTraceRouterDecision>,
) -> Value {
    let mut context = router_context_json(d);
    if let (Some(object), Some(receipt)) = (context.as_object_mut(), receipt) {
        object.insert("decision_projection".into(), receipt.envelope.clone());
    }
    context
}

#[derive(Clone, Debug)]
pub struct PersistedTraceRouterDecision {
    envelope: Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraceRouterDecision {
    pub head: String,
    pub decision: String,
    pub confidence: f64,
    pub escalate_to_frontier: bool,
    /// `local` | `frontier` — frontier uses model_gateway high band via `resolve_risk_based_model`.
    pub model_band: String,
    pub frontier_model: Option<String>,
    pub learned_policy: bool,
    pub features: Value,
    pub router_version_id: Option<Uuid>,
    #[serde(skip)]
    learned_prediction: Option<LearnedWorkerPathPrediction>,
    #[serde(skip)]
    policy_digest: String,
    #[serde(skip)]
    input_digest: String,
    #[serde(skip)]
    gate_reason_codes: Vec<super::decision_evidence::FallbackReasonCode>,
}

#[derive(Clone, Debug)]
pub(crate) struct LearnedWorkerPathPrediction {
    chosen_action: String,
    confidence: f64,
    candidates: Vec<super::decision_evidence::CandidateEvidenceInput>,
}

#[derive(Clone, Debug)]
pub(crate) struct TraceRouterEvidenceContext {
    pub decision_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub trace_id: Option<Uuid>,
    pub decided_at: DateTime<Utc>,
    pub evidence_refs: Vec<super::decision_evidence::EvidenceRefInput>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
struct ActiveRouterRow {
    id: Uuid,
    version: String,
    policy: SqlxJson<Value>,
}

pub fn policy_has_learned_weights(policy: &Value) -> bool {
    policy
        .get("heads")
        .and_then(|h| h.get("worker_path"))
        .and_then(|wp| {
            wp.get("thin_local")
                .and_then(|t| t.get("weights"))
                .zip(wp.get("substantive_rlm").and_then(|s| s.get("weights")))
        })
        .is_some()
}

fn trace_router_policy_digest(policy: &Value) -> String {
    super::governed_effect::canonical_digest(&json!({
        "schema":"hsm.company_os.trace_router_policy.v1",
        "policy":policy,
    }))
}

fn trace_router_input_digest(features: &Value) -> String {
    super::governed_effect::canonical_digest(&json!({
        "schema":"hsm.company_os.trace_router_input.v1",
        "features":features,
    }))
}

fn trace_router_no_active_digest() -> String {
    super::governed_effect::canonical_digest(&json!({
        "schema":"hsm.company_os.trace_router_baseline.v1",
        "state":"no_active_policy",
    }))
}

pub fn frontier_model_for_escalation(current_model: &str) -> String {
    if let Ok(m) = std::env::var("HSM_TRACE_ROUTER_FRONTIER_MODEL") {
        let t = m.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    resolve_risk_based_model(current_model, "trace_router", "high").0
}

/// Apply frontier model band on an agent before LLM calls when gate escalates.
pub fn apply_frontier_model_to_agent(
    agent: &mut crate::personal::EnhancedPersonalAgent,
    d: &TraceRouterDecision,
) {
    if !d.escalate_to_frontier {
        return;
    }
    let current = agent.llm.model().to_string();
    let next = d
        .frontier_model
        .clone()
        .unwrap_or_else(|| frontier_model_for_escalation(&current));
    if !next.eq_ignore_ascii_case(&current) {
        agent.llm.set_model(next);
    }
}

pub async fn active_router_policy(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<(Uuid, String, Value)>, sqlx::Error> {
    let row: Option<ActiveRouterRow> = sqlx::query_as(
        r#"SELECT id, version, policy
           FROM trace_router_versions
           WHERE company_id = $1 AND is_active = true
           ORDER BY activated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.id, r.version, r.policy.0)))
}

pub fn extract_worker_path_features(operator_text: &str) -> Value {
    let t = operator_text.trim();
    let lower = t.to_ascii_lowercase();
    json!({
        "text_len": t.len(),
        "meta_question": worker_intent::is_operator_meta_question(t),
        "planning": worker_intent::is_operator_collaborative_planning(t),
        "has_bash": lower.contains("bash"),
        "has_implement": lower.contains("implement") || lower.contains("fix ") || lower.contains("build"),
        "has_company_tool": lower.contains("company_"),
        "has_grep": lower.contains("grep"),
        "explicit_task_create": lower.contains("create a task") || lower.contains("file a task"),
    })
}

fn score_label(
    features: &Value,
    weights: &Value,
) -> (
    f64,
    f64,
    Vec<super::decision_evidence::FactorContributionInput>,
) {
    let bias = weights.get("bias").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let w = weights
        .get("weights")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut score = bias;
    let mut factors = Vec::new();
    for (k, fv) in features.as_object().unwrap_or(&serde_json::Map::new()) {
        let x = match fv {
            Value::Bool(b) => f64::from(*b),
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            _ => 0.0,
        };
        if let Some(wk) = w.get(k).and_then(|v| v.as_f64()) {
            let contribution = wk * x;
            score += contribution;
            factors.push(super::decision_evidence::FactorContributionInput {
                name: k.clone(),
                observed_value: x,
                coefficient: wk,
                contribution,
            });
        }
    }
    factors.sort_by(|left, right| left.name.cmp(&right.name));
    (score, bias, factors)
}

fn softmax2(a: f64, b: f64) -> (f64, f64) {
    let m = a.max(b);
    let ea = (a - m).exp();
    let eb = (b - m).exp();
    let z = ea + eb;
    (ea / z, eb / z)
}

fn predict_worker_path_learned_evidence(
    features: &Value,
    policy: &Value,
) -> Option<LearnedWorkerPathPrediction> {
    let heads = policy.get("heads")?.get("worker_path")?;
    let thin_w = heads.get("thin_local")?;
    let sub_w = heads.get("substantive_rlm")?;
    if !policy_has_learned_weights(policy) {
        return None;
    }
    let (thin_s, thin_bias, thin_factors) = score_label(features, thin_w);
    let (sub_s, sub_bias, sub_factors) = score_label(features, sub_w);
    let (p_thin, p_sub) = softmax2(thin_s, sub_s);
    let (chosen_action, confidence) = if p_thin >= p_sub {
        ("thin_local".into(), p_thin)
    } else {
        ("substantive_rlm".into(), p_sub)
    };
    Some(LearnedWorkerPathPrediction {
        chosen_action,
        confidence,
        candidates: vec![
            super::decision_evidence::CandidateEvidenceInput {
                action: "thin_local".into(),
                eligible: true,
                raw_score: thin_s,
                probability: Some(p_thin),
                bias: thin_bias,
                factors: thin_factors,
            },
            super::decision_evidence::CandidateEvidenceInput {
                action: "substantive_rlm".into(),
                eligible: true,
                raw_score: sub_s,
                probability: Some(p_sub),
                bias: sub_bias,
                factors: sub_factors,
            },
        ],
    })
}

/// Predict from learned weights only. Returns None when policy lacks trained heads.
///
/// This compatibility projection intentionally retains the original public
/// `(label, winning_probability)` interface. Internal routing also keeps the
/// full labeled distribution through `predict_worker_path_learned_evidence`.
pub fn predict_worker_path_learned(features: &Value, policy: &Value) -> Option<(String, f64)> {
    predict_worker_path_learned_evidence(features, policy)
        .map(|prediction| (prediction.chosen_action, prediction.confidence))
}

fn detect_novel_cluster(confidence: f64, learned: bool, features: &Value) -> bool {
    if !learned {
        return true;
    }
    if confidence < 0.45 {
        return true;
    }
    features
        .get("text_len")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        > 8000
}

pub fn backend_from_router_decision(dec: &TraceRouterDecision) -> &'static str {
    if dec.escalate_to_frontier {
        return super::adapter_protocol::HSM_NATIVE_WORKER_ID;
    }
    match dec.decision.as_str() {
        "thin_local" => super::adapter_protocol::HSM_NATIVE_WORKER_ID,
        "substantive_rlm" => "rlm_repl",
        _ => super::adapter_protocol::HSM_NATIVE_WORKER_ID,
    }
}

pub fn apply_gate(
    confidence: f64,
    policy: &Value,
    risk_level: Option<&str>,
    novel_cluster: bool,
    learned: bool,
) -> bool {
    !gate_reason_codes(confidence, policy, risk_level, novel_cluster, learned).is_empty()
}

pub(crate) fn gate_reason_codes(
    confidence: f64,
    policy: &Value,
    risk_level: Option<&str>,
    novel_cluster: bool,
    learned: bool,
) -> Vec<super::decision_evidence::FallbackReasonCode> {
    use super::decision_evidence::FallbackReasonCode;

    let mut reasons = Vec::new();
    if !learned {
        reasons.push(FallbackReasonCode::LearnedPolicyMissing);
    }
    let tau = confidence_threshold(policy);
    if novel_cluster {
        reasons.push(FallbackReasonCode::NovelCluster);
    }
    if confidence < tau {
        reasons.push(FallbackReasonCode::ConfidenceBelowThreshold);
    }
    let risk = risk_level.unwrap_or("medium").to_ascii_lowercase();
    match risk.as_str() {
        "high" => reasons.push(FallbackReasonCode::RiskHigh),
        "critical" => reasons.push(FallbackReasonCode::RiskCritical),
        _ => {}
    }
    reasons
}

/// Project one immutable trace-router decision into advisory decision evidence.
/// A heuristic/baseline route has no learned posterior and is therefore omitted.
pub(crate) fn decision_evidence(
    decision: &TraceRouterDecision,
    context: TraceRouterEvidenceContext,
) -> Result<
    Option<super::decision_evidence::DecisionEvidenceV1>,
    super::decision_evidence::DecisionEvidenceError,
> {
    let Some(prediction) = decision.learned_prediction.as_ref() else {
        return Ok(None);
    };
    let effective_action = if decision.escalate_to_frontier {
        "frontier".to_string()
    } else {
        prediction.chosen_action.clone()
    };
    let mut evidence_refs = context.evidence_refs;
    evidence_refs.push(super::decision_evidence::EvidenceRefInput {
        kind: "trace_router_policy".into(),
        id: decision
            .router_version_id
            .map(|version_id| version_id.to_string())
            .unwrap_or_else(|| decision.policy_digest.clone()),
        digest: Some(decision.policy_digest.clone()),
    });
    super::decision_evidence::DecisionEvidenceV1::try_new(
        super::decision_evidence::DecisionEvidenceInput {
            decision_id: context.decision_id,
            company_id: context.company_id,
            task_id: context.task_id,
            run_id: context.run_id,
            trace_id: context.trace_id,
            decided_at: context.decided_at,
            decision_family: "trace_router.worker_path".into(),
            chosen_action: prediction.chosen_action.clone(),
            effective_action,
            candidates: prediction.candidates.clone(),
            fallback_reason_codes: decision.gate_reason_codes.clone(),
            policy_digest: decision.policy_digest.clone(),
            input_digest: decision.input_digest.clone(),
            evidence_refs,
        },
    )
    .map(Some)
}

/// Construct the complete JSON stored in the authoritative decision row.
/// Projection failure is represented as data and never changes routing.
pub(crate) fn decision_persistence_payload(
    decision: &TraceRouterDecision,
    mut context: TraceRouterEvidenceContext,
    path: &str,
    risk_level: Option<&str>,
) -> Value {
    context.evidence_refs.insert(
        0,
        super::decision_evidence::EvidenceRefInput {
            kind: "trace_router_decision".into(),
            id: context.decision_id.to_string(),
            digest: None,
        },
    );
    if let Some(task_id) = context.task_id {
        context
            .evidence_refs
            .push(super::decision_evidence::EvidenceRefInput {
                kind: "task".into(),
                id: task_id.to_string(),
                digest: None,
            });
    }
    if let Some(run_id) = context.run_id {
        context
            .evidence_refs
            .push(super::decision_evidence::EvidenceRefInput {
                kind: "agent_run".into(),
                id: run_id.to_string(),
                digest: None,
            });
    }
    if let Some(trace_id) = context.trace_id {
        context
            .evidence_refs
            .push(super::decision_evidence::EvidenceRefInput {
                kind: "agent_run_trace".into(),
                id: trace_id.to_string(),
                digest: None,
            });
    }

    let decision_id = context.decision_id;
    let decided_at = context.decided_at;
    let (status, evidence) = match decision_evidence(decision, context) {
        Ok(Some(evidence)) => match serde_json::to_value(evidence) {
            Ok(value) => (
                json!({
                    "state":"available",
                    "reason_code":"validated_decision_evidence",
                }),
                value,
            ),
            Err(error) => (
                json!({
                    "state":"invalid",
                    "reason_code":"evidence_serialization_failed",
                    "field":"decision_evidence",
                    "detail":error.to_string(),
                }),
                Value::Null,
            ),
        },
        Ok(None) => (
            json!({
                "state":"not_applicable",
                "reason_code":"learned_posterior_unavailable",
            }),
            Value::Null,
        ),
        Err(error) => (
            json!({
                "state":"invalid",
                "reason_code":error.code,
                "field":error.field,
            }),
            Value::Null,
        ),
    };

    json!({
        "schema":TRACE_ROUTER_DECISION_PROJECTION_SCHEMA,
        "decision_id":decision_id,
        "decided_at":decided_at,
        "head":decision.head,
        "decision":decision.decision,
        "confidence":decision.confidence,
        "escalate_to_frontier":decision.escalate_to_frontier,
        "risk_level":risk_level,
        "features":decision.features,
        "model_band":decision.model_band,
        "frontier_model":decision.frontier_model,
        "router_version_id":decision.router_version_id,
        "learned_policy":decision.learned_policy,
        "path":path,
        "decision_evidence_status":status,
        "decision_evidence":evidence,
    })
}

pub async fn route_worker_path(
    pool: Option<&PgPool>,
    company_id: Option<Uuid>,
    operator_text: &str,
    risk_level: Option<&str>,
    novel_cluster_override: Option<bool>,
) -> TraceRouterDecision {
    let features = extract_worker_path_features(operator_text);
    let (policy, version_id) = if let (Some(p), Some(cid)) = (pool, company_id) {
        match active_router_policy(p, cid).await {
            Ok(Some((id, _ver, pol))) => (pol, Some(id)),
            Ok(None) => (json!({}), None),
            Err(error) => {
                tracing::warn!(
                    target: "hsm.trace_router",
                    company_id = %cid,
                    %error,
                    "active router policy lookup failed; falling back to unlearned policy"
                );
                (json!({}), None)
            }
        }
    } else {
        (json!({}), None)
    };

    let learned = policy_has_learned_weights(&policy);
    let learned_prediction = trace_router_enabled()
        .then(|| predict_worker_path_learned_evidence(&features, &policy))
        .flatten();
    let (decision, confidence) = if trace_router_enabled() {
        learned_prediction
            .as_ref()
            .map(|prediction| (prediction.chosen_action.clone(), prediction.confidence))
            .unwrap_or_else(|| ("substantive_rlm".into(), 0.0))
    } else {
        let thin = worker_intent::is_thin_execute_worker_task(operator_text);
        if thin {
            ("thin_local".into(), 0.99)
        } else {
            ("substantive_rlm".into(), 0.99)
        }
    };

    let novel = novel_cluster_override
        .unwrap_or_else(|| detect_novel_cluster(confidence, learned, &features));
    let gate_reason_codes = if trace_router_enabled() {
        gate_reason_codes(confidence, &policy, risk_level, novel, learned)
    } else {
        Vec::new()
    };
    let escalate = trace_router_enabled() && !gate_reason_codes.is_empty();
    let model_band = if escalate { "frontier" } else { "local" }.to_string();
    let frontier_model = if escalate {
        Some(frontier_model_for_escalation(
            &std::env::var("DEFAULT_LLM_MODEL")
                .unwrap_or_else(|_| crate::model_config::defaults::LOCAL_CHAT.into()),
        ))
    } else {
        None
    };

    TraceRouterDecision {
        head: "worker_path".into(),
        decision,
        confidence,
        escalate_to_frontier: escalate,
        model_band,
        frontier_model,
        learned_policy: learned,
        input_digest: trace_router_input_digest(&features),
        features,
        router_version_id: version_id,
        learned_prediction,
        policy_digest: trace_router_policy_digest(&policy),
        gate_reason_codes,
    }
}

pub async fn log_decision(
    pool: &PgPool,
    company_id: Uuid,
    d: &TraceRouterDecision,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    risk_level: Option<&str>,
    path: &str,
) -> Option<PersistedTraceRouterDecision> {
    let decision_id = Uuid::new_v4();
    let decided_at = DateTime::<Utc>::from_timestamp_micros(Utc::now().timestamp_micros())
        .unwrap_or_else(Utc::now);
    let envelope = decision_persistence_payload(
        d,
        TraceRouterEvidenceContext {
            decision_id,
            company_id,
            task_id,
            run_id,
            trace_id: None,
            decided_at,
            evidence_refs: Vec::new(),
        },
        path,
        risk_level,
    );
    let inserted = sqlx::query(
        r#"INSERT INTO trace_router_decisions
           (id, company_id, router_version_id, head, decision, confidence, escalate, risk_level, features, task_id, run_id, created_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(decision_id)
    .bind(company_id)
    .bind(d.router_version_id)
    .bind(&d.head)
    .bind(&d.decision)
    .bind(d.confidence as f32)
    .bind(d.escalate_to_frontier)
    .bind(risk_level)
    .bind(SqlxJson(&envelope))
    .bind(task_id)
    .bind(run_id)
    .bind(decided_at)
    .execute(pool)
    .await;

    if let Err(error) = inserted {
        tracing::warn!(
            target: "hsm.trace_router",
            %company_id,
            %decision_id,
            task_id = ?task_id,
            run_id = ?run_id,
            %error,
            "trace-router decision persistence failed; routing result retained"
        );
        return None;
    }

    let receipt = PersistedTraceRouterDecision { envelope };

    if let Some(rid) = run_id {
        mirror_decision_on_trace(pool, rid, d, Some(&receipt)).await;
    }
    Some(receipt)
}

/// Merge router decision into the trace header when the run trace already exists.
pub async fn mirror_decision_on_trace(
    pool: &PgPool,
    run_id: Uuid,
    d: &TraceRouterDecision,
    receipt: Option<&PersistedTraceRouterDecision>,
) {
    let snap = router_context_json_with_receipt(d, receipt);
    if let Err(error) = sqlx::query(
        r#"UPDATE agent_run_traces
           SET context_snapshot = context_snapshot || jsonb_build_object('trace_router', $2::jsonb)
           WHERE run_id = $1"#,
    )
    .bind(run_id)
    .bind(SqlxJson(&snap))
    .execute(pool)
    .await
    {
        tracing::warn!(
            target: "hsm.trace_router",
            %run_id,
            decision_id = ?receipt.and_then(|value| value.envelope.get("decision_id")),
            decided_at = ?receipt.and_then(|value| value.envelope.get("decided_at")),
            %error,
            "trace-router trace mirror failed; authoritative decision row retained"
        );
    }
}

#[derive(Clone, Debug)]
struct StepSummary {
    turn: i16,
    step_kind: String,
    tool_name: Option<String>,
    latency_ms: Option<i32>,
}

#[derive(Clone, Debug)]
pub(crate) struct PriorRouterDecision {
    decision: String,
    confidence: f32,
    escalate: bool,
    router_version_id: Option<Uuid>,
}

/// Unified training label from outcome + steps (+ prior decision when outcome success).
pub(crate) fn label_from_unified_record(
    outcome: &str,
    tool_step_count: i32,
    total_tool_calls: i16,
    prior: Option<&PriorRouterDecision>,
) -> (String, &'static str) {
    let tools = tool_step_count.max(total_tool_calls as i32);
    if tools > 0 {
        return ("substantive_rlm".into(), "outcome_with_tools");
    }
    if outcome != "success" {
        return ("substantive_rlm".into(), "outcome_failure");
    }
    if let Some(p) = prior {
        return (p.decision.clone(), "prior_decision_success");
    }
    ("thin_local".into(), "outcome_no_tools")
}

async fn load_trace_steps(pool: &PgPool, trace_id: Uuid) -> Result<Vec<StepSummary>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct S {
        turn: i16,
        step_kind: String,
        tool_name: Option<String>,
        latency_ms: Option<i32>,
    }
    let rows: Vec<S> = sqlx::query_as(
        r#"SELECT turn, step_kind, tool_name, latency_ms
           FROM agent_run_trace_steps WHERE trace_id = $1 ORDER BY turn ASC"#,
    )
    .bind(trace_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| StepSummary {
            turn: r.turn,
            step_kind: r.step_kind,
            tool_name: r.tool_name,
            latency_ms: r.latency_ms,
        })
        .collect())
}

async fn load_prior_router_decision(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Option<Uuid>,
    task_id: Option<Uuid>,
) -> Option<PriorRouterDecision> {
    let row: Option<(String, f32, bool, Option<Uuid>)> = if let Some(rid) = run_id {
        sqlx::query_as(
            r#"SELECT decision, confidence, escalate, router_version_id
               FROM trace_router_decisions
               WHERE company_id = $1 AND run_id = $2
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(rid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
    } else if let Some(tid) = task_id {
        sqlx::query_as(
            r#"SELECT decision, confidence, escalate, router_version_id
               FROM trace_router_decisions
               WHERE company_id = $1 AND task_id = $2
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(tid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    row.map(
        |(decision, confidence, escalate, router_version_id)| PriorRouterDecision {
            decision,
            confidence,
            escalate,
            router_version_id,
        },
    )
}

async fn write_trace_export_file(
    pool: &PgPool,
    company_id: Uuid,
    window_days: i32,
) -> Result<(PathBuf, i64), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        trace_id: Uuid,
        run_id: Option<Uuid>,
        task_id: Option<Uuid>,
        outcome: String,
        failure_class: Option<String>,
        total_tool_calls: i16,
        error_taxonomy: SqlxJson<Value>,
        prompt_hash: String,
        context_snapshot: SqlxJson<Value>,
    }

    let rows: Vec<Row> = sqlx::query_as(
        r#"SELECT id AS trace_id, run_id, task_id, outcome, failure_class, total_tool_calls,
                  error_taxonomy, prompt_hash, context_snapshot
           FROM agent_run_traces
           WHERE company_id = $1
             AND outcome <> 'settlement_pending'
             AND created_at > now() - make_interval(days => $2)
           ORDER BY created_at DESC
           LIMIT 5000"#,
    )
    .bind(company_id)
    .bind(window_days)
    .fetch_all(pool)
    .await?;

    let dir = export_root().join(company_id.to_string());
    std::fs::create_dir_all(&dir).ok();
    let fname = format!(
        "traces_{}.jsonl",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    );
    let path = dir.join(fname);
    let mut count = 0i64;
    let file = std::fs::File::create(&path)
        .map_err(|e| sqlx::Error::Protocol(format!("export file create: {e}")))?;
    use std::io::Write;
    let mut w = std::io::BufWriter::new(file);

    for row in rows {
        let steps = load_trace_steps(pool, row.trace_id)
            .await
            .unwrap_or_default();
        let tool_step_count = steps
            .iter()
            .filter(|s| {
                s.step_kind == "tool_start" || s.step_kind == "tool_end" || s.tool_name.is_some()
            })
            .count() as i32;
        let prior = load_prior_router_decision(pool, company_id, row.run_id, row.task_id).await;
        let spec: Option<String> = if let Some(tid) = row.task_id {
            sqlx::query_scalar("SELECT specification FROM tasks WHERE id = $1")
                .bind(tid)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let operator_text = spec.unwrap_or_else(|| row.prompt_hash.clone());
        let features = extract_worker_path_features(&operator_text);
        let (label, label_source) = label_from_unified_record(
            &row.outcome,
            tool_step_count,
            row.total_tool_calls,
            prior.as_ref(),
        );
        let step_json: Vec<Value> = steps
            .iter()
            .map(|s| {
                json!({
                    "turn": s.turn,
                    "step_kind": s.step_kind,
                    "tool_name": s.tool_name,
                    "latency_ms": s.latency_ms,
                })
            })
            .collect();
        let prior_json = prior.as_ref().map(|p| {
            json!({
                "decision": p.decision,
                "confidence": p.confidence,
                "escalate": p.escalate,
                "router_version_id": p.router_version_id,
            })
        });
        let line = json!({
            "schema_version": EXPORT_SCHEMA_VERSION,
            "trace_id": row.trace_id,
            "run_id": row.run_id,
            "task_id": row.task_id,
            "outcome": row.outcome,
            "failure_class": row.failure_class,
            "tool_calls": row.total_tool_calls,
            "tool_step_count": tool_step_count,
            "error_taxonomy": row.error_taxonomy.0,
            "head": "worker_path",
            "label": label,
            "label_source": label_source,
            "features": features,
            "prior_router_decision": prior_json,
            "steps": step_json,
            "context_snapshot": row.context_snapshot.0,
        });
        if writeln!(w, "{}", line).is_err() {
            break;
        }
        count += 1;
    }
    w.flush()
        .map_err(|e| sqlx::Error::Protocol(format!("export file flush: {e}")))?;

    Ok((path, count))
}

/// Records the export run. Split out so the caller can commit it in the same transaction
/// that revalidated its authority, while the file writing above stays outside any
/// transaction — a connection must never be held across std::fs work.
async fn record_trace_export_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    path: &std::path::Path,
    count: i64,
    window_days: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO trace_router_export_runs (company_id, export_path, row_count, window_days, metadata)
           VALUES ($1,$2,$3,$4,$5)"#,
    )
    .bind(company_id)
    .bind(path.to_string_lossy().as_ref())
    .bind(count as i32)
    .bind(window_days)
    .bind(SqlxJson(json!({
        "format": "jsonl",
        "schema_version": EXPORT_SCHEMA_VERSION,
        "head": "worker_path",
    })))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn export_traces_jsonl(
    pool: &PgPool,
    company_id: Uuid,
    window_days: i32,
) -> Result<(PathBuf, i64), sqlx::Error> {
    let (path, count) = write_trace_export_file(pool, company_id, window_days).await?;
    let mut tx = pool.begin().await?;
    record_trace_export_tx(&mut tx, company_id, &path, count, window_days).await?;
    tx.commit().await?;
    Ok((path, count))
}

pub async fn enqueue_train_jobs(
    pool: &PgPool,
    company_id: Uuid,
    export_path: &str,
) -> Result<(), sqlx::Error> {
    let idem = format!("trace-router-train:{company_id}:{}", export_path);
    sqlx::query(
        r#"INSERT INTO automation_jobs
           (company_id, kind, status, payload, idempotency_key, max_attempts, next_run_at)
           VALUES ($1,'trace_router_train','pending',$2,$3,3,NOW())
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!({ "export_path": export_path })))
    .bind(idem)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn nightly_export_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    if !trace_router_enabled() {
        return Ok(());
    }
    let run: bool = sqlx::query_scalar(
        r#"SELECT NOT EXISTS(
               SELECT 1 FROM trace_router_export_runs
               WHERE created_at > now() - interval '20 hours'
           )"#,
    )
    .fetch_one(pool)
    .await
    .unwrap_or(true);
    if !run {
        return Ok(());
    }
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies ORDER BY created_at")
        .fetch_all(pool)
        .await?;
    for cid in companies {
        match export_traces_jsonl(pool, cid, 7).await {
            Ok((path, count)) if count > 0 => {
                if let Err(e) = enqueue_train_jobs(pool, cid, &path.to_string_lossy()).await {
                    tracing::warn!(target: "hsm.trace_router", company_id = %cid, error = %e, "train enqueue failed");
                }
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(target: "hsm.trace_router", company_id = %cid, error = %e, "export failed");
            }
        }
    }
    Ok(())
}

/// Run offline training and record an inert candidate (invoked from the
/// automation-jobs handler). Training never creates routing authority.
pub async fn train_and_propose_from_export(
    pool: &PgPool,
    company_id: Uuid,
    export_path: &str,
) -> Result<Uuid, String> {
    use std::process::Command;
    let root = std::env::var("HSMII_HOME")
        .or_else(|_| std::env::var("CARGO_MANIFEST_DIR"))
        .unwrap_or_else(|_| ".".into());
    let train_script = format!("{root}/scripts/trace-router/train_router.py");
    let allowed_root = export_root().join(company_id.to_string());
    let export_canon =
        std::fs::canonicalize(export_path).map_err(|e| format!("canonicalize export path: {e}"))?;
    let allowed_canon = std::fs::canonicalize(&allowed_root)
        .map_err(|e| format!("canonicalize export root: {e}"))?;
    if !export_canon.starts_with(&allowed_canon) {
        return Err("trace-router export path is outside the company export root".to_string());
    }
    let policy_file = tempfile::Builder::new()
        .prefix("trace-router-policy-")
        .suffix(".json")
        .tempfile()
        .map_err(|e| format!("policy tempfile: {e}"))?;
    let policy_path = policy_file.path().to_path_buf();
    let mut cmd = Command::new("python3");
    cmd.args([
        &train_script,
        export_canon
            .to_str()
            .ok_or_else(|| "export path is not valid UTF-8".to_string())?,
        "-o",
        policy_path
            .to_str()
            .unwrap_or("/tmp/trace-router-policy.json"),
    ]);
    // run_trace_router_train blocks synchronously (subprocess wait/poll loop,
    // up to trace_router_train_timeout()), so it must not run directly on
    // this async fn's tokio worker thread.
    let out = match tokio::task::spawn_blocking(move || run_trace_router_train(&mut cmd)).await {
        Ok(result) => result?,
        Err(join_error) => return Err(format!("train task panicked: {join_error}")),
    };
    if !out.status.success() {
        return Err(format!(
            "train failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let policy: Value =
        serde_json::from_slice(&std::fs::read(&policy_path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("policy parse: {e}"))?;
    let evidence = json!({
        "export_path": export_path,
        "script": "scripts/trace-router/train_router.py",
    });
    sqlx::query_scalar(
        r#"INSERT INTO trace_router_deltas
           (company_id,source,source_ref,title,rationale,policy,evidence,proposed_by,status)
           VALUES($1,'nightly_train',$2,$3,'Offline training candidate; requires governed review, evaluation, canary, and activation',$4,$5,'nightly_train_tick','pending_review')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(export_path)
    .bind(format!("Nightly train from {export_path}"))
    .bind(SqlxJson(policy))
    .bind(SqlxJson(evidence))
    .fetch_one(pool)
    .await
    .map_err(|error| error.to_string())
}

/// Drain a child pipe on its own thread, capping how much is retained so a
/// verbose script cannot balloon memory, while continuing to read (and
/// discard past the cap) so the child never blocks on a full OS pipe buffer.
fn drain_capped_pipe(
    mut pipe: impl std::io::Read + Send + 'static,
    cap: usize,
) -> std::thread::JoinHandle<Vec<u8>> {
    use std::io::Read;
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() <= cap {
                        buf.extend_from_slice(&chunk[..n]);
                    }
                }
            }
        }
        buf
    })
}

fn run_trace_router_train(cmd: &mut std::process::Command) -> Result<std::process::Output, String> {
    const MAX_TRAIN_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
    let timeout = trace_router_train_timeout();
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("train spawn: {e}"))?;

    // Drain stdout/stderr concurrently on dedicated threads while this thread
    // polls for exit/timeout below. Without this, a script that writes more
    // than the OS pipe buffer before exiting would block on write and the
    // poll loop would just idle until the timeout fired.
    let stdout_handle = child
        .stdout
        .take()
        .map(|pipe| drain_capped_pipe(pipe, MAX_TRAIN_OUTPUT_BYTES));
    let stderr_handle = child
        .stderr
        .take()
        .map(|pipe| drain_capped_pipe(pipe, MAX_TRAIN_OUTPUT_BYTES));

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("train timed out after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("train wait: {e}")),
        }
    };
    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if stdout.len() > MAX_TRAIN_OUTPUT_BYTES || stderr.len() > MAX_TRAIN_OUTPUT_BYTES {
        return Err(format!(
            "train output too large (max {MAX_TRAIN_OUTPUT_BYTES} bytes)"
        ));
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn trace_router_train_timeout() -> Duration {
    let secs = std::env::var("HSM_TRACE_ROUTER_TRAIN_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(120)
        .clamp(10, 1800);
    Duration::from_secs(secs)
}

/// Transaction-bound activation: deactivating the previous version and inserting the new one
/// must commit atomically with the authority revalidation that admitted the request.
async fn activate_policy_version_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    policy: &Value,
    title: &str,
    activated_by: &str,
    evidence: &Value,
    source_delta_id: Option<Uuid>,
) -> Result<Uuid, sqlx::Error> {
    let version = source_delta_id
        .map(|delta_id| format!("router-{delta_id}"))
        .unwrap_or_else(|| format!("router-{}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ")));
    sqlx::query(
        "UPDATE trace_router_versions SET is_active = false WHERE company_id = $1 AND is_active",
    )
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    let mut evidence_with_delta = evidence.clone();
    if let Some(did) = source_delta_id {
        if let Some(obj) = evidence_with_delta.as_object_mut() {
            obj.insert("source_delta_id".into(), json!(did));
        }
    }
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_router_versions
           (company_id, version, title, policy, evidence, activated_by)
           VALUES ($1,$2,$3,$4,$5,$6)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&version)
    .bind(title)
    .bind(SqlxJson(policy))
    .bind(SqlxJson(&evidence_with_delta))
    .bind(activated_by)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

async fn activate_trace_router(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(_body): Json<Value>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let _ = (pool, headers);
    Err((
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error":"direct_trace_router_activation_disabled",
            "message":"Create a delta, obtain independent review plus eval/canary evidence, then use the governed delta activation route",
        })),
    ))
}

#[derive(Deserialize)]
struct CreateDeltaBody {
    source: String,
    #[serde(default)]
    source_ref: Option<String>,
    title: String,
    #[serde(default)]
    rationale: Option<String>,
    policy: Value,
    #[serde(default)]
    evidence: Option<Value>,
    #[serde(default)]
    proposed_by: Option<String>,
    #[serde(default)]
    auto_approve: Option<bool>,
}

#[derive(Deserialize)]
struct ReviewTraceRouterBody {
    decision: String,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Deserialize)]
struct ActivateTraceRouterDeltaBody {
    evaluation_run_id: Uuid,
    canary_run_id: Uuid,
    rollback_plan: Value,
}

#[derive(Deserialize)]
struct RollbackTraceRouterBody {
    #[serde(default)]
    reason: Option<String>,
}

fn nonempty_plan(plan: &Value) -> bool {
    match plan {
        Value::String(value) => !value.trim().is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        _ => false,
    }
}

async fn require_trace_router_eval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    kind: &str,
    candidate_digest: &str,
    baseline_digest: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let row: Option<(
        String,
        Option<String>,
        i32,
        bool,
        SqlxJson<Value>,
        Option<String>,
    )> = sqlx::query_as(
        r#"SELECT candidate,scorer_version,n_tasks,passed,summary,dataset_content_hash
                 FROM company_eval_runs WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| super::db_err("trace router eval", error))?;
    let Some((candidate, scorer, n_tasks, passed, summary, dataset_hash)) = row else {
        return Err(super::promotion_gates::gate_error(
            "trace_router_eval_not_found",
            "The cited selector evaluation run does not exist in this company",
            json!({"run_id":run_id,"evaluation_kind":kind}),
        ));
    };
    let current_dataset_hash: String =
        sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
            .bind(company_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|error| super::db_err("trace router eval dataset", error))?;
    let summary = summary.0;
    let common = candidate == candidate_digest
        && passed
        && n_tasks > 0
        && scorer
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        && dataset_hash.as_deref() == Some(current_dataset_hash.as_str())
        && summary.get("promotion_domain").and_then(Value::as_str) == Some("trace_router")
        && summary.get("evaluation_kind").and_then(Value::as_str) == Some(kind)
        && summary.get("candidate_digest").and_then(Value::as_str) == Some(candidate_digest);
    let canary = kind != "bounded_canary"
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
    if !common || !canary {
        return Err(super::promotion_gates::gate_error(
            "trace_router_eval_not_eligible",
            "Selector activation requires current, passed, digest-bound evaluation evidence",
            json!({"run_id":run_id,"evaluation_kind":kind}),
        ));
    }
    Ok(())
}

async fn create_trace_router_delta(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.auto_approve == Some(true) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"trace router candidates cannot auto-approve"})),
        ));
    }
    let status = "pending_review";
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
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    if body
        .proposed_by
        .as_deref()
        .map(str::trim)
        .is_some_and(|claimed| !claimed.is_empty() && claimed != actor)
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"proposed_by does not match authenticated principal"})),
        ));
    }
    let proposer_principal_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router proposer", error))?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_router_deltas
           (company_id, source, source_ref, title, rationale, policy, evidence, proposed_by, status, review_decision, reviewed_by, reviewed_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,CASE WHEN $10 IS NOT NULL THEN now() ELSE NULL END)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&body.source)
    .bind(body.source_ref.as_deref())
    .bind(&body.title)
    .bind(body.rationale.as_deref().unwrap_or("trace router promotion"))
    .bind(SqlxJson(&body.policy))
    .bind(SqlxJson(&body.evidence.clone().unwrap_or(json!({}))))
    .bind(&actor)
    .bind(status)
    .bind(None::<&str>)
    .bind(None::<&str>)
    .fetch_one(&mut *tx)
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
        "trace_router_delta_created",
        "trace_router_delta",
        &id.to_string(),
        json!({
            "status":status,
            "source":body.source,
            "proposer_principal_id":proposer_principal_id,
            "candidate_digest":trace_router_policy_digest(&body.policy),
            "activation":"none",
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
        "ok":true,
        "delta_id":id,
        "status":status,
        "candidate_digest":trace_router_policy_digest(&body.policy),
    })))
}

async fn review_trace_router_delta(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ReviewTraceRouterBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let decision = body.decision.trim();
    let (next_status, stored_decision) = match decision {
        "approve" => ("approved_review", "approve"),
        "reject" => ("rejected", "reject"),
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"decision must be approve or reject"})),
            ));
        }
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("trace router review", error))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let reviewer_principal_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router reviewer", error))?;
    let proposer_principal_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT (payload->>'proposer_principal_id')::uuid FROM governance_events
            WHERE company_id=$1 AND action='trace_router_delta_created'
              AND subject_type='trace_router_delta' AND subject_id=$2 AND origin='system'
            ORDER BY created_at ASC,id ASC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(delta_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router proposer receipt", error))?;
    let proposer_principal_id = proposer_principal_id.ok_or_else(|| {
        super::promotion_gates::gate_error(
            "trace_router_proposer_receipt_required",
            "Trace router review requires immutable proposer identity",
            json!({}),
        )
    })?;
    if proposer_principal_id == reviewer_principal_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"trace router proposer cannot review its own candidate"})),
        ));
    }
    let updated = sqlx::query(
        r#"UPDATE trace_router_deltas
              SET status=$3,review_decision=$4,reviewed_by=$5,reviewed_at=now(),
                  review_notes=$6,updated_at=now()
            WHERE id=$1 AND company_id=$2 AND status='pending_review'"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .bind(next_status)
    .bind(stored_decision)
    .bind(&actor)
    .bind(body.notes.as_deref())
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router review", error))?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"trace router candidate is not pending review"})),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "trace_router_delta_reviewed",
        "trace_router_delta",
        &delta_id.to_string(),
        json!({
            "decision":stored_decision,
            "status":next_status,
            "reviewer_principal_id":reviewer_principal_id,
            "activation":"none",
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("trace router review commit", error))?;
    Ok(Json(json!({"delta_id":delta_id,"status":next_status})))
}

async fn list_trace_router_deltas(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows: Vec<(Uuid, String, String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id, source, title, status, policy FROM trace_router_deltas
           WHERE company_id = $1 ORDER BY created_at DESC LIMIT 50"#,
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
    Ok(Json(json!({
        "deltas": rows.iter().map(|(id, src, title, status, policy)| json!({
            "id":id,
            "source":src,
            "title":title,
            "status":status,
            "candidate_digest":trace_router_policy_digest(&policy.0),
        })).collect::<Vec<_>>(),
    })))
}

async fn activate_trace_router_delta_route(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ActivateTraceRouterDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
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
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let delta: Option<(String, String, SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT status,title,policy,evidence FROM trace_router_deltas
            WHERE id=$1 AND company_id=$2 FOR UPDATE"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router activation", error))?;
    let Some((status, title, policy, proposal_evidence)) = delta else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"trace router delta not found"})),
        ));
    };
    if status != "approved_review" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"trace router delta requires approved review"})),
        ));
    }
    let identities: Option<(Uuid, Uuid, Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT proposed.id,(proposed.payload->>'proposer_principal_id')::uuid,
                  reviewed.id,(reviewed.payload->>'reviewer_principal_id')::uuid
             FROM LATERAL (
                    SELECT id,payload FROM governance_events
                     WHERE company_id=$1 AND action='trace_router_delta_created'
                       AND subject_type='trace_router_delta' AND subject_id=$2 AND origin='system'
                     ORDER BY created_at ASC,id ASC LIMIT 1
                  ) proposed
             CROSS JOIN LATERAL (
                    SELECT id,payload FROM governance_events
                     WHERE company_id=$1 AND action='trace_router_delta_reviewed'
                       AND subject_type='trace_router_delta' AND subject_id=$2 AND origin='system'
                       AND payload->>'decision'='approve'
                     ORDER BY created_at DESC,id DESC LIMIT 1
                  ) reviewed"#,
    )
    .bind(company_id)
    .bind(delta_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router activation identities", error))?;
    let Some((
        proposal_receipt_id,
        proposer_principal_id,
        review_receipt_id,
        reviewer_principal_id,
    )) = identities
    else {
        return Err(super::promotion_gates::gate_error(
            "trace_router_identity_receipts_required",
            "Selector activation requires immutable proposer and independent review receipts",
            json!({}),
        ));
    };
    let baseline: Option<(Uuid, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id,version,policy FROM trace_router_versions
            WHERE company_id=$1 AND is_active=true
            ORDER BY activated_at DESC LIMIT 1 FOR UPDATE"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router activation baseline", error))?;
    let candidate_digest = trace_router_policy_digest(&policy.0);
    let baseline_digest = baseline
        .as_ref()
        .map(|(_, _, policy)| trace_router_policy_digest(&policy.0))
        .unwrap_or_else(trace_router_no_active_digest);
    if body.evaluation_run_id == body.canary_run_id {
        return Err(super::promotion_gates::gate_error(
            "trace_router_distinct_canary_required",
            "Held-out evaluation and bounded canary must be distinct runs",
            json!({}),
        ));
    }
    require_trace_router_eval_tx(
        &mut tx,
        company_id,
        body.evaluation_run_id,
        "held_out",
        &candidate_digest,
        &baseline_digest,
    )
    .await?;
    require_trace_router_eval_tx(
        &mut tx,
        company_id,
        body.canary_run_id,
        "bounded_canary",
        &candidate_digest,
        &baseline_digest,
    )
    .await?;
    let gate = super::promotion_gates::require_activation_evidence(
        super::promotion_gates::PromotionDomain::Selector,
        &super::promotion_gates::ActivationEvidence {
            candidate_digest,
            baseline_digest: Some(baseline_digest.clone()),
            proposer_principal_id,
            verifier_principal_id: reviewer_principal_id,
            held_out_evaluation: super::promotion_gates::EvidenceDisposition::Verified {
                receipt_id: body.evaluation_run_id,
            },
            canary: super::promotion_gates::EvidenceDisposition::Verified {
                receipt_id: body.canary_run_id,
            },
            rollback_target_digest: Some(baseline_digest),
            rollback_plan_present: nonempty_plan(&body.rollback_plan),
        },
    )?;
    let activation_evidence = json!({
        "schema":"hsm.company_os.trace_router_activation.v1",
        "proposal_evidence":proposal_evidence.0,
        "gate":gate,
        "proposal_receipt_id":proposal_receipt_id,
        "review_receipt_id":review_receipt_id,
        "evaluation_run_id":body.evaluation_run_id,
        "canary_run_id":body.canary_run_id,
        "rollback":{
            "target_version_id":baseline.as_ref().map(|row| row.0),
            "target_version":baseline.as_ref().map(|row| row.1.as_str()),
            "plan":body.rollback_plan,
        },
    });
    let id = activate_policy_version_tx(
        &mut tx,
        company_id,
        &policy.0,
        &title,
        &actor,
        &activation_evidence,
        Some(delta_id),
    )
    .await
    .map_err(|error| super::db_err("trace router activation", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "trace_router_delta_activated",
        "trace_router_version",
        &id.to_string(),
        json!({
            "source_delta_id":delta_id,
            "is_active":true,
            "activation_evidence":activation_evidence,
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
    Ok(Json(json!({ "ok": true, "router_version_id": id })))
}

async fn rollback_trace_router_version(
    State(st): State<ConsoleState>,
    Path((company_id, version_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RollbackTraceRouterBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("operator rollback");
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("trace router rollback", error))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    let evidence: Option<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT evidence FROM trace_router_versions WHERE id=$1 AND company_id=$2 AND is_active=true FOR UPDATE",
    )
    .bind(version_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router rollback", error))?;
    let evidence = evidence.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active trace router version not found"})),
        )
    })?;
    let rollback_target = evidence
        .0
        .pointer("/rollback/target_version_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok());
    sqlx::query(
        r#"UPDATE trace_router_versions
              SET is_active=false,rolled_back_at=now(),rollback_reason=$3
            WHERE id=$1 AND company_id=$2 AND is_active=true"#,
    )
    .bind(version_id)
    .bind(company_id)
    .bind(reason)
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("trace router rollback", error))?;
    if let Some(target_id) = rollback_target {
        let restored: Option<Uuid> = sqlx::query_scalar(
            r#"UPDATE trace_router_versions SET is_active=true
                WHERE id=$1 AND company_id=$2 AND is_active=false AND rolled_back_at IS NULL
                RETURNING id"#,
        )
        .bind(target_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| super::db_err("trace router rollback baseline", error))?;
        if restored.is_none() {
            return Err(super::promotion_gates::gate_error(
                "trace_router_rollback_target_unavailable",
                "The exact recorded selector baseline is no longer restorable",
                json!({"target_version_id":target_id}),
            ));
        }
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "trace_router_version_rolled_back",
        "trace_router_version",
        &version_id.to_string(),
        json!({"reason":reason,"restored_version_id":rollback_target}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("trace router rollback commit", error))?;
    Ok(Json(json!({
        "router_version_id":version_id,
        "rolled_back":true,
        "restored_version_id":rollback_target,
    })))
}

async fn get_active_trace_router(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let row: Option<(Uuid, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id, version, policy FROM trace_router_versions
           WHERE company_id = $1 AND is_active = true LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(match row {
        Some((id, ver, pol)) => json!({
            "active": true,
            "router_version_id": id,
            "version": ver,
            "policy":pol.0.clone(),
            "active_policy_digest":trace_router_policy_digest(&pol.0),
            "learned_weights": policy_has_learned_weights(&pol.0),
            "enabled_env": trace_router_enabled(),
        }),
        None => json!({
            "active":false,
            "active_policy_digest":trace_router_no_active_digest(),
            "enabled_env":trace_router_enabled(),
        }),
    }))
}

#[derive(Deserialize)]
struct ExportBody {
    #[serde(default)]
    window_days: Option<i32>,
}

/// Verify trace-router export authority in its own short-lived transaction
/// (so the advisory lock is not held across the potentially slow, multi-round
/// -trip file write in `post_export_traces`), before that write ever happens.
/// `post_export_traces` re-verifies just before recording the receipt so
/// authority is current at the moment the export is actually persisted;
/// `revalidate_mutation_admission_tx`'s governed-principal path is read-only
/// (`verify_principal_token_read_only_tx`), so calling it twice per request
/// is safe and does not double-stamp token usage.
async fn verify_trace_export_authority(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<(), (StatusCode, Json<Value>)> {
    let err500 = |e: sqlx::Error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    };
    let mut tx = pool.begin().await.map_err(err500)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_TRACE_PROMOTION,
    )
    .await?;
    tx.commit().await.map_err(err500)
}

async fn post_export_traces(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ExportBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let days = body.window_days.unwrap_or(7).clamp(1, 90);
    let err500 = |e: sqlx::Error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    };
    // Authority must be verified before the export file (up to 5000 traces'
    // full context_snapshot) is ever written to disk, so an unauthorized or
    // mis-scoped caller cannot cause sensitive data to be persisted.
    admission.require_company(company_id)?;
    verify_trace_export_authority(pool, company_id, &headers, &admission).await?;
    let (path, count) = write_trace_export_file(pool, company_id, days)
        .await
        .map_err(err500)?;
    let record_result: Result<Json<Value>, (StatusCode, Json<Value>)> = async {
        let mut tx = pool.begin().await.map_err(err500)?;
        super::http_api::lock_mutation_authority_tx(
            &mut tx,
            company_id,
            super::work_package_governance::SCOPE_TRACE_PROMOTION,
        )
        .await?;
        let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &admission,
            super::work_package_governance::SCOPE_TRACE_PROMOTION,
        )
        .await?;
        record_trace_export_tx(&mut tx, company_id, &path, count, days)
            .await
            .map_err(err500)?;
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "trace_router_exported",
            "trace_router_export",
            &path.to_string_lossy(),
            json!({ "row_count": count, "window_days": days }),
            &governance,
        )
        .await?;
        tx.commit().await.map_err(err500)?;
        Ok(Json(json!({
            "ok": true,
            "export_path": path.to_string_lossy(),
            "row_count": count,
            "window_days": days,
            "schema_version": EXPORT_SCHEMA_VERSION,
        })))
    }
    .await;
    if record_result.is_err() {
        if let Err(error) = tokio::fs::remove_file(&path).await {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    target: "hsm.trace_router",
                    company_id = %company_id,
                    export_path = %path.display(),
                    %error,
                    "failed to remove trace export after receipt/authority failure"
                );
            }
        }
    }
    record_result
}

#[derive(Deserialize)]
struct RoutePreviewBody {
    operator_text: String,
    #[serde(default)]
    risk_level: Option<String>,
    #[serde(default)]
    novel_cluster: Option<bool>,
}

async fn post_route_preview(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<RoutePreviewBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = st.company_db.as_ref();
    let d = route_worker_path(
        pool,
        Some(company_id),
        &body.operator_text,
        body.risk_level.as_deref(),
        body.novel_cluster,
    )
    .await;
    Ok(Json(json!({
        "decision": d.decision,
        "confidence": d.confidence,
        "escalate_to_frontier": d.escalate_to_frontier,
        "model_band": d.model_band,
        "frontier_model": d.frontier_model,
        "learned_policy": d.learned_policy,
        "features": d.features,
        "router_version_id": d.router_version_id,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn learned_policy() -> Value {
        json!({
            "confidence_threshold": 0.72,
            "heads": {
                "worker_path": {
                    "thin_local": {
                        "bias": 0.1,
                        "weights": { "text_len": 0.2, "has_implement": 0.5 }
                    },
                    "substantive_rlm": {
                        "bias": 0.0,
                        "weights": { "text_len": 0.1, "has_implement": -0.2 }
                    }
                }
            }
        })
    }

    fn evidence_context() -> TraceRouterEvidenceContext {
        TraceRouterEvidenceContext {
            decision_id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            task_id: Some(Uuid::from_u128(3)),
            run_id: Some(Uuid::from_u128(4)),
            trace_id: Some(Uuid::from_u128(5)),
            decided_at: DateTime::from_timestamp_millis(1_700_000_000_000).unwrap(),
            evidence_refs: Vec::new(),
        }
    }

    fn decision_with_prediction(escalate: bool) -> TraceRouterDecision {
        let features = json!({"text_len": 3, "has_implement": true});
        let policy = learned_policy();
        let prediction = predict_worker_path_learned_evidence(&features, &policy).unwrap();
        TraceRouterDecision {
            head: "worker_path".into(),
            decision: prediction.chosen_action.clone(),
            confidence: prediction.confidence,
            escalate_to_frontier: escalate,
            model_band: if escalate { "frontier" } else { "local" }.into(),
            frontier_model: escalate.then(|| "frontier-model".into()),
            learned_policy: true,
            features: features.clone(),
            router_version_id: Some(Uuid::from_u128(6)),
            learned_prediction: Some(prediction),
            policy_digest: trace_router_policy_digest(&policy),
            input_digest: trace_router_input_digest(&features),
            gate_reason_codes: if escalate {
                vec![super::super::decision_evidence::FallbackReasonCode::RiskHigh]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn gate_escalates_without_learned_policy() {
        let pol = json!({ "confidence_threshold": 0.72 });
        assert!(apply_gate(0.9, &pol, Some("medium"), false, false));
        assert!(!apply_gate(0.9, &pol, Some("medium"), false, true));
        assert!(apply_gate(0.5, &pol, Some("medium"), false, true));
        assert!(apply_gate(0.9, &pol, Some("high"), false, true));
        assert!(apply_gate(0.9, &pol, Some("medium"), true, true));
    }

    #[test]
    fn label_uses_prior_on_success_no_tools() {
        let prior = PriorRouterDecision {
            decision: "thin_local".into(),
            confidence: 0.9,
            escalate: false,
            router_version_id: None,
        };
        let (label, src) = label_from_unified_record("success", 0, 0, Some(&prior));
        assert_eq!(label, "thin_local");
        assert_eq!(src, "prior_decision_success");
    }

    #[test]
    fn features_detect_meta_question() {
        let f = extract_worker_path_features("what are your capabilities?");
        assert_eq!(f["meta_question"], true);
    }

    #[test]
    fn learned_policy_detection() {
        let pol = json!({
            "heads": {
                "worker_path": {
                    "thin_local": { "bias": 0.0, "weights": { "text_len": 0.1 } },
                    "substantive_rlm": { "bias": 0.0, "weights": { "text_len": -0.1 } },
                }
            }
        });
        assert!(policy_has_learned_weights(&pol));
    }

    #[test]
    fn learned_prediction_preserves_both_labels_scores_probabilities_and_factors() {
        let features = json!({"text_len": 3, "has_implement": true});
        let prediction =
            predict_worker_path_learned_evidence(&features, &learned_policy()).unwrap();
        assert_eq!(prediction.chosen_action, "thin_local");
        assert!((prediction.confidence - 0.750_260_105_595_117_7).abs() < 1e-12);
        assert_eq!(prediction.candidates.len(), 2);

        let thin = &prediction.candidates[0];
        let substantive = &prediction.candidates[1];
        assert_eq!(thin.action, "thin_local");
        assert!((thin.raw_score - 1.2).abs() < 1e-12);
        assert_eq!(thin.factors[0].name, "has_implement");
        assert!((thin.factors[0].contribution - 0.5).abs() < 1e-12);
        assert_eq!(substantive.action, "substantive_rlm");
        assert!((substantive.raw_score - 0.1).abs() < 1e-12);
        let probability_sum = thin.probability.unwrap() + substantive.probability.unwrap();
        assert!((probability_sum - 1.0).abs() < 1e-12);
    }

    #[test]
    fn learned_prediction_keeps_existing_thin_tie_break() {
        let features = json!({"text_len": 3});
        let policy = json!({
            "heads": {"worker_path": {
                "thin_local": {"bias": 0.0, "weights": {}},
                "substantive_rlm": {"bias": 0.0, "weights": {}}
            }}
        });
        let prediction = predict_worker_path_learned_evidence(&features, &policy).unwrap();
        assert_eq!(prediction.chosen_action, "thin_local");
        assert_eq!(prediction.confidence, 0.5);
    }

    #[test]
    fn gate_reasons_preserve_multiple_simultaneous_causes() {
        use super::super::decision_evidence::FallbackReasonCode;
        let reasons = gate_reason_codes(0.4, &learned_policy(), Some("critical"), true, true);
        assert_eq!(
            reasons,
            vec![
                FallbackReasonCode::NovelCluster,
                FallbackReasonCode::ConfidenceBelowThreshold,
                FallbackReasonCode::RiskCritical,
            ]
        );
        assert!(apply_gate(
            0.4,
            &learned_policy(),
            Some("critical"),
            true,
            true
        ));
    }

    #[test]
    fn evidence_keeps_model_choice_when_gate_routes_to_frontier() {
        let decision = decision_with_prediction(true);
        let evidence = decision_evidence(&decision, evidence_context())
            .unwrap()
            .unwrap();
        let value = serde_json::to_value(evidence).unwrap();
        assert_eq!(value["chosen_action"], "thin_local");
        assert_eq!(value["effective_action"], "frontier");
        assert_eq!(value["fallback"]["requested_action"], "thin_local");
        assert_eq!(value["fallback"]["effective_action"], "frontier");
        assert_eq!(value["fallback"]["reason_codes"][0], "risk_high");
        assert_eq!(value["candidates"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn evidence_has_no_fallback_without_gate_and_uses_canonical_digests() {
        let decision = decision_with_prediction(false);
        let expected_policy_digest = decision.policy_digest.clone();
        let expected_input_digest = decision.input_digest.clone();
        let evidence = decision_evidence(&decision, evidence_context())
            .unwrap()
            .unwrap();
        let value = serde_json::to_value(evidence).unwrap();
        assert!(value.get("fallback").is_none());
        assert_eq!(value["policy_digest"], expected_policy_digest);
        assert_eq!(value["input_digest"], expected_input_digest);
    }

    #[test]
    fn evidence_returns_none_without_actual_learned_posterior() {
        let mut decision = decision_with_prediction(false);
        decision.learned_prediction = None;
        decision.confidence = 0.99;
        assert!(decision_evidence(&decision, evidence_context())
            .unwrap()
            .is_none());
    }

    #[test]
    fn persistence_payload_preserves_validated_evidence_identity_and_precision() {
        let decision = decision_with_prediction(true);
        let context = evidence_context();
        let payload = decision_persistence_payload(
            &decision,
            context.clone(),
            "execute-worker",
            Some("high"),
        );

        assert_eq!(payload["schema"], TRACE_ROUTER_DECISION_PROJECTION_SCHEMA);
        assert_eq!(payload["decision_id"], context.decision_id.to_string());
        assert_eq!(payload["decided_at"], json!(context.decided_at));
        assert_eq!(payload["confidence"], json!(decision.confidence));
        assert_eq!(payload["decision_evidence_status"]["state"], "available");
        assert_eq!(
            payload["decision_evidence_status"]["reason_code"],
            "validated_decision_evidence"
        );
        assert_eq!(
            payload["decision_evidence"]["candidates"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            payload["decision_evidence"]["fallback"]["reason_codes"][0],
            "risk_high"
        );
        assert!(payload["decision_evidence"]["evidence_refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reference| reference["kind"] == "trace_router_decision"));
    }

    #[test]
    fn persistence_payload_marks_missing_posterior_not_applicable() {
        let mut decision = decision_with_prediction(false);
        decision.learned_prediction = None;
        decision.confidence = 0.99;
        let payload =
            decision_persistence_payload(&decision, evidence_context(), "execute-worker", None);

        assert_eq!(
            payload["decision_evidence_status"]["state"],
            "not_applicable"
        );
        assert_eq!(
            payload["decision_evidence_status"]["reason_code"],
            "learned_posterior_unavailable"
        );
        assert!(payload["decision_evidence"].is_null());
    }

    #[test]
    fn persistence_payload_records_invalid_projection_without_changing_route() {
        let mut decision = decision_with_prediction(false);
        let chosen_before = decision.decision.clone();
        decision.learned_prediction.as_mut().unwrap().candidates[0].raw_score = 99.0;
        let payload =
            decision_persistence_payload(&decision, evidence_context(), "execute-worker", None);

        assert_eq!(decision.decision, chosen_before);
        assert_eq!(payload["decision_evidence_status"]["state"], "invalid");
        assert_eq!(
            payload["decision_evidence_status"]["reason_code"],
            "raw_score_recomposition_mismatch"
        );
        assert!(payload["decision_evidence_status"]["field"].is_string());
        assert!(payload["decision_evidence"].is_null());
    }
}
