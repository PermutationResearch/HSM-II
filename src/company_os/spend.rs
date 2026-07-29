//! Async spend ledger writes after LLM calls (optional; env-gated).

use super::model_gateway;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

/// Fire-and-forget insert into `spend_events` when:
/// - `HSM_COMPANY_OS_DATABASE_URL` is set
/// - `company_id_override` is set **or** `HSM_COMPANY_ID` is a valid UUID (company must exist)
///
/// When an LLM gateway scope is active (`execute-worker`, agent-chat), `task_id` and
/// immutable `company_agent_id` and `agent_ref` come from that scope first.
///
/// Fallback env: `HSM_COMPANY_TASK_ID`, `HSM_SPEND_COMPANY_AGENT_ID`, and
/// `HSM_SPEND_AGENT_REF`. Text-only fallback attribution is recorded as
/// unresolved and therefore fails closed at hard per-agent admission.
/// Pricing: `HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD` (default `0`) × (completion_tokens / 1000).
pub fn spawn_record_llm_spend(
    model: &str,
    text: &str,
    tokens_generated: usize,
    latency_ms: u64,
    timed_out: bool,
    cached: bool,
    company_id_override: Option<Uuid>,
) {
    if timed_out || text.trim_start().starts_with("[FALLBACK:") {
        return;
    }
    let Ok(url) = std::env::var("HSM_COMPANY_OS_DATABASE_URL") else {
        return;
    };
    let url = url.trim().to_string();
    if url.is_empty() {
        return;
    }
    let company_id = if let Some(id) = company_id_override {
        id
    } else {
        let Ok(cid) = std::env::var("HSM_COMPANY_ID") else {
            return;
        };
        let Ok(id) = Uuid::parse_str(cid.trim()) else {
            tracing::warn!(target: "hsm_company_spend", "HSM_COMPANY_ID is not a valid UUID");
            return;
        };
        id
    };
    let (gateway_task_id, gateway_run_id, gateway_company_agent_id, gateway_agent_ref) =
        model_gateway::active_spend_attribution();
    let task_id = gateway_task_id.or_else(|| {
        std::env::var("HSM_COMPANY_TASK_ID")
            .ok()
            .and_then(|s| Uuid::parse_str(s.trim()).ok())
    });
    let company_agent_id = gateway_company_agent_id.or_else(|| {
        std::env::var("HSM_SPEND_COMPANY_AGENT_ID")
            .ok()
            .and_then(|value| Uuid::parse_str(value.trim()).ok())
    });
    let run_id = gateway_run_id.or_else(|| {
        std::env::var("HSM_COMPANY_RUN_ID")
            .ok()
            .and_then(|value| Uuid::parse_str(value.trim()).ok())
    });
    let agent_ref = gateway_agent_ref
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("HSM_SPEND_AGENT_REF")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    let price_per_1k: f64 = std::env::var("HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    let tokens = tokens_generated as f64;
    let amount_usd = (tokens / 1000.0) * price_per_1k;
    let model = model.to_string();
    let meta = json!({
        "model": model,
        "latency_ms": latency_ms,
        "completion_tokens": tokens_generated,
        "cached": cached,
        "run_identity_source": if gateway_run_id.is_some() {
            "gateway_scope"
        } else if run_id.is_some() {
            "environment_uuid"
        } else {
            "unresolved"
        },
        "agent_identity_source": if gateway_company_agent_id.is_some() {
            "gateway_scope"
        } else if company_agent_id.is_some() {
            "environment_uuid"
        } else if agent_ref.is_some() {
            "unresolved_text_fallback"
        } else {
            "not_applicable"
        },
    });

    tokio::spawn(async move {
        let Ok(pool) = PgPoolOptions::new().max_connections(1).connect(&url).await else {
            tracing::warn!(target: "hsm_company_spend", "spend pool connect failed");
            return;
        };
        let Ok(mut tx) =
            company_os_core::database::begin_tenant_transaction(&pool, company_id).await
        else {
            tracing::warn!(target: "hsm_company_spend", "spend tenant transaction failed");
            return;
        };
        let lock = sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtext('hsm.company-budget.v1'),hashtext($1::text))",
        )
        .bind(company_id)
        .execute(&mut *tx)
        .await;
        if let Err(e) = lock {
            tracing::warn!(target: "hsm_company_spend", "spend budget lock failed: {e}");
            return;
        }
        let res = sqlx::query(
            r#"INSERT INTO spend_events
               (company_id, task_id, run_id, company_agent_id, agent_ref, kind, amount, unit, meta)
               VALUES ($1, $2, $3, $4, $5, 'llm_output_tokens', $6, 'usd', $7)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(company_agent_id)
        .bind(agent_ref.as_deref())
        .bind(amount_usd)
        .bind(meta)
        .execute(&mut *tx)
        .await;
        if let Err(e) = res {
            tracing::warn!(target: "hsm_company_spend", "spend_events insert failed: {e}");
            return;
        }
        if let Err(e) = tx.commit().await {
            tracing::warn!(target: "hsm_company_spend", "spend transaction commit failed: {e}");
        }
    });
}
