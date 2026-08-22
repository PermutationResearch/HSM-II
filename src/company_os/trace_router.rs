//! Trace router lane — small-model routing from production traces (not an LLM router).
//!
//! Unified export → offline train → delta/activate → serve `{decision, confidence}` → gate frontier model band.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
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

pub fn skip_delta_verify() -> bool {
    env_flags::trace_router_skip_verify()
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

fn export_root() -> PathBuf {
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

fn score_label(features: &Value, weights: &Value) -> f64 {
    let bias = weights.get("bias").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let w = weights
        .get("weights")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut s = bias;
    for (k, fv) in features.as_object().unwrap_or(&serde_json::Map::new()) {
        let x = match fv {
            Value::Bool(b) => f64::from(*b),
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            _ => 0.0,
        };
        if let Some(wk) = w.get(k).and_then(|v| v.as_f64()) {
            s += wk * x;
        }
    }
    s
}

fn softmax2(a: f64, b: f64) -> (f64, f64) {
    let m = a.max(b);
    let ea = (a - m).exp();
    let eb = (b - m).exp();
    let z = ea + eb;
    (ea / z, eb / z)
}

/// Predict from learned weights only. Returns None when policy lacks trained heads.
pub fn predict_worker_path_learned(features: &Value, policy: &Value) -> Option<(String, f64)> {
    let heads = policy.get("heads")?.get("worker_path")?;
    let thin_w = heads.get("thin_local")?;
    let sub_w = heads.get("substantive_rlm")?;
    if !policy_has_learned_weights(policy) {
        return None;
    }
    let thin_s = score_label(features, thin_w);
    let sub_s = score_label(features, sub_w);
    let (p_thin, p_sub) = softmax2(thin_s, sub_s);
    if p_thin >= p_sub {
        Some(("thin_local".into(), p_thin))
    } else {
        Some(("substantive_rlm".into(), p_sub))
    }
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
    if !learned {
        return true;
    }
    let tau = confidence_threshold(policy);
    if novel_cluster {
        return true;
    }
    if confidence < tau {
        return true;
    }
    let risk = risk_level.unwrap_or("medium").to_ascii_lowercase();
    matches!(risk.as_str(), "high" | "critical")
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
            _ => (json!({}), None),
        }
    } else {
        (json!({}), None)
    };

    let learned = policy_has_learned_weights(&policy);
    let (decision, confidence) = if trace_router_enabled() {
        if let Some((d, c)) = predict_worker_path_learned(&features, &policy) {
            (d, c)
        } else {
            ("substantive_rlm".into(), 0.0)
        }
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
    let escalate =
        trace_router_enabled() && apply_gate(confidence, &policy, risk_level, novel, learned);
    let model_band = if escalate { "frontier" } else { "local" }.to_string();
    let frontier_model = if escalate {
        Some(frontier_model_for_escalation(
            &std::env::var("DEFAULT_LLM_MODEL").unwrap_or_else(|_| "llama3.2".into()),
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
        features,
        router_version_id: version_id,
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
) {
    let _ = sqlx::query(
        r#"INSERT INTO trace_router_decisions
           (company_id, router_version_id, head, decision, confidence, escalate, risk_level, features, task_id, run_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(company_id)
    .bind(d.router_version_id)
    .bind(&d.head)
    .bind(&d.decision)
    .bind(d.confidence as f32)
    .bind(d.escalate_to_frontier)
    .bind(risk_level)
    .bind(SqlxJson(&serde_json::json!({
        "features": d.features,
        "model_band": d.model_band,
        "frontier_model": d.frontier_model,
        "learned_policy": d.learned_policy,
        "path": path,
    })))
    .bind(task_id)
    .bind(run_id)
    .execute(pool)
    .await;

    if let Some(rid) = run_id {
        mirror_decision_on_trace(pool, rid, d).await;
    }
}

/// Merge router decision into the trace header when the run trace already exists.
pub async fn mirror_decision_on_trace(pool: &PgPool, run_id: Uuid, d: &TraceRouterDecision) {
    let snap = router_context_json(d);
    let _ = sqlx::query(
        r#"UPDATE agent_run_traces
           SET context_snapshot = context_snapshot || jsonb_build_object('trace_router', $2::jsonb)
           WHERE run_id = $1"#,
    )
    .bind(run_id)
    .bind(SqlxJson(&snap))
    .execute(pool)
    .await;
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
    if outcome == "success" && tools == 0 {
        if let Some(p) = prior {
            return (p.decision.clone(), "prior_decision_success");
        }
        return ("thin_local".into(), "outcome_no_tools");
    }
    if tools > 0 {
        return ("substantive_rlm".into(), "outcome_with_tools");
    }
    if outcome != "success" {
        return ("substantive_rlm".into(), "outcome_failure");
    }
    ("thin_local".into(), "outcome_default")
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
    let _ = w.flush();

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

/// Run offline train + activate (invoked from automation_jobs handler).
pub async fn train_and_activate_from_export(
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
    let out = run_trace_router_train(&mut cmd)?;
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
    activate_policy_version(
        pool,
        company_id,
        &policy,
        &format!("Nightly train from {export_path}"),
        "nightly_train_tick",
        &evidence,
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

fn run_trace_router_train(cmd: &mut std::process::Command) -> Result<std::process::Output, String> {
    const MAX_TRAIN_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
    let timeout = trace_router_train_timeout();
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("train spawn: {e}"))?;
    let started = Instant::now();
    let output = loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                break child
                    .wait_with_output()
                    .map_err(|e| format!("train wait: {e}"))?;
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("train timed out after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("train wait: {e}")),
        }
    };
    if output.stdout.len() > MAX_TRAIN_OUTPUT_BYTES || output.stderr.len() > MAX_TRAIN_OUTPUT_BYTES
    {
        return Err(format!(
            "train output too large (max {MAX_TRAIN_OUTPUT_BYTES} bytes)"
        ));
    }
    Ok(output)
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
pub async fn activate_policy_version_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    policy: &Value,
    title: &str,
    activated_by: &str,
    evidence: &Value,
    source_delta_id: Option<Uuid>,
) -> Result<Uuid, sqlx::Error> {
    let version = format!("router-{}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ"));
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

pub async fn activate_policy_version(
    pool: &PgPool,
    company_id: Uuid,
    policy: &Value,
    title: &str,
    activated_by: &str,
    evidence: &Value,
    source_delta_id: Option<Uuid>,
) -> Result<Uuid, sqlx::Error> {
    let version = format!("router-{}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ"));
    sqlx::query(
        "UPDATE trace_router_versions SET is_active = false WHERE company_id = $1 AND is_active",
    )
    .bind(company_id)
    .execute(pool)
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
    .fetch_one(pool)
    .await?;
    Ok(id)
}

/// Transaction-bound core of `activate_trace_router_delta`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `activate_trace_router_delta` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn activate_trace_router_delta_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    delta_id: Uuid,
    activated_by: &str,
) -> Result<Uuid, String> {
    #[derive(sqlx::FromRow)]
    struct DeltaRow {
        status: String,
        title: String,
        policy: SqlxJson<Value>,
        evidence: SqlxJson<Value>,
    }
    let row: DeltaRow = sqlx::query_as(
        r#"SELECT status, title, policy, evidence FROM trace_router_deltas
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "delta not found".to_string())?;
    if row.status != "approved_review" && !skip_delta_verify() {
        return Err(format!(
            "delta status is {} (need approved_review)",
            row.status
        ));
    }
    activate_policy_version_tx(
        &mut *tx,
        company_id,
        &row.policy.0,
        &row.title,
        activated_by,
        &row.evidence.0,
        Some(delta_id),
    )
    .await
    .map_err(|e| e.to_string())
}

pub async fn activate_trace_router_delta(
    pool: &PgPool,
    company_id: Uuid,
    delta_id: Uuid,
    activated_by: &str,
) -> Result<Uuid, String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    let version_id =
        activate_trace_router_delta_tx(&mut tx, company_id, delta_id, activated_by).await?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(version_id)
}

#[derive(Deserialize)]
struct ActivateBody {
    policy: Value,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    activated_by: Option<String>,
    #[serde(default)]
    evidence: Option<Value>,
}

async fn activate_trace_router(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ActivateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if !body.policy.is_object() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "policy must be a JSON object" })),
        ));
    }
    let activated_by = body.activated_by.as_deref().unwrap_or("trace_router_train");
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
    let id = activate_policy_version_tx(
        &mut tx,
        company_id,
        &body.policy,
        body.title.as_deref().unwrap_or("Trace router activation"),
        activated_by,
        &body.evidence.clone().unwrap_or(json!({})),
        None,
    )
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
        "trace_router_activated",
        "trace_router_version",
        &id.to_string(),
        json!({ "activated_by": activated_by, "is_active": true }),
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
        "router_version_id": id,
        "is_active": true,
    })))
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
    let auto = body.auto_approve.unwrap_or(false) || skip_delta_verify();
    let status = if auto {
        "approved_review"
    } else {
        "pending_review"
    };
    let review_decision = if auto { Some("approve") } else { None };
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
    .bind(body.proposed_by.as_deref().unwrap_or("meta_harness"))
    .bind(status)
    .bind(review_decision)
    .bind(if auto { Some("auto") } else { None::<&str> })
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
        json!({ "status": status, "source": body.source }),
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
        json!({ "ok": true, "delta_id": id, "status": status }),
    ))
}

async fn list_trace_router_deltas(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        r#"SELECT id, source, title, status FROM trace_router_deltas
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
        "deltas": rows.iter().map(|(id, src, title, status)| json!({
            "id": id, "source": src, "title": title, "status": status,
        })).collect::<Vec<_>>(),
    })))
}

async fn activate_trace_router_delta_route(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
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
    let id = activate_trace_router_delta_tx(&mut tx, company_id, delta_id, "operator")
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "trace_router_delta_activated",
        "trace_router_version",
        &id.to_string(),
        json!({ "source_delta_id": delta_id, "is_active": true }),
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
            "policy": pol.0,
            "learned_weights": policy_has_learned_weights(&pol.0),
            "enabled_env": trace_router_enabled(),
        }),
        None => json!({ "active": false, "enabled_env": trace_router_enabled() }),
    }))
}

#[derive(Deserialize)]
struct ExportBody {
    #[serde(default)]
    window_days: Option<i32>,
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
    // File writing happens first and outside any transaction; only the audit record is committed
    // with the authority revalidation.
    let (path, count) = write_trace_export_file(pool, company_id, days)
        .await
        .map_err(err500)?;
    let mut tx = pool.begin().await.map_err(err500)?;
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
}
