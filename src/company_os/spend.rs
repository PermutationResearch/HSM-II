//! Awaited spend ledger writes after LLM calls (optional; env-gated).

use super::model_gateway;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::Executor;
use uuid::Uuid;

/// Record one LLM spend event.
///
/// Active Company OS gateway scopes are strict: they must use the scoped
/// tenant/run/task identity (and branch/budget identity for fork work) and a
/// persistence failure is returned to the provider caller. Calls without a
/// gateway scope retain the legacy optional environment attribution for
/// non-Company-OS integrations.
///
/// When a gateway scope is active, insert into `spend_events` before the
/// provider turn is allowed to settle when:
/// - `HSM_COMPANY_OS_DATABASE_URL` is set
/// - `company_id_override` is set **or** `HSM_COMPANY_ID` is a valid UUID (company must exist)
///
/// When an LLM gateway scope is active (`execute-worker`, agent-chat), `task_id` and
/// immutable `company_agent_id` and `agent_ref` come from that scope first.
///
/// Fallback env: `HSM_COMPANY_TASK_ID`, `HSM_SPEND_COMPANY_AGENT_ID`, and
/// `HSM_SPEND_AGENT_REF`. Text-only fallback attribution is recorded as
/// unresolved and therefore fails closed at hard per-agent admission.
/// Pricing: `HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD` × (completion_tokens / 1000).
///
/// There is no default price. Before 2026-09-15 an unset price silently
/// priced every completion at $0.00, so no spend ceiling could ever trip
/// (review finding AG-2). Now an unset or invalid price is `None`: the gateway
/// refuses to admit paid work, and the spend recorder refuses to write an
/// unpriced row. A price of exactly `0` is a declared free tier and is valid.
pub const OUTPUT_PRICE_ENV: &str = "HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD";

pub fn configured_output_price_per_1k_usd() -> Option<f64> {
    output_price_from(|key| std::env::var(key).ok())
}

pub(crate) fn output_price_from(getter: impl Fn(&str) -> Option<String>) -> Option<f64> {
    getter(OUTPUT_PRICE_ENV)
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// Only the exact, bound free route can override the configured price.
pub(crate) fn bound_output_price(model: &str) -> Option<f64> {
    if model == crate::model_config::OPENCODE_FREE_MODEL
        && model_gateway::active_host_model_binding().is_some_and(|binding| {
            binding.provider == "opencode" && binding.effective_model == model
        })
    {
        return Some(0.0);
    }
    configured_output_price_per_1k_usd()
}

pub(crate) fn unpriced_refusal() -> String {
    format!(
        "LLM output price is not configured; set {OUTPUT_PRICE_ENV} (0 declares a free tier) before paid work can be admitted or recorded"
    )
}

pub async fn record_llm_spend(
    model: &str,
    text: &str,
    tokens_generated: usize,
    latency_ms: u64,
    timed_out: bool,
    cached: bool,
    company_id_override: Option<Uuid>,
) -> Result<(), String> {
    if timed_out || text.trim_start().starts_with("[FALLBACK:") {
        return Ok(());
    }
    if model_gateway::peek_active().is_some() {
        return record_required_llm_spend(
            model,
            text,
            tokens_generated,
            latency_ms,
            timed_out,
            cached,
            company_id_override,
        )
        .await;
    }
    record_optional_llm_spend(
        model,
        text,
        tokens_generated,
        latency_ms,
        timed_out,
        cached,
        company_id_override,
    )
    .await
}

/// Record spend for a live Company OS gateway invocation.
///
/// This deliberately does not consult task/run/agent environment variables:
/// those are compatibility inputs for legacy callers, not authoritative
/// identity for a scoped Company OS turn.
pub async fn record_required_llm_spend(
    model: &str,
    text: &str,
    tokens_generated: usize,
    latency_ms: u64,
    timed_out: bool,
    cached: bool,
    company_id_override: Option<Uuid>,
) -> Result<(), String> {
    if timed_out || text.trim_start().starts_with("[FALLBACK:") {
        return Ok(());
    }
    let gateway = model_gateway::peek_active()
        .ok_or_else(|| "required Company OS spend has no active gateway scope".to_string())?;
    if let Some(override_id) = company_id_override {
        if override_id != gateway.company_id {
            return Err(
                "required Company OS spend company identity does not match gateway scope"
                    .to_string(),
            );
        }
    }
    if gateway.run_id.is_nil() {
        return Err("required Company OS spend is missing a run identity".to_string());
    }
    let task_id = gateway
        .task_id
        .ok_or_else(|| "required Company OS spend is missing a task identity".to_string())?;
    if let Some(branch_id) = gateway.run_fork_branch_id {
        let budget_scope = gateway
            .budget_scope
            .as_deref()
            .filter(|scope| !scope.trim().is_empty())
            .ok_or_else(|| "required fork spend is missing its branch budget scope".to_string())?;
        return insert_llm_spend(
            &required_database_url()?,
            gateway.company_id,
            Some(task_id),
            Some(gateway.run_id),
            Some(branch_id),
            Some(budget_scope),
            gateway.spend_company_agent_id,
            gateway.spend_agent_ref.as_deref(),
            model,
            tokens_generated,
            latency_ms,
            cached,
            "gateway_scope",
        )
        .await;
    }
    if gateway.budget_scope.is_some() {
        return Err("non-fork Company OS spend cannot carry a budget scope".to_string());
    }
    insert_llm_spend(
        &required_database_url()?,
        gateway.company_id,
        Some(task_id),
        Some(gateway.run_id),
        None,
        None,
        gateway.spend_company_agent_id,
        gateway.spend_agent_ref.as_deref(),
        model,
        tokens_generated,
        latency_ms,
        cached,
        "gateway_scope",
    )
    .await
}

fn required_database_url() -> Result<String, String> {
    let url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
        .map_err(|_| "required Company OS spend has no database URL".to_string())?;
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err("required Company OS spend has an empty database URL".to_string());
    }
    Ok(url)
}

async fn record_optional_llm_spend(
    model: &str,
    _text: &str,
    tokens_generated: usize,
    latency_ms: u64,
    _timed_out: bool,
    cached: bool,
    company_id_override: Option<Uuid>,
) -> Result<(), String> {
    let Ok(url) = std::env::var("HSM_COMPANY_OS_DATABASE_URL") else {
        return Ok(());
    };
    let url = url.trim().to_string();
    if url.is_empty() {
        return Ok(());
    }
    let company_id = if let Some(id) = company_id_override {
        id
    } else {
        let Ok(cid) = std::env::var("HSM_COMPANY_ID") else {
            return Ok(());
        };
        let Ok(id) = Uuid::parse_str(cid.trim()) else {
            tracing::warn!(target: "hsm_company_spend", "HSM_COMPANY_ID is not a valid UUID");
            return Ok(());
        };
        id
    };
    let (
        gateway_task_id,
        gateway_run_id,
        gateway_company_agent_id,
        gateway_agent_ref,
        gateway_branch_id,
        gateway_budget_scope,
    ) = model_gateway::active_spend_attribution();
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
    let run_fork_branch_id = gateway_branch_id;
    let budget_scope = gateway_budget_scope;
    insert_llm_spend(
        &url,
        company_id,
        task_id,
        run_id,
        run_fork_branch_id,
        budget_scope.as_deref(),
        company_agent_id,
        agent_ref.as_deref(),
        model,
        tokens_generated,
        latency_ms,
        cached,
        if gateway_run_id.is_some() {
            "gateway_scope"
        } else {
            "environment_uuid"
        },
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "arguments mirror the append-only spend ledger identity and measurement columns"
)]
async fn insert_llm_spend(
    url: &str,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    run_fork_branch_id: Option<Uuid>,
    budget_scope: Option<&str>,
    company_agent_id: Option<Uuid>,
    agent_ref: Option<&str>,
    model: &str,
    tokens_generated: usize,
    latency_ms: u64,
    cached: bool,
    run_identity_source: &str,
) -> Result<(), String> {
    let price_per_1k_usd = bound_output_price(model).ok_or_else(unpriced_refusal)?;
    insert_llm_spend_with_price(
        url,
        company_id,
        task_id,
        run_id,
        run_fork_branch_id,
        budget_scope,
        company_agent_id,
        agent_ref,
        model,
        tokens_generated,
        latency_ms,
        cached,
        run_identity_source,
        price_per_1k_usd,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "arguments mirror the append-only spend ledger identity and measurement columns"
)]
async fn insert_llm_spend_with_price(
    url: &str,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    run_fork_branch_id: Option<Uuid>,
    budget_scope: Option<&str>,
    company_agent_id: Option<Uuid>,
    agent_ref: Option<&str>,
    model: &str,
    tokens_generated: usize,
    latency_ms: u64,
    cached: bool,
    run_identity_source: &str,
    price_per_1k_usd: f64,
) -> Result<(), String> {
    if !price_per_1k_usd.is_finite() || price_per_1k_usd < 0.0 {
        return Err("resolved LLM output price must be finite and non-negative".to_string());
    }
    let amount_usd = (tokens_generated as f64 / 1000.0) * price_per_1k_usd;

    let meta = json!({
        "model": model,
        "latency_ms": latency_ms,
        "completion_tokens": tokens_generated,
        "cached": cached,
        "run_identity_source": run_identity_source,
        "agent_identity_source": if company_agent_id.is_some() {
            "gateway_scope"
        } else if agent_ref.is_some() {
            "unresolved_text_fallback"
        } else {
            "not_applicable"
        },
        "branch_identity_source": if run_fork_branch_id.is_some() {
            "gateway_scope"
        } else {
            "not_applicable"
        },
        "budget_scope_source": if budget_scope.is_some() {
            "gateway_scope"
        } else {
            "not_applicable"
        },
    });

    // This auxiliary pool authenticates through the runtime LOGIN URL, so it
    // must assume the same capability role as the canonical Company OS pool.
    // A raw connection remains `proof_runtime_login`/`*_runtime_login` and
    // cannot execute tenant-context or ledger routines granted only to
    // `hsm_company_runtime`.
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                connection.execute("SET ROLE hsm_company_runtime").await?;
                connection.execute("SET statement_timeout = '60s'").await?;
                connection
                    .execute("SET idle_in_transaction_session_timeout = '60s'")
                    .await?;
                Ok(())
            })
        })
        .connect(url)
        .await
        .map_err(|error| format!("spend pool connect failed: {error}"))?;
    let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .map_err(|error| format!("spend tenant transaction failed: {error}"))?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-budget.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("spend budget lock failed: {error}"))?;
    sqlx::query(
        r#"INSERT INTO spend_events
           (company_id, task_id, run_id, run_fork_branch_id, budget_scope,
            company_agent_id, agent_ref, kind, amount, unit, meta)
           VALUES ($1, $2, $3, $4, $5, $6, $7, 'llm_output_tokens', $8, 'usd', $9)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(run_fork_branch_id)
    .bind(budget_scope)
    .bind(company_agent_id)
    .bind(agent_ref)
    .bind(amount_usd)
    .bind(meta)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("spend_events insert failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("spend transaction commit failed: {error}"))?;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "database contract tests stay beside insertion while the public asynchronous recording facade follows"
)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_or_invalid_price_is_unresolved_never_zero() {
        assert_eq!(output_price_from(|_| None), None);
        assert_eq!(output_price_from(|_| Some("".into())), None);
        assert_eq!(output_price_from(|_| Some("free".into())), None);
        assert_eq!(output_price_from(|_| Some("-0.5".into())), None);
        assert_eq!(output_price_from(|_| Some("inf".into())), None);
    }

    #[test]
    fn a_configured_price_including_a_declared_free_tier_resolves() {
        assert_eq!(output_price_from(|_| Some("0.002".into())), Some(0.002));
        assert_eq!(output_price_from(|_| Some(" 0 ".into())), Some(0.0));
    }

    use super::insert_llm_spend_with_price;
    use futures_util::FutureExt;
    use sqlx::{
        postgres::PgConnectOptions, ConnectOptions, Connection, Executor, PgConnection, PgPool,
    };
    use uuid::Uuid;

    // Roles live at cluster scope, outside SQLx's per-test database cleanup.
    async fn with_runtime_login<F>(admin: PgPool, check: impl FnOnce(PgPool, PgConnectOptions) -> F)
    where
        F: std::future::Future<Output = ()>,
    {
        let runtime_login = format!("spend_runtime_{}", Uuid::new_v4().simple());
        let password = Uuid::new_v4().simple().to_string();
        let mut tx = admin.begin().await.expect("begin test role setup");
        sqlx::query(&format!(
            "CREATE ROLE {runtime_login} LOGIN PASSWORD '{password}' NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS"
        ))
        .execute(&mut *tx)
        .await
        .expect("create isolated runtime login");
        sqlx::query(&format!(
            "GRANT hsm_company_runtime TO {runtime_login} WITH INHERIT FALSE, SET TRUE"
        ))
        .execute(&mut *tx)
        .await
        .expect("grant runtime capability");
        tx.commit().await.expect("commit test role setup");

        // Keep SQLx's per-test database and replace both admin credentials.
        let options = admin
            .connect_options()
            .as_ref()
            .clone()
            .username(&runtime_login)
            .password(&password);
        let result = std::panic::AssertUnwindSafe(check(admin.clone(), options))
            .catch_unwind()
            .await;
        sqlx::query(&format!("DROP ROLE {runtime_login}"))
            .execute(&admin)
            .await
            .expect("remove isolated runtime login");
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    #[sqlx::test]
    async fn auxiliary_spend_pool_assumes_the_runtime_capability_role(admin: PgPool) {
        with_runtime_login(admin, check_auxiliary_spend_pool).await;
    }

    async fn check_auxiliary_spend_pool(admin: PgPool, options: PgConnectOptions) {
        let runtime_url = options.to_url_lossy().to_string();
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!("spend-role-{}", Uuid::new_v4().simple()))
        .bind("Spend role regression")
        .fetch_one(&admin)
        .await
        .expect("create test company");

        insert_llm_spend_with_price(
            &runtime_url,
            company_id,
            None,
            None,
            None,
            None,
            None,
            Some("spend-role-test"),
            "test/model",
            7,
            1,
            false,
            "test",
            0.0,
        )
        .await
        .expect("runtime login should assume hsm_company_runtime before tenant setup");

        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM spend_events WHERE company_id=$1 AND agent_ref='spend-role-test'",
        )
        .bind(company_id)
        .fetch_one(&admin)
        .await
        .expect("read inserted spend event");
        assert_eq!(count, 1);
    }

    #[sqlx::test]
    async fn runtime_spend_inserts_require_matching_tenant_context(admin: PgPool) {
        with_runtime_login(admin, check_spend_tenant_context).await;
    }

    async fn check_spend_tenant_context(admin: PgPool, options: PgConnectOptions) {
        let mut runtime = PgConnection::connect_with(&options)
            .await
            .expect("connect isolated runtime login");
        runtime
            .execute("SET ROLE hsm_company_runtime")
            .await
            .expect("assume runtime capability");

        let company_a: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Spend RLS A') RETURNING id",
        )
        .bind(format!("spend-rls-a-{}", Uuid::new_v4().simple()))
        .fetch_one(&admin)
        .await
        .expect("create company A");
        let company_b: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Spend RLS B') RETURNING id",
        )
        .bind(format!("spend-rls-b-{}", Uuid::new_v4().simple()))
        .fetch_one(&admin)
        .await
        .expect("create company B");

        let unbound = sqlx::query(
            "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'unbound','llm',1)",
        )
        .bind(company_a)
        .execute(&mut runtime)
        .await
        .expect_err("runtime insert without tenant context must be denied");
        assert_eq!(
            unbound.as_database_error().and_then(|error| error.code()),
            Some(std::borrow::Cow::Borrowed("42501"))
        );

        let mut tenant_tx = runtime.begin().await.expect("begin tenant transaction");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_a)
            .execute(&mut *tenant_tx)
            .await
            .expect("bind company A context");
        let mismatch = sqlx::query(
            "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'mismatch','llm',1)",
        )
        .bind(company_b)
        .execute(&mut *tenant_tx)
        .await
        .expect_err("runtime insert for another tenant must be denied");
        assert_eq!(
            mismatch.as_database_error().and_then(|error| error.code()),
            Some(std::borrow::Cow::Borrowed("42501"))
        );
        tenant_tx.rollback().await.expect("rollback denied insert");
    }
}

/// Compatibility wrapper for non-terminal callers that cannot await a provider turn.
/// New Company OS provider paths use [`record_llm_spend`] directly so settlement can wait.
pub fn spawn_record_llm_spend(
    model: &str,
    text: &str,
    tokens_generated: usize,
    latency_ms: u64,
    timed_out: bool,
    cached: bool,
    company_id_override: Option<Uuid>,
) {
    let model = model.to_string();
    let text = text.to_string();
    tokio::spawn(async move {
        if let Err(error) = record_llm_spend(
            &model,
            &text,
            tokens_generated,
            latency_ms,
            timed_out,
            cached,
            company_id_override,
        )
        .await
        {
            tracing::warn!(target: "hsm_company_spend", %error, "detached spend write failed");
        }
    });
}
