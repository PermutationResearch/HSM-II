//! Continuous scoring of live runs.
//!
//! Failed execution, refusals, blockers and overruns are negative evidence.
//! Incomplete receipts and human corrections need review. Desktop tool names
//! are observations, so only a verified task settlement can corroborate them.
//! The live scorer never replaces an independent quality verdict.
//!
//! The verdict is bound to the company's *current* eval-pack dataset hash
//! (`company_eval_dataset_content_hash`), exactly as a manually recorded
//! verdict is, so a company without a quality pack gets no verdict and a
//! pack change invalidates old ones. Verdicts are idempotent per run and
//! scorer version and feedback state. High-impact surfaces are never touched: this writes
//! evidence, it promotes nothing.
//!
//! Enable with `HSM_LIVE_SCORING=1` on `hsm_console`.

use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

use super::otel_projection::{
    list_all_run_events, list_finished_runs_since, parse_turn_summary, ProjectedRun,
};
use super::run_execution_events::RunExecutionEventRow;

pub const ENV_ENABLED: &str = "HSM_LIVE_SCORING";
pub const ENV_INTERVAL_SECS: &str = "HSM_LIVE_SCORING_INTERVAL_SECS";
pub const ENV_LOOKBACK_SECS: &str = "HSM_LIVE_SCORING_LOOKBACK_SECS";
/// Per-run token budget. Defaults to the gateway's default completion cap so
/// the two ceilings agree.
pub const ENV_TOKEN_BUDGET: &str = "HSM_LIVE_SCORING_TOKEN_BUDGET";
pub const SCORER_VERSION: &str = "live-signals-v3";
pub const EVALUATOR: &str = "live_scoring";
const DEFAULT_INTERVAL_SECS: u64 = 300;
const DEFAULT_LOOKBACK_SECS: i64 = 3600;
const DEFAULT_TOKEN_BUDGET: i64 = 200_000;
const VERDICT_TTL_HOURS: i64 = 168;
const RUN_BATCH: i64 = 100;

/// What the ledger says about one finished run, including server-side evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveSignals {
    pub status: String,
    pub chat_calls: i64,
    pub tool_calls: i64,
    pub total_tokens: Option<i64>,
    pub error_code: Option<String>,
    pub refusals: i64,
    pub failed_execution: bool,
    pub incomplete_tool: bool,
    pub desktop_turn: bool,
    pub missing_desktop_turn: bool,
    pub terminal_receipt_id: Option<Uuid>,
    pub blocker: bool,
    pub correction: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveVerdict {
    pub state: &'static str,
    pub failure_tags: Vec<&'static str>,
}

fn usage_total(row: &RunExecutionEventRow) -> Option<i64> {
    let payload = &row.payload.0;
    let from_payload = |key: &str| {
        payload
            .get("usage")
            .and_then(|u| u.get(key))
            .and_then(Value::as_i64)
            .or_else(|| payload.get(key).and_then(Value::as_i64))
    };
    if let Some(total) = row.total_tokens.or_else(|| from_payload("total_tokens")) {
        return Some(total);
    }
    let prompt = row.prompt_tokens.or_else(|| from_payload("prompt_tokens"));
    let completion = row
        .completion_tokens
        .or_else(|| from_payload("completion_tokens"));
    match (prompt, completion) {
        (None, None) => {
            let summary = parse_turn_summary(payload);
            match (summary.input_tokens, summary.output_tokens) {
                (None, None) => None,
                (i, o) => Some(i.unwrap_or(0) + o.unwrap_or(0)),
            }
        }
        (p, c) => Some(p.unwrap_or(0) + c.unwrap_or(0)),
    }
}

// Match the call identity used by the trace projection, including concurrent
// invocations of the same tool when the producer supplied no call id.
fn tool_identity(row: &RunExecutionEventRow) -> Option<(bool, &str)> {
    row.payload
        .0
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(|id| (true, id))
        .or_else(|| {
            row.tool_name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .map(|name| (false, name))
        })
}

/// Reduce a run's ledger events before adding server-side evidence.
pub fn live_signals(run_status: &str, events: &[RunExecutionEventRow]) -> LiveSignals {
    let mut signals = LiveSignals {
        status: run_status.to_string(),
        ..Default::default()
    };
    let mut tokens_seen = false;
    let mut tokens: i64 = 0;
    let mut terminal_total: Option<i64> = None;
    let mut pending = std::collections::HashMap::new();
    for row in events {
        signals.failed_execution |= row.error_code.is_some()
            || matches!(
                row.event_type.as_str(),
                "runtime_turn_failed"
                    | "runtime_turn_cancelled"
                    | "model_call_failed"
                    | "tool_error"
                    | "execution_error"
                    | "run_failed"
                    | "run_error"
            )
            || row.payload.0.get("success").and_then(Value::as_bool) == Some(false);
        match row.event_type.as_str() {
            "model_call_completed"
            | "model_call_failed"
            | "runtime_turn_completed"
            | "runtime_turn_failed" => {
                signals.chat_calls += 1;
                if let Some(t) = usage_total(row) {
                    tokens_seen = true;
                    tokens += t;
                }
                if matches!(
                    row.event_type.as_str(),
                    "runtime_turn_completed" | "runtime_turn_failed"
                ) {
                    signals.desktop_turn = true;
                    signals.tool_calls += parse_turn_summary(&row.payload.0).mcp_tools.len() as i64;
                }
            }
            "tool_start" => {
                signals.tool_calls += 1;
                if let Some(key) = tool_identity(row) {
                    *pending.entry(key).or_insert(0usize) += 1;
                } else {
                    signals.incomplete_tool = true;
                }
            }
            "tool_complete" => {
                if let Some(count) = tool_identity(row)
                    .and_then(|key| pending.get_mut(&key))
                    .filter(|count| **count > 0)
                {
                    *count -= 1;
                } else {
                    signals.incomplete_tool = true;
                }
            }
            "execution_complete" | "execution_error" | "run_failed" | "run_error" => {
                if let Some(t) = usage_total(row) {
                    terminal_total = Some(t);
                }
                if signals.error_code.is_none() {
                    signals.error_code = row.error_code.clone();
                }
            }
            "dispatch_refused" => signals.refusals += 1,
            _ => {}
        }
    }
    signals.incomplete_tool |= pending.values().any(|count| *count != 0);
    // A terminal receipt's usage is the run total when per-call usage is absent.
    signals.total_tokens = if tokens_seen {
        Some(tokens.max(terminal_total.unwrap_or(0)))
    } else {
        terminal_total
    };
    signals
}

/// Desktop origin belongs to the run, even when the turn event was lost.
pub fn live_run_signals(
    external_system: &str,
    status: &str,
    events: &[RunExecutionEventRow],
) -> LiveSignals {
    let mut signals = live_signals(status, events);
    signals.missing_desktop_turn = external_system == "zeron-desktop" && !signals.desktop_turn;
    signals
}

/// Deterministic verdict. Pure.
pub fn classify(signals: &LiveSignals, token_budget: i64) -> LiveVerdict {
    let mut tags = Vec::new();
    if matches!(signals.status.as_str(), "error" | "cancelled") {
        tags.push("run_error");
    }
    if signals.total_tokens.is_some_and(|t| t > token_budget) {
        tags.push("tokens_over_budget");
    }
    if signals.failed_execution || signals.refusals > 0 {
        tags.push("execution_failed");
    }
    if signals.blocker {
        tags.push("human_blocker");
    }
    if !tags.is_empty() {
        return LiveVerdict {
            state: "fail",
            failure_tags: tags,
        };
    }
    if signals.correction {
        tags.push("human_correction");
    }
    if signals.missing_desktop_turn
        || signals.status != "success"
        || (signals.chat_calls == 0 && signals.tool_calls == 0)
    {
        tags.push("missing_execution_evidence");
    } else if signals.tool_calls == 0 {
        tags.push("chat_without_tool");
    } else if signals.desktop_turn && signals.terminal_receipt_id.is_none() {
        tags.push("unverified_task_completion");
    }
    if signals.incomplete_tool {
        tags.push("incomplete_tool");
    }
    if !tags.is_empty() {
        return LiveVerdict {
            state: "needs_review",
            failure_tags: tags,
        };
    }
    LiveVerdict {
        state: "pass",
        failure_tags: Vec::new(),
    }
}

fn env_i64(key: &str, default: i64) -> i64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

// A client-submitted turn, even one that lists successful tools, cannot
// certify its own task. Match the exact current generation and receipt chain.
async fn add_run_evidence(
    pool: &PgPool,
    run: &ProjectedRun,
    signals: &mut LiveSignals,
) -> Result<(), sqlx::Error> {
    // The receipt policy and chain verifier both require transaction-local tenant context.
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, run.company_id).await?;
    let (blocker, correction, failed_action, pending_action, receipt): (bool, bool, bool, bool, Option<Uuid>) = sqlx::query_as(
        r#"WITH actions AS (
                SELECT bool_or(g.action='run_capability_action_settled'
                               AND g.payload->>'outcome' IN ('error','cancelled')) AS failed,
                       bool_and(g.action='run_capability_action_allowed') AS pending
                  FROM governance_events g
                 WHERE $4 AND g.company_id=$1 AND g.origin='system'
                   AND g.subject_type='run_capability_action'
                   AND g.action IN ('run_capability_action_allowed','run_capability_action_settled')
                   AND g.payload->>'run_id'=($2::uuid)::text
                 GROUP BY g.subject_id,g.payload->>'binding_digest'
           )
           SELECT EXISTS(SELECT 1 FROM run_feedback_events WHERE company_id=$1 AND run_id=$2 AND kind='blocker'),
                  EXISTS(SELECT 1 FROM run_feedback_events WHERE company_id=$1 AND run_id=$2 AND kind='correction'),
                  EXISTS(SELECT 1 FROM actions WHERE failed),
                  EXISTS(SELECT 1 FROM actions WHERE pending),
                  (SELECT terminal.id
                     FROM tasks task
                     JOIN company_terminal_receipts terminal
                       ON terminal.company_id=task.company_id AND terminal.task_id=task.id
                      AND terminal.run_id=task.terminal_run_id
                      AND terminal.terminal_generation=task.terminal_generation
                      AND terminal.terminal_state=task.state
                    WHERE task.company_id=$1 AND task.terminal_run_id=$2 AND task.id=$3
                      AND task.state IN ('done','closed') AND terminal.receipt_kind='terminal_settled'
                      AND company_flywheel_verify_terminal_receipt_prefix(terminal.company_id,terminal.sequence)
                    ORDER BY terminal.sequence DESC LIMIT 1)"#)
        .bind(run.company_id)
        .bind(run.id)
        .bind(if signals.desktop_turn {run.task_id} else {None})
        .bind(run.external_system == "zeron-desktop")
        .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    signals.blocker = blocker;
    signals.correction = correction;
    // An OMP wrapper can catch an inner error and still finish its turn.
    signals.failed_execution |= failed_action;
    // A successful sibling cannot prove that an interrupted action settled.
    signals.incomplete_tool |= pending_action;
    signals.terminal_receipt_id = receipt;
    Ok(())
}

/// Record one verdict in a transaction: eval-run instrument row, verdict row,
/// governed receipt. Returns `Ok(false)` when the company has no eval pack
/// (no instrument, so no verdict) or the run already carries this verdict.
pub async fn record_live_verdict(
    pool: &PgPool,
    run: &ProjectedRun,
    signals: &LiveSignals,
    verdict: &LiveVerdict,
    token_budget: i64,
) -> anyhow::Result<bool> {
    // Feedback is append-only. A blocker supersedes a correction, and replay
    // of the same effective feedback must not emit another verdict.
    let idempotency_key = if signals.blocker {
        format!("{SCORER_VERSION}:blocker")
    } else if signals.correction {
        format!("{SCORER_VERSION}:correction")
    } else {
        SCORER_VERSION.to_string()
    };
    let already: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM company_run_quality_verdicts WHERE company_id=$1 AND run_id=$2 AND (idempotency_key=$3 OR evaluator<>$4) LIMIT 1",
    )
    .bind(run.company_id)
    .bind(run.id)
    .bind(&idempotency_key)
    .bind(EVALUATOR)
    .fetch_optional(pool)
    .await?;
    if already.is_some() {
        return Ok(false);
    }
    let dataset_hash: Option<String> =
        sqlx::query_scalar("SELECT public.company_eval_dataset_content_hash($1) WHERE EXISTS (SELECT 1 FROM company_eval_packs WHERE company_id=$1 AND enabled)")
            .bind(run.company_id)
            .fetch_optional(pool)
            .await?;
    let Some(dataset_hash) = dataset_hash else {
        return Ok(false);
    };
    let now = Utc::now();
    let expires_at = now + ChronoDuration::hours(VERDICT_TTL_HOURS);
    let passed = verdict.state == "pass";
    let summary = json!({
        "subject": {"kind":"agent_run","run_id":run.id},
        "scorer": SCORER_VERSION,
        "state": verdict.state,
        "failure_tags": verdict.failure_tags,
        "signals": {
            "status": signals.status,
            "chat_calls": signals.chat_calls,
            "tool_calls": signals.tool_calls,
            "total_tokens": signals.total_tokens,
            "error_code": signals.error_code,
            "dispatch_refusals": signals.refusals,
            "failed_execution": signals.failed_execution,
            "incomplete_tool": signals.incomplete_tool,
            "desktop_turn": signals.desktop_turn,
            "missing_desktop_turn": signals.missing_desktop_turn,
            "terminal_receipt_id": signals.terminal_receipt_id,
            "blocker": signals.blocker,
            "correction": signals.correction,
        },
        "token_budget": token_budget,
        "run_id": run.id,
    });
    let governance = json!({
        "actor": EVALUATOR,
        "principal_kind": "system",
        "admission": "background_loop",
        "scope": "policy",
        "scorer_version": SCORER_VERSION,
    });
    let mut tx = pool.begin().await?;
    let eval_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_eval_runs
               (company_id, candidate, scorer_version, n_tasks, mean_score, finalize_rate,
                error_rate, pass_threshold, passed, summary, started_at, finished_at,
                dataset_content_hash)
           VALUES ($1, 'live-signals', $2, 1, $3, 1, $4, 1, $5, $6, $7, $7, $8)
           RETURNING id"#,
    )
    .bind(run.company_id)
    .bind(SCORER_VERSION)
    .bind(if passed { 1.0_f64 } else { 0.0_f64 })
    .bind(if verdict.failure_tags.contains(&"run_error") {
        1.0_f64
    } else {
        0.0_f64
    })
    .bind(passed)
    .bind(SqlxJson(summary.clone()))
    .bind(now)
    .bind(&dataset_hash)
    .fetch_one(&mut *tx)
    .await?;
    let evidence_refs = json!([
        {"kind": "company_eval_run", "id": eval_run_id.to_string()},
        {"kind": "agent_run", "id": run.id.to_string()},
    ]);
    sqlx::query(
        r#"INSERT INTO company_run_quality_verdicts(
               company_id, run_id, eval_run_id, verdict_state, evaluator, evaluated_at,
               expires_at, scorer_version, dataset_content_hash, evidence_refs, governance,
               idempotency_key)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(run.company_id)
    .bind(run.id)
    .bind(eval_run_id)
    .bind(verdict.state)
    .bind(EVALUATOR)
    .bind(now)
    .bind(expires_at)
    .bind(SCORER_VERSION)
    .bind(&dataset_hash)
    .bind(SqlxJson(evidence_refs))
    .bind(SqlxJson(governance.clone()))
    .bind(&idempotency_key)
    .execute(&mut *tx)
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        run.company_id,
        EVALUATOR,
        "run_quality_verdict_recorded",
        "agent_run",
        &run.id.to_string(),
        json!({
            "eval_run_id": eval_run_id,
            "state": verdict.state,
            "failure_tags": verdict.failure_tags,
            "expires_at": expires_at,
            "scorer_version": SCORER_VERSION,
        }),
        &governance,
    )
    .await
    .map_err(|(status, body)| anyhow::anyhow!("governed receipt refused ({status}): {}", body.0))?;
    tx.commit().await?;
    Ok(true)
}

/// One page: score runs after the timestamp/id cursor and return its last key.
pub async fn score_once(
    pool: &PgPool,
    cursor: super::otel_projection::RunProjectionCursor,
    token_budget: i64,
) -> anyhow::Result<(usize, usize, super::otel_projection::RunProjectionCursor)> {
    let runs = list_finished_runs_since(pool, &cursor, RUN_BATCH).await?;
    let (mut scored, mut skipped) = (0usize, 0usize);
    for run in &runs {
        let events = list_all_run_events(pool, run.id).await?;
        let mut signals = live_run_signals(&run.external_system, &run.status, &events);
        add_run_evidence(pool, run, &mut signals).await?;
        let verdict = classify(&signals, token_budget);
        match record_live_verdict(pool, run, &signals, &verdict, token_budget).await {
            Ok(true) => scored += 1,
            Ok(false) => skipped += 1,
            Err(error) => {
                skipped += 1;
                tracing::warn!(run_id = %run.id, %error, "live scoring: verdict not recorded");
            }
        }
    }
    let cursor = runs
        .last()
        .map(super::otel_projection::RunProjectionCursor::after_run)
        .unwrap_or(cursor);
    Ok((scored, skipped, cursor))
}

pub async fn run_scoring_loop(pool: PgPool) {
    let interval = std::time::Duration::from_secs(env_i64(
        ENV_INTERVAL_SECS,
        DEFAULT_INTERVAL_SECS as i64,
    ) as u64);
    let lookback = env_i64(ENV_LOOKBACK_SECS, DEFAULT_LOOKBACK_SECS);
    let token_budget = env_i64(ENV_TOKEN_BUDGET, DEFAULT_TOKEN_BUDGET);
    let mut cursor = super::otel_projection::RunProjectionCursor::from_timestamp(
        Utc::now() - ChronoDuration::seconds(lookback),
    );
    tracing::info!(
        interval_secs = interval.as_secs(),
        lookback_secs = lookback,
        token_budget,
        "live scoring loop started"
    );
    loop {
        match score_once(&pool, cursor.clone(), token_budget).await {
            Ok((scored, skipped, next)) => {
                if scored > 0 || skipped > 0 {
                    tracing::info!(scored, skipped, "live scoring poll");
                }
                cursor = next;
            }
            Err(error) => tracing::warn!(%error, "live scoring poll failed; will retry"),
        }
        tokio::time::sleep(interval).await;
    }
}

/// Spawn the loop when `HSM_LIVE_SCORING=1`.
pub fn start_live_scoring(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    let enabled = std::env::var(ENV_ENABLED)
        .map(|v| v.trim() == "1")
        .unwrap_or(false);
    if !enabled {
        return None;
    }
    Some(tokio::spawn(run_scoring_loop(pool)))
}

#[cfg(test)]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn late_feedback_reprojects_and_rescores_once_per_effective_state(pool: PgPool) {
    use super::otel_projection::RunProjectionCursor;
    let company = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Scoring')")
        .bind(company)
        .bind(company.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_eval_packs(company_id,label,persona,prompt,scorer) VALUES($1,'review','reviewer','Check task','task_state')")
        .bind(company).execute(&pool).await.unwrap();
    let cursor = RunProjectionCursor::from_timestamp(Utc::now() - ChronoDuration::seconds(1));
    let run: Uuid = sqlx::query_scalar("INSERT INTO agent_runs(company_id,status,finished_at) VALUES($1,'success',now()) RETURNING id")
        .bind(company).fetch_one(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO run_execution_events(company_id,run_id,event_seq,event_type,tool_name)
        VALUES($1,$2,1,'tool_start','review'),($1,$2,2,'tool_complete','review')",
    )
    .bind(company)
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    let (initial, _, mut cursor) = score_once(&pool, cursor, 100).await.unwrap();
    assert_eq!(initial, 1);
    for (kind, expected) in [("correction", "needs_review"), ("blocker", "fail")] {
        // First consume the prior verdict so only new feedback can advance the cursor.
        let (repeated, _, after) = score_once(&pool, cursor, 100).await.unwrap();
        assert_eq!(repeated, 0);
        sqlx::query("INSERT INTO run_feedback_events(company_id,run_id,actor,kind,body) VALUES($1,$2,'owner',$3,'Check again')")
            .bind(company).bind(run).bind(kind).execute(&pool).await.unwrap();
        let updates = list_finished_runs_since(&pool, &after, 10).await.unwrap();
        let projected = updates
            .iter()
            .find(|item| item.id == run)
            .expect("feedback must advance the cursor");
        assert_eq!(projected.quality_verdict.as_deref(), Some(expected));
        assert_ne!(projected.quality_score, Some(1.0));
        let (written, _, next) = score_once(&pool, after.clone(), 100).await.unwrap();
        assert_eq!(written, 1);
        assert_eq!(score_once(&pool, after, 100).await.unwrap().0, 0);
        cursor = next;
    }
    let states:Vec<String>=sqlx::query_scalar("SELECT verdict_state FROM company_run_quality_verdicts WHERE run_id=$1 ORDER BY recorded_at")
        .bind(run).fetch_all(&pool).await.unwrap();
    assert_eq!(states, ["pass", "needs_review", "fail"]);
}

#[cfg(test)]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn desktop_scoring_requires_the_turn_and_settlement_and_rejects_failed_actions(pool: PgPool) {
    use super::otel_projection::RunProjectionCursor;
    let company = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Synthetic')")
        .bind(company)
        .bind(company.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO company_eval_packs(company_id,label,persona,prompt,scorer)
         VALUES($1,'review','reviewer','Check task','task_state')",
    )
    .bind(company)
    .execute(&pool)
    .await
    .unwrap();
    let runtime = sqlx::postgres::PgPoolOptions::new()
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
        .unwrap();
    for (i, turn, settle, action_outcome, expected) in [
        (1, false, true, "success", "needs_review"),
        (2, true, false, "success", "needs_review"),
        (3, true, true, "success", "pass"),
        (4, true, true, "error", "fail"),
        (5, true, true, "cancelled", "fail"),
        (6, true, true, "unconfirmed", "needs_review"),
    ] {
        let task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number)
             VALUES($1,'Synthetic','in_progress',$2) RETURNING id",
        )
        .bind(company)
        .bind(i)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,external_run_id)
             VALUES($1,$2,'settlement_pending','zeron-desktop',$3) RETURNING id",
        )
        .bind(company)
        .bind(task)
        .bind(format!("zeron-desktop:{i}"))
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO run_execution_events(company_id,run_id,task_id,event_seq,event_type,tool_name)
             VALUES($1,$2,$3,1,'tool_start','review'),($1,$2,$3,2,'tool_complete','review')",
        ).bind(company).bind(run).bind(task).execute(&pool).await.unwrap();
        if turn {
            sqlx::query(
                "INSERT INTO run_execution_events(company_id,run_id,task_id,event_seq,event_type)
                 VALUES($1,$2,$3,3,'runtime_turn_completed')",
            )
            .bind(company)
            .bind(run)
            .bind(task)
            .execute(&pool)
            .await
            .unwrap();
        }
        let action = Uuid::new_v4();
        let allowed = json!({
            "schema": "hsm.company_os.run_capability_action_receipt.v1",
            "run_id": run, "action_id": action, "binding_digest": "test-binding"
        });
        let settled = json!({
            "schema": "hsm.company_os.run_capability_action_settlement.v1",
            "run_id": run, "action_id": action, "binding_digest": "test-binding",
            "outcome": if action_outcome == "unconfirmed" { "success" } else { action_outcome }
        });
        sqlx::query(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin)
             VALUES($1,'owner','run_capability_action_allowed','run_capability_action',$2,$3,'system'),
                   ($1,'owner','run_capability_action_settled','run_capability_action',$2,$4,'system')",
        ).bind(company).bind(action.to_string()).bind(SqlxJson(allowed)).bind(SqlxJson(settled)).execute(&pool).await.unwrap();
        if action_outcome == "unconfirmed" {
            let other = Uuid::new_v4();
            let pending = json!({
                "schema": "hsm.company_os.run_capability_action_receipt.v1",
                "run_id": run, "action_id": other, "binding_digest": "other-binding"
            });
            sqlx::query(
                "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin)
                 VALUES($1,'owner','run_capability_action_allowed','run_capability_action',$2,$3,'system')",
            ).bind(company).bind(other.to_string()).bind(SqlxJson(pending)).execute(&pool).await.unwrap();
        }
        if settle {
            use super::task_state::{apply_change_tx, transition_tx, TaskChange, TaskState};

            let mut tx = pool.begin().await.unwrap();
            apply_change_tx(
                &mut tx,
                task,
                company,
                TaskChange::StageVerification(run),
                "owner",
                "Stage the desktop run for verification",
            )
            .await
            .unwrap()
            .expect("run must be staged before settlement");
            transition_tx(
                &mut tx,
                task,
                company,
                Some(TaskState::ClosePending),
                TaskState::Done,
                "owner",
                "Settle the verified run",
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        } else {
            sqlx::query("UPDATE agent_runs SET status='success',finished_at=now() WHERE id=$1")
                .bind(run)
                .execute(&pool)
                .await
                .unwrap();
        }
        let cursor = RunProjectionCursor::from_timestamp(Utc::now() - ChronoDuration::seconds(120));
        assert_eq!(score_once(&runtime, cursor, 100).await.unwrap().0, 1);
        let state: String = sqlx::query_scalar(
            "SELECT verdict_state FROM company_run_quality_verdicts WHERE run_id=$1",
        )
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            state, expected,
            "turn={turn} settlement={settle} outcome={action_outcome}"
        );
    }
    let tenant: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
        .fetch_one(&runtime)
        .await
        .unwrap();
    assert_eq!(tenant, None, "scoring leaked its tenant to the next run");
    runtime.close().await;
}
