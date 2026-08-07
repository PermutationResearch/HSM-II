//! Central model gateway for Company OS: scoped OpenRouter keys (platform vs BYO vault),
//! spend / turn quotas, kill switch, and `llm_gateway_events` audit rows.
//!
//! Active scope is stored in a process-global mutex and must only be held while a single
//! Company OS LLM-driving call stack runs (agent-chat holds the company chat agent mutex;
//! execute-worker sets scope around `handle_message`).

use chrono::{Datelike, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgPool;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

#[derive(Clone)]
pub struct ActiveLlmGateway {
    pub pool: PgPool,
    pub evidence_pool: PgPool,
    pub company_id: Uuid,
    pub thread_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub run_id: Uuid,
    /// `platform` — server `OPENROUTER_API_KEY`. `byo` — decrypted `company_credentials` only.
    pub key_mode: String,
    pub openrouter_api_key: Option<String>,
    pub tokens_this_run: std::sync::Arc<AtomicUsize>,
    pub api_token_sha256: Option<String>,
    pub max_completion_tokens_per_run: Option<i32>,
    /// Immutable tenant identity for agent-attributed `spend_events`.
    pub spend_company_agent_id: Option<Uuid>,
    /// Backward-compatible display snapshot paired with `spend_company_agent_id`.
    pub spend_agent_ref: Option<String>,
}

static ACTIVE: OnceLock<Mutex<Option<ActiveLlmGateway>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<ActiveLlmGateway>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

pub fn push_active(g: ActiveLlmGateway) {
    let mut m = slot().lock().expect("llm gateway mutex poisoned");
    *m = Some(g);
}

pub fn pop_active() {
    let mut m = slot().lock().expect("llm gateway mutex poisoned");
    *m = None;
}

pub fn peek_active() -> Option<ActiveLlmGateway> {
    slot().lock().ok()?.clone()
}

pub fn active_company_id() -> Option<Uuid> {
    Some(peek_active()?.company_id)
}

/// Task, run, and agent attribution for `spend_events` while gateway scope is active.
pub fn active_spend_attribution() -> (Option<Uuid>, Option<Uuid>, Option<Uuid>, Option<String>) {
    peek_active()
        .map(|g| {
            (
                g.task_id,
                Some(g.run_id),
                g.spend_company_agent_id,
                g.spend_agent_ref.clone(),
            )
        })
        .unwrap_or((None, None, None, None))
}

pub fn add_tokens_this_run(n: usize) {
    if let Some(g) = peek_active() {
        g.tokens_this_run.fetch_add(n, Ordering::Relaxed);
    }
}

pub struct LlmGatewayScopeGuard;

impl Drop for LlmGatewayScopeGuard {
    fn drop(&mut self) {
        pop_active();
    }
}

#[derive(Debug)]
struct PolicyRow {
    openrouter_key_mode: String,
    llm_kill_switch: bool,
    daily_spend_cap_usd: Option<f64>,
    monthly_spend_cap_usd: Option<f64>,
    _max_concurrent_runs: Option<i32>,
    max_thread_turns: Option<i32>,
    max_completion_tokens_per_run: Option<i32>,
}

async fn load_policy(pool: &PgPool, company_id: Uuid) -> Result<PolicyRow, sqlx::Error> {
    let row = sqlx::query_as::<_, PolicySql>(
        r#"SELECT openrouter_key_mode, llm_kill_switch,
                  daily_spend_cap_usd::float8 AS daily_spend_cap_usd,
                  monthly_spend_cap_usd::float8 AS monthly_spend_cap_usd,
                  max_concurrent_runs, max_thread_turns, max_completion_tokens_per_run
           FROM company_llm_gateway_policy WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| r.into()).unwrap_or_default())
}

#[derive(sqlx::FromRow)]
struct PolicySql {
    openrouter_key_mode: String,
    llm_kill_switch: bool,
    daily_spend_cap_usd: Option<f64>,
    monthly_spend_cap_usd: Option<f64>,
    max_concurrent_runs: Option<i32>,
    max_thread_turns: Option<i32>,
    max_completion_tokens_per_run: Option<i32>,
}

impl From<PolicySql> for PolicyRow {
    fn from(r: PolicySql) -> Self {
        Self {
            openrouter_key_mode: r.openrouter_key_mode,
            llm_kill_switch: r.llm_kill_switch,
            daily_spend_cap_usd: r.daily_spend_cap_usd,
            monthly_spend_cap_usd: r.monthly_spend_cap_usd,
            _max_concurrent_runs: r.max_concurrent_runs,
            max_thread_turns: r.max_thread_turns,
            max_completion_tokens_per_run: r.max_completion_tokens_per_run,
        }
    }
}

impl Default for PolicyRow {
    fn default() -> Self {
        Self {
            openrouter_key_mode: "platform".to_string(),
            llm_kill_switch: false,
            daily_spend_cap_usd: None,
            monthly_spend_cap_usd: None,
            _max_concurrent_runs: None,
            max_thread_turns: None,
            max_completion_tokens_per_run: None,
        }
    }
}

fn env_f64(name: &str) -> Option<f64> {
    std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
}

fn env_i32(name: &str) -> Option<i32> {
    std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
}

fn effective_daily_cap(p: &PolicyRow) -> Option<f64> {
    p.daily_spend_cap_usd
        .or_else(|| env_f64("HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD"))
}

fn effective_monthly_cap(p: &PolicyRow) -> Option<f64> {
    p.monthly_spend_cap_usd
        .or_else(|| env_f64("HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD"))
}

fn effective_max_turns(p: &PolicyRow) -> Option<i32> {
    p.max_thread_turns
        .or_else(|| env_i32("HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS"))
}

fn effective_max_tokens_per_run(p: &PolicyRow) -> Option<i32> {
    p.max_completion_tokens_per_run
        .or_else(|| env_i32("HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN"))
}

async fn load_byo_openrouter_key(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<String>, String> {
    let row: Option<(String, String)> = sqlx::query_as(
        r#"SELECT provider_key,secret_value FROM company_credentials
           WHERE company_id = $1
             AND provider_key IN ('openrouter_api_key', 'openrouter', 'openrouter_byo')
             AND status = 'connected'
           ORDER BY CASE provider_key
                        WHEN 'openrouter_api_key' THEN 0
                        WHEN 'openrouter_byo' THEN 1
                        ELSE 2
                    END
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((provider_key, enc)) = row else {
        return Ok(None);
    };
    let context = super::workspace_catalog::company_credential_context(company_id, &provider_key);
    let plain = super::workspace_catalog::decrypt_company_secret_stored_for(&context, &enc)
        .map_err(|e| e.to_string())?;
    let t = plain.trim();
    if t.is_empty() {
        return Ok(None);
    }
    Ok(Some(t.to_string()))
}

async fn count_thread_turns(pool: &PgPool, thread_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM chat_thread_messages
           WHERE thread_id = $1 AND role IN ('user', 'assistant')"#,
    )
    .bind(thread_id)
    .fetch_one(pool)
    .await
}

async fn sum_gateway_cost_day(pool: &PgPool, company_id: Uuid) -> Result<f64, sqlx::Error> {
    let now = Utc::now();
    let start = now.date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc();
    let v: Option<f64> = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(cost_usd), 0)::float8 FROM llm_gateway_events
           WHERE company_id = $1 AND created_at >= $2"#,
    )
    .bind(company_id)
    .bind(start)
    .fetch_one(pool)
    .await?;
    Ok(v.unwrap_or(0.0))
}

async fn sum_gateway_cost_month(pool: &PgPool, company_id: Uuid) -> Result<f64, sqlx::Error> {
    let now = Utc::now();
    let start = NaiveDate::from_ymd_opt(now.year(), now.month(), 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc();
    let v: Option<f64> = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(cost_usd), 0)::float8 FROM llm_gateway_events
           WHERE company_id = $1 AND created_at >= $2"#,
    )
    .bind(company_id)
    .bind(start)
    .fetch_one(pool)
    .await?;
    Ok(v.unwrap_or(0.0))
}

/// Validates quotas, resolves OpenRouter key mode, and installs the active gateway scope.
/// Caller must keep `_guard` alive until LLM work completes.
pub async fn enter_company_llm_scope(
    pool: &PgPool,
    evidence_pool: Option<&PgPool>,
    company_id: Uuid,
    thread_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Uuid,
    bearer_sha256: Option<String>,
    spend_company_agent_id: Option<Uuid>,
    spend_agent_ref: Option<&str>,
) -> Result<(LlmGatewayScopeGuard, ActiveLlmGateway), String> {
    let evidence_pool =
        evidence_pool.ok_or_else(|| "trusted LLM gateway evidence lane unavailable".to_string())?;
    let policy = load_policy(pool, company_id)
        .await
        .map_err(|e| e.to_string())?;

    if policy.llm_kill_switch {
        return Err("LLM gateway kill switch is enabled for this company".to_string());
    }

    if let Some(cap) = effective_daily_cap(&policy) {
        let spent = sum_gateway_cost_day(pool, company_id)
            .await
            .map_err(|e| e.to_string())?;
        if spent >= cap {
            return Err(format!(
                "daily LLM spend cap reached ({spent:.4} >= {cap:.4} USD); raise cap or wait for UTC midnight"
            ));
        }
    }

    if let Some(cap) = effective_monthly_cap(&policy) {
        let spent = sum_gateway_cost_month(pool, company_id)
            .await
            .map_err(|e| e.to_string())?;
        if spent >= cap {
            return Err(format!(
                "monthly LLM spend cap reached ({spent:.4} >= {cap:.4} USD)"
            ));
        }
    }

    if let Some(tid) = thread_id {
        if let Some(max_t) = effective_max_turns(&policy) {
            let n = count_thread_turns(pool, tid)
                .await
                .map_err(|e| e.to_string())?;
            if n >= max_t as i64 {
                return Err(format!(
                    "thread turn limit reached ({n} >= {max_t} user/assistant messages)"
                ));
            }
        }
    }

    let mode = policy.openrouter_key_mode.trim().to_ascii_lowercase();
    let key_mode = if mode == "byo" { "byo" } else { "platform" }.to_string();

    let openrouter_api_key = if key_mode == "byo" {
        let k = load_byo_openrouter_key(pool, company_id).await?;
        let s = k.filter(|v| !v.trim().is_empty()).ok_or_else(|| {
            "BYO OpenRouter mode is enabled but no `openrouter_api_key` credential is configured"
                .to_string()
        })?;
        Some(s)
    } else {
        None
    };

    let max_completion_tokens_per_run = effective_max_tokens_per_run(&policy);

    let spend_agent_ref = spend_agent_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    match (spend_company_agent_id, spend_agent_ref.as_deref()) {
        (Some(agent_id), Some(agent_ref)) => {
            let canonical_name: Option<String> = sqlx::query_scalar(
                r#"SELECT name FROM company_agents
                   WHERE company_id=$1 AND id=$2 AND status='active'"#,
            )
            .bind(company_id)
            .bind(agent_id)
            .fetch_optional(pool)
            .await
            .map_err(|error| error.to_string())?;
            if canonical_name.as_deref() != Some(agent_ref) {
                return Err(
                    "LLM spend identity must be an exact active tenant company agent".to_string(),
                );
            }
        }
        (None, None) => {}
        _ => {
            return Err(
                "LLM spend identity requires company_agent_id and agent_ref together".to_string(),
            );
        }
    }

    let g = ActiveLlmGateway {
        pool: pool.clone(),
        evidence_pool: evidence_pool.clone(),
        company_id,
        thread_id,
        task_id,
        run_id,
        key_mode: key_mode.clone(),
        openrouter_api_key,
        tokens_this_run: std::sync::Arc::new(AtomicUsize::new(0)),
        api_token_sha256: bearer_sha256,
        max_completion_tokens_per_run,
        spend_company_agent_id,
        spend_agent_ref,
    };

    push_active(g.clone());
    Ok((LlmGatewayScopeGuard, g))
}

pub fn assert_tokens_per_run_before_llm_call() -> Result<(), String> {
    let Some(g) = peek_active() else {
        return Ok(());
    };
    let limit = g
        .max_completion_tokens_per_run
        .or_else(|| env_i32("HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN"));
    let Some(limit) = limit else {
        return Ok(());
    };
    let used = g.tokens_this_run.load(Ordering::Relaxed);
    if used >= limit as usize {
        return Err(format!(
            "max completion tokens per gateway run exceeded ({used} >= {limit})"
        ));
    }
    Ok(())
}

/// After each cloud completion, accumulate completion tokens and enforce the per-run cap.
pub fn note_completion_tokens_for_run(completion_tokens: usize) -> Result<(), String> {
    add_tokens_this_run(completion_tokens);
    assert_tokens_per_run_before_llm_call()
}

// 13 arguments: this is the gateway event record, one parameter per column the
// receipt carries. A params struct here would be the same 13 fields with an extra
// name, and both call sites already pass them positionally from a single site.
#[allow(clippy::too_many_arguments)]
pub fn spawn_log_llm_gateway_event(
    pool: PgPool,
    company_id: Uuid,
    thread_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Uuid,
    model: String,
    prompt_tokens: i32,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
    latency_ms: i64,
    key_mode: String,
    api_token_sha256: Option<String>,
) {
    tokio::spawn(async move {
        if let Err(e) = record_llm_gateway_event(
            &pool,
            company_id,
            thread_id,
            task_id,
            run_id,
            &model,
            prompt_tokens,
            completion_tokens,
            total_tokens,
            cost_usd,
            latency_ms,
            &key_mode,
            api_token_sha256.as_deref(),
        )
        .await
        {
            tracing::warn!(target: "hsm_llm_gateway", error = %e, "llm_gateway_events insert failed");
        }
    });
}

// Same 13 columns as `spawn_log_llm_gateway_event`, which is its only caller.
#[allow(clippy::too_many_arguments)]
async fn record_llm_gateway_event(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Uuid,
    model: &str,
    prompt_tokens: i32,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
    latency_ms: i64,
    key_mode: &str,
    api_token_sha256: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event(
               $1,$2,$3,$4,$5,$6,$7,$8,$9::numeric,$10,$11,$12
           )"#,
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(task_id)
    .bind(run_id)
    .bind(model)
    .bind(prompt_tokens)
    .bind(completion_tokens)
    .bind(total_tokens)
    .bind(cost_usd)
    .bind(latency_ms)
    .bind(key_mode)
    .bind(api_token_sha256)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub fn log_from_active_response(
    model: &str,
    latency_ms: u64,
    usage: &Value,
    cost_from_body: Option<f64>,
) {
    let Some(g) = peek_active() else {
        return;
    };
    let pt = usage
        .get("prompt_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as i32;
    let ct = usage
        .get("completion_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as i32;
    let tt = usage
        .get("total_tokens")
        .and_then(|v| v.as_i64())
        .unwrap_or(pt as i64 + ct as i64) as i32;
    let cost = cost_from_body
        .or_else(|| usage.get("cost").and_then(|v| v.as_f64()))
        .or_else(|| usage.get("total_cost").and_then(|v| v.as_f64()));
    let pool = g.evidence_pool.clone();
    spawn_log_llm_gateway_event(
        pool,
        g.company_id,
        g.thread_id,
        g.task_id,
        g.run_id,
        model.to_string(),
        pt,
        ct,
        tt,
        cost,
        latency_ms as i64,
        g.key_mode.clone(),
        g.api_token_sha256.clone(),
    );
    tracing::info!(
        target: "hsm_llm_gateway",
        company_id = %g.company_id,
        thread_id = ?g.thread_id,
        task_id = ?g.task_id,
        run_id = %g.run_id,
        model = %model,
        prompt_tokens = pt,
        completion_tokens = ct,
        total_tokens = tt,
        cost_usd = ?cost,
        latency_ms,
        key_mode = %g.key_mode,
        api_token_sha256 = ?g.api_token_sha256,
        "openrouter completion"
    );
    if let Err(e) = note_completion_tokens_for_run(ct as usize) {
        tracing::warn!(target: "hsm_llm_gateway", error = %e, "gateway token budget exceeded after completion");
    }
}

pub fn gateway_status_json() -> Value {
    let platform = std::env::var("OPENROUTER_API_KEY")
        .ok()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    serde_json::json!({
        "openrouter_platform_key_configured": platform,
        "active_gateway_scope": peek_active().map(|g| g.company_id.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    async fn numeric_gateway_cost_resolves_the_canonical_receipt_procedure(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('gateway-numeric-binding','Gateway numeric binding') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Gateway task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        record_llm_gateway_event(
            &pool,
            company_id,
            None,
            Some(task_id),
            run_id,
            "openrouter/test",
            1,
            2,
            3,
            Some(0.125_f64),
            10,
            "platform",
            None,
        )
        .await
        .expect("f64 application cost must resolve the NUMERIC procedure signature");

        let cost: f64 = sqlx::query_scalar(
            "SELECT cost_usd::float8 FROM llm_gateway_events WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cost, 0.125);
    }
}
