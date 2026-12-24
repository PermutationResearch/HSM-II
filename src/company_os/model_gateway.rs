//! Central model gateway for Company OS: scoped OpenRouter keys (platform vs BYO vault),
//! spend / turn quotas, kill switch, and `llm_gateway_events` audit rows.
//!
//! Active scope is task-local so concurrent Company OS runs cannot overwrite one another's
//! provider, budget, or spend attribution. Nested scopes naturally restore the parent scope.

use chrono::{Datelike, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use uuid::Uuid;

use super::host_model_binding::HostModelBinding;
use super::model_governance::transport;
pub use super::spend_projection::ProjectedUsage;
use super::spend_projection::{
    self, ModelPrice, PriceSource, PricedRung, SpendDecision, SpendHeadroom,
};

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
    /// Credential captured by the admitted gateway scope. Provider adapters
    /// must not re-read process environment after admission.
    pub openrouter_api_key: Option<String>,
    /// Provider endpoints captured with the same gateway authority snapshot.
    pub openrouter_base_url: String,
    pub ollama_base_url: Option<String>,
    pub(crate) vllm: Option<transport::LocalServer>,
    pub(crate) sglang: Option<transport::LocalServer>,
    pub tokens_this_run: std::sync::Arc<AtomicUsize>,
    /// Provider calls logged so far in this run; the 1-based sequence number
    /// is the call's turn index in the gateway usage log.
    pub calls_this_run: std::sync::Arc<AtomicUsize>,
    pub api_token_sha256: Option<String>,
    pub max_completion_tokens_per_run: Option<i32>,
    /// Immutable tenant identity for agent-attributed `spend_events`.
    pub spend_company_agent_id: Option<Uuid>,
    /// Backward-compatible display snapshot paired with `spend_company_agent_id`.
    pub spend_agent_ref: Option<String>,
    /// Explicit run-fork branch identity for branch-scoped spend attribution.
    pub run_fork_branch_id: Option<Uuid>,
    /// Immutable branch budget identity paired with `run_fork_branch_id`.
    pub budget_scope: Option<String>,
    /// Immutable guardrail authority loaded once when this run enters the
    /// provider/tool-driving scope.
    pub guardrail_contract: company_os_core::guardrail_contract::EffectiveGuardrailContract,
    /// Existing semantic context manager configuration projected from that
    /// exact admitted contract.
    pub context_config: hsm_agent_context::ContextConfig,
    provider_capacity_holder: String,
}

#[cfg(test)]
impl ActiveLlmGateway {
    /// Tool-dispatch fixtures never contact a model or capture host credentials.
    pub(crate) fn for_tool_test(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
        guardrail_contract: company_os_core::guardrail_contract::EffectiveGuardrailContract,
    ) -> Self {
        let context_config =
            super::effective_guardrails::context_config_from_contract(&guardrail_contract)
                .expect("test context contract");
        Self {
            pool: pool.clone(),
            evidence_pool: pool.clone(),
            company_id,
            thread_id: None,
            task_id: Some(task_id),
            run_id,
            key_mode: "platform".into(),
            openrouter_api_key: None,
            openrouter_base_url: "https://openrouter.ai/api/v1".into(),
            ollama_base_url: None,
            vllm: None,
            sglang: None,
            tokens_this_run: Arc::new(AtomicUsize::new(0)),
            calls_this_run: Arc::new(AtomicUsize::new(0)),
            api_token_sha256: None,
            max_completion_tokens_per_run: None,
            spend_company_agent_id: None,
            spend_agent_ref: None,
            run_fork_branch_id: None,
            budget_scope: None,
            guardrail_contract,
            context_config,
            provider_capacity_holder: format!("test:{run_id}"),
        }
    }
}

tokio::task_local! {
    static ACTIVE: Arc<ActiveLlmGateway>;
    /// Immutable host-selected model authority for the current LLM-driving
    /// future.  This is separate from the quota gateway because a vendor or
    /// host binding may be established before the spend scope is available.
    static ACTIVE_HOST_MODEL_BINDING: Arc<HostModelBinding>;
}

/// Run one LLM-driving future under an exact gateway scope.
///
/// Tokio restores the parent task-local value after this future completes, which makes nested
/// provider/advisor calls safe without a process-global mutable slot.
pub async fn with_company_llm_scope<F>(gateway: ActiveLlmGateway, future: F) -> F::Output
where
    F: std::future::Future,
{
    ACTIVE.scope(Arc::new(gateway), future).await
}

/// Run one provider call stack under an immutable host model binding.
///
/// Admission code must validate the binding before entering this scope.  The
/// task-local is intentionally not mutable: nested calls inherit the binding,
/// and Tokio restores any parent binding when the future returns.
pub async fn with_host_model_binding<F>(binding: HostModelBinding, future: F) -> F::Output
where
    F: std::future::Future,
{
    ACTIVE_HOST_MODEL_BINDING
        .scope(Arc::new(binding), future)
        .await
}

pub fn active_host_model_binding() -> Option<HostModelBinding> {
    ACTIVE_HOST_MODEL_BINDING
        .try_with(|binding| (**binding).clone())
        .ok()
}

/// Resolve an explicit binding for a model-driven auxiliary runtime.  An
/// attended host binding wins when one is already scoped; otherwise the caller
/// must be inside a Company gateway and the requested model must exactly equal
/// the currently adopted company model before the explicit fallback is minted.
/// This keeps review/reading/meta-harness helpers from silently using an
/// ambient `OLLAMA_MODEL` or optimizer environment variable.
pub async fn active_or_adopted_binding_for_model(model: &str) -> Result<HostModelBinding, String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("model binding resolution requires a non-empty model".into());
    }
    if let Some(binding) = active_host_model_binding() {
        binding.validate_for_event()?;
        if binding.effective_model != model {
            return Err(format!(
                "requested auxiliary model {:?} contradicts active host binding {:?}",
                model, binding.effective_model
            ));
        }
        return Ok(binding);
    }
    let gateway = peek_active().ok_or_else(|| {
        "auxiliary model execution requires a Company gateway or host model binding".to_string()
    })?;
    let adopted = transport::load(&gateway.pool, gateway.company_id)
        .await
        .map_err(|error| format!("adopted Company model lookup failed: {error}"))?;
    let Some(adopted) = adopted else {
        return Err("no adopted Company model is available for auxiliary execution".into());
    };
    if adopted.model_id != model {
        return Err(format!(
            "auxiliary model {:?} is not the adopted Company model {:?}",
            model, adopted.model_id
        ));
    }
    adopted.binding()
}

pub fn peek_active() -> Option<ActiveLlmGateway> {
    ACTIVE.try_with(|gateway| (**gateway).clone()).ok()
}

/// Prompt-history limits owned by the immutable admitted contract. The fixed
/// system/current-user prompt is charged first; history may use only the
/// smaller of the remaining compaction threshold and retained-message budget.
/// Outside a Company run the caller keeps its existing explicit policy.
/// `counter` counts tokens for the model the prompt is sent to.
pub fn active_context_history_limits(
    system_prompt: &str,
    current_user_message: &str,
    counter: &dyn hsm_agent_context::TokenCounter,
) -> Option<(usize, usize)> {
    let gateway = peek_active()?;
    Some(context_history_limits(
        &gateway.context_config,
        system_prompt,
        current_user_message,
        counter,
    ))
}

fn context_history_limits(
    config: &hsm_agent_context::ContextConfig,
    system_prompt: &str,
    current_user_message: &str,
    counter: &dyn hsm_agent_context::TokenCounter,
) -> (usize, usize) {
    let fixed = hsm_agent_context::estimate_items_tokens_with(
        counter,
        &[
            hsm_agent_context::TranscriptItem::Message {
                role: hsm_agent_context::MessageRole::System,
                content: system_prompt.to_owned(),
                reasoning: Vec::new(),
            },
            hsm_agent_context::TranscriptItem::user(current_user_message),
        ],
    );
    let remaining = config.auto_compact_token_limit().saturating_sub(fixed);
    let retained = u64::try_from(config.retained_message_token_budget).unwrap_or(u64::MAX);
    let token_budget = remaining.min(retained);
    (
        usize::try_from(token_budget).unwrap_or(usize::MAX),
        config.min_preserved_recent_turns,
    )
}

/// The sealed contract's typed decision for a Company-scoped tool call.
pub fn active_tool_policy_decision(tool_name: &str) -> Option<hsm_agent_tools::ToolPolicyDecision> {
    let gateway = peek_active()?;
    Some(super::effective_guardrails::tool_decision_from_contract(
        &gateway.guardrail_contract,
        tool_name,
    ))
}

/// Live oversight check for the agent this run acts as. The guardrail contract
/// is sealed when the run starts, so it cannot see a suspension raised
/// mid-run; this reads the database on every tool call. Outside a Company
/// gateway it is a no-op; inside one, `None` admits and a read failure denies.
pub async fn active_agent_suspension_decision() -> Option<hsm_agent_tools::ToolPolicyDecision> {
    const SOURCE: &str = "company_os.agent_oversight";
    let gateway = peek_active()?;
    let agent_ids: Vec<Uuid> = gateway.spend_company_agent_id.into_iter().collect();
    match super::agent_oversight::suspension(&gateway.pool, gateway.company_id, &agent_ids).await {
        Ok(None) => None,
        Ok(Some(suspension)) => Some(hsm_agent_tools::ToolPolicyDecision::deny(
            SOURCE,
            suspension.reason_code(),
            suspension.detail(),
        )),
        Err(error) => Some(hsm_agent_tools::ToolPolicyDecision::deny(
            SOURCE,
            "agent_oversight_unverifiable",
            format!("agent oversight could not be verified, so the tool call is refused: {error}"),
        )),
    }
}

/// Charge one dimension against the durable run budget. Outside a Company
/// gateway this is a no-op so embeddable and personal runtimes keep their own
/// explicit authorities; inside Company OS absence or exhaustion fails closed.
pub async fn charge_active_run_budget(
    dimension: company_os_core::guardrail_contract::BudgetDimension,
    amount: u64,
    idempotency_key: impl Into<String>,
    source: impl Into<String>,
) -> Result<Option<company_os_core::guardrail_contract::RunBudgetReceipt>, String> {
    let Some(gateway) = peek_active() else {
        return Ok(None);
    };
    let mut tx =
        company_os_core::database::begin_tenant_transaction(&gateway.pool, gateway.company_id)
            .await
            .map_err(|error| error.to_string())?;
    let receipt = company_os_core::guardrail_contract::charge_run_budget_tx(
        &mut tx,
        company_os_core::guardrail_contract::RunBudgetCharge::new(
            gateway.company_id,
            gateway.run_id,
            idempotency_key,
            dimension,
            amount,
            source,
        ),
    )
    .await
    .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(Some(receipt))
}

/// A distributed provider permit. Explicit release is preferred; Drop starts
/// a best-effort fenced release and the database TTL remains the crash fence.
pub struct ActiveProviderCapacityLease {
    pool: PgPool,
    company_id: Uuid,
    holder_id: String,
    lease: company_os_core::guardrail_contract::ProviderCapacityLease,
    released: Arc<AtomicBool>,
}

impl ActiveProviderCapacityLease {
    #[must_use]
    pub fn response_budget_key(&self) -> String {
        format!("provider-response:{}", self.lease.lease_id)
    }

    pub async fn release(&self) -> Result<(), String> {
        if self.released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        release_provider_capacity(
            &self.pool,
            self.company_id,
            self.lease.lease_id,
            self.lease.fencing_token,
            &self.holder_id,
        )
        .await
    }
}

/// Charge the measurable response dimensions through the admitted run's one
/// durable budget owner before provider output becomes accepted runtime data.
/// Missing provider cost is not estimated; known cost is rounded up to the
/// contract's cent unit so accounting never understates spend.
pub async fn charge_active_provider_response_budget(
    idempotency_scope: &str,
    total_tokens: usize,
    wall_time_ms: u64,
    cost_usd: Option<f64>,
) -> Result<(), String> {
    let Some(gateway) = peek_active() else {
        return Ok(());
    };
    if idempotency_scope.trim().is_empty() {
        return Err("provider response budget scope cannot be empty".to_owned());
    }
    let spend_cents = cost_usd.map(spend_cents_from_usd).transpose()?;
    let mut charges = Vec::with_capacity(4);
    if total_tokens > 0 {
        charges.push((
            company_os_core::guardrail_contract::BudgetDimension::Tokens,
            u64::try_from(total_tokens)
                .map_err(|_| "provider token usage exceeds this host".to_owned())?,
            "tokens",
        ));
    }
    if wall_time_ms > 0 {
        charges.push((
            company_os_core::guardrail_contract::BudgetDimension::WallTimeMs,
            wall_time_ms,
            "wall-time",
        ));
    }
    charges.push((
        company_os_core::guardrail_contract::BudgetDimension::EffortUnits,
        1,
        "effort",
    ));
    if let Some(spend_cents) = spend_cents.filter(|value| *value > 0) {
        charges.push((
            company_os_core::guardrail_contract::BudgetDimension::SpendCents,
            spend_cents,
            "spend",
        ));
    }

    let mut tx =
        company_os_core::database::begin_tenant_transaction(&gateway.pool, gateway.company_id)
            .await
            .map_err(|error| error.to_string())?;
    for (dimension, amount, suffix) in charges {
        company_os_core::guardrail_contract::charge_run_budget_tx(
            &mut tx,
            company_os_core::guardrail_contract::RunBudgetCharge::new(
                gateway.company_id,
                gateway.run_id,
                format!("{idempotency_scope}:{suffix}"),
                dimension,
                amount,
                "llm_provider_response_acceptance",
            ),
        )
        .await
        .map_err(|error| error.to_string())?;
    }
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(())
}

fn spend_cents_from_usd(cost_usd: f64) -> Result<u64, String> {
    if !cost_usd.is_finite() || cost_usd < 0.0 {
        return Err("provider-reported cost must be a finite non-negative USD amount".to_owned());
    }
    let cents = (cost_usd * 100.0).ceil();
    if cents > u64::MAX as f64 {
        return Err("provider-reported cost exceeds the admitted budget counter".to_owned());
    }
    Ok(cents as u64)
}

impl Drop for ActiveProviderCapacityLease {
    fn drop(&mut self) {
        if self.released.swap(true, Ordering::AcqRel) {
            return;
        }
        let pool = self.pool.clone();
        let company_id = self.company_id;
        let lease_id = self.lease.lease_id;
        let fencing_token = self.lease.fencing_token;
        let holder_id = self.holder_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if let Err(error) = release_provider_capacity(
                    &pool,
                    company_id,
                    lease_id,
                    fencing_token,
                    &holder_id,
                )
                .await
                {
                    tracing::warn!(target: "hsm_llm_gateway", %error, %lease_id, "provider capacity lease release failed; TTL recovery remains active");
                }
            });
        }
    }
}

async fn release_provider_capacity(
    pool: &PgPool,
    company_id: Uuid,
    lease_id: Uuid,
    fencing_token: i64,
    holder_id: &str,
) -> Result<(), String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| error.to_string())?;
    company_os_core::guardrail_contract::release_provider_capacity_lease_tx(
        &mut tx,
        company_id,
        lease_id,
        fencing_token,
        holder_id,
    )
    .await
    .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())
}

/// Charge the provider attempt and acquire its cross-process capacity lease in
/// one transaction before the external request crosses the network boundary.
///
/// `usage` is the call's projected token volume. Besides refusing once
/// recorded spend has reached a ceiling, the call is refused when recorded
/// plus projected spend would cross one (see [`super::spend_projection`]).
/// This check never substitutes a model; callers that may step down ask
/// [`plan_active_spend_step_down`] first.
pub async fn acquire_active_provider_capacity(
    provider: &str,
    model: &str,
    usage: ProjectedUsage,
) -> Result<Option<ActiveProviderCapacityLease>, String> {
    let Some(gateway) = peek_active() else {
        return Ok(None);
    };
    let attempt_id = Uuid::new_v4();
    let idempotency_key = format!("provider-attempt:{attempt_id}");
    let mut tx =
        company_os_core::database::begin_tenant_transaction(&gateway.pool, gateway.company_id)
            .await
            .map_err(|error| error.to_string())?;
    // Company-wide kill switch and daily/monthly spend caps are re-checked on
    // every provider call, not only when the run entered its gateway scope.
    // Refusal (with its receipt) commits before returning.
    let window = read_company_spend_window_tx(&mut tx, gateway.company_id).await?;
    if let Some(message) =
        refuse_company_spend_tx(&mut tx, gateway.company_id, gateway.run_id, &window).await?
    {
        if let Err(error) = tx.commit().await {
            tracing::warn!(target: "hsm_llm_gateway", %error, "company spend refusal commit failed; refusal stands");
        }
        return Err(message);
    }
    // The run-tree spend ceiling is decided here, before the network boundary,
    // for every run of the tree: a child over the tree's ceiling is refused
    // even when its own sealed per-run budget has room. The refusal is a
    // durable system receipt on the run before this transaction commits.
    let tree = company_os_core::guardrail_contract::check_run_tree_spend_tx(
        &mut tx,
        gateway.company_id,
        gateway.run_id,
    )
    .await
    .map_err(|error| format!("run tree spend check failed: {error}"))?;
    if let Some(verdict) = tree.as_ref() {
        if verdict.refused {
            record_tree_spend_refusal_tx(&mut tx, gateway.company_id, gateway.run_id, verdict)
                .await
                .map_err(|error| format!("run tree spend refusal receipt failed: {error}"))?;
            tx.commit().await.map_err(|error| error.to_string())?;
            return Err(format!(
                "run tree spend ceiling exhausted: tree {} has recorded {} of {} USD micros; \
                 raise the ceiling with the tree-budget control to continue",
                verdict.root_run_id, verdict.spent_micros, verdict.ceiling_micros
            ));
        }
    }
    if let Some(message) = enforce_projected_spend_tx(
        &mut tx,
        gateway.company_id,
        gateway.run_id,
        &window,
        tree.as_ref(),
        spend_projection::run_cap_from_env(),
        provider,
        model,
        usage,
    )
    .await?
    {
        if let Err(error) = tx.commit().await {
            tracing::warn!(target: "hsm_llm_gateway", %error, "projected spend refusal commit failed; refusal stands");
        }
        return Err(message);
    }
    company_os_core::guardrail_contract::charge_run_budget_tx(
        &mut tx,
        company_os_core::guardrail_contract::RunBudgetCharge::new(
            gateway.company_id,
            gateway.run_id,
            &idempotency_key,
            company_os_core::guardrail_contract::BudgetDimension::ProviderAttempts,
            1,
            "llm_provider_dispatch",
        ),
    )
    .await
    .map_err(|error| error.to_string())?;
    let lease = company_os_core::guardrail_contract::acquire_provider_capacity_lease_tx(
        &mut tx,
        company_os_core::guardrail_contract::ProviderCapacityLeaseRequest::new(
            gateway.company_id,
            gateway.run_id,
            &idempotency_key,
            provider,
            model,
            &gateway.provider_capacity_holder,
            600,
        ),
    )
    .await
    .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(Some(ActiveProviderCapacityLease {
        pool: gateway.pool,
        company_id: gateway.company_id,
        holder_id: gateway.provider_capacity_holder,
        lease,
        released: Arc::new(AtomicBool::new(false)),
    }))
}

/// Governance action recorded when a model call is refused by the tree cap.
pub const TREE_SPEND_REFUSED_ACTION: &str = "run_tree_budget.refused";

async fn record_tree_spend_refusal_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    verdict: &company_os_core::guardrail_contract::TreeSpendVerdict,
) -> Result<Uuid, sqlx::Error> {
    // Reachable only inside the admitted gateway scope of a governed run, so
    // the refusal opts into system origin like other runtime receipts.
    sqlx::query_scalar(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'system', $2, 'agent_run', $3, $4, 'warning', 'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(TREE_SPEND_REFUSED_ACTION)
    .bind(run_id.to_string())
    .bind(sqlx::types::Json(serde_json::json!({
        "schema": "hsm.company_os.run_tree_budget_refusal.v1",
        "run_id": run_id,
        "root_run_id": verdict.root_run_id,
        "spent_micros": verdict.spent_micros,
        "ceiling_micros": verdict.ceiling_micros,
        "refused_at": "provider_capacity_acquisition",
    })))
    .fetch_one(&mut **tx)
    .await
}

/// Borrows the scoped gateway instead of cloning it: every runtime event
/// (including each streamed delta) reads this at publication.
pub fn active_company_id() -> Option<Uuid> {
    ACTIVE.try_with(|gateway| gateway.company_id).ok()
}

/// Task, run, branch, budget, and agent attribution for `spend_events` while gateway scope is active.
pub fn active_spend_attribution() -> (
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
    Option<Uuid>,
    Option<String>,
) {
    peek_active()
        .map(|g| {
            (
                g.task_id,
                Some(g.run_id),
                g.spend_company_agent_id,
                g.spend_agent_ref.clone(),
                g.run_fork_branch_id,
                g.budget_scope.clone(),
            )
        })
        .unwrap_or((None, None, None, None, None, None))
}

pub fn add_tokens_this_run(n: usize) {
    if let Some(g) = peek_active() {
        g.tokens_this_run.fetch_add(n, Ordering::Relaxed);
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

/// Accepts a pool or a transaction connection so the per-call admission
/// re-check reads the policy inside its own transaction.
async fn load_policy<'e, E>(executor: E, company_id: Uuid) -> Result<PolicyRow, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    let row = sqlx::query_as::<_, PolicySql>(
        r#"SELECT openrouter_key_mode, llm_kill_switch,
                  daily_spend_cap_usd::float8 AS daily_spend_cap_usd,
                  monthly_spend_cap_usd::float8 AS monthly_spend_cap_usd,
                  max_concurrent_runs, max_thread_turns, max_completion_tokens_per_run
           FROM company_llm_gateway_policy WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(executor)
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

/// Platform worst-user ceilings. They apply when neither the company's
/// `company_llm_gateway_policy` row nor the `HSM_GATEWAY_DEFAULT_*`
/// environment supplies a value, so no company ever runs the gateway
/// unbounded. They match the defaults written by `install.sh`,
/// `docker-compose.company-os.yml`, and `scripts/company-os-up.sh`
/// (see docs/company-os/RUNTIME_GUARDRAILS.md, "Finite model-gateway
/// ceilings"). A company that needs more gets an explicit policy row.
pub const PLATFORM_DEFAULT_DAILY_SPEND_CAP_USD: f64 = 25.0;
pub const PLATFORM_DEFAULT_MONTHLY_SPEND_CAP_USD: f64 = 250.0;
pub const PLATFORM_DEFAULT_MAX_THREAD_TURNS: i32 = 200;
pub const PLATFORM_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN: i32 = 200_000;

/// Resolve one ceiling: company policy row, then environment default, then
/// the platform default. Non-positive values are not ceilings (a zero or
/// negative cap would mean "refuse all work", which is the kill switch's
/// job) and are ignored at each layer.
fn resolve_ceiling<T: PartialOrd + Default + Copy>(
    policy_value: Option<T>,
    env_value: Option<T>,
    platform_default: T,
) -> T {
    let positive = |value: Option<T>| value.filter(|v| *v > T::default());
    positive(policy_value)
        .or_else(|| positive(env_value))
        .unwrap_or(platform_default)
}

fn effective_daily_cap(p: &PolicyRow) -> f64 {
    resolve_ceiling(
        p.daily_spend_cap_usd,
        env_f64("HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD"),
        PLATFORM_DEFAULT_DAILY_SPEND_CAP_USD,
    )
}

fn effective_monthly_cap(p: &PolicyRow) -> f64 {
    resolve_ceiling(
        p.monthly_spend_cap_usd,
        env_f64("HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD"),
        PLATFORM_DEFAULT_MONTHLY_SPEND_CAP_USD,
    )
}

fn effective_max_turns(p: &PolicyRow) -> i32 {
    resolve_ceiling(
        p.max_thread_turns,
        env_i32("HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS"),
        PLATFORM_DEFAULT_MAX_THREAD_TURNS,
    )
}

fn effective_max_tokens_per_run(p: &PolicyRow) -> i32 {
    resolve_ceiling(
        p.max_completion_tokens_per_run,
        env_i32("HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN"),
        PLATFORM_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN,
    )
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

async fn sum_gateway_cost_day<'e, E>(executor: E, company_id: Uuid) -> Result<f64, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    let now = Utc::now();
    let start = now.date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc();
    let v: Option<f64> = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(cost_usd), 0)::float8 FROM llm_gateway_events
           WHERE company_id = $1 AND created_at >= $2"#,
    )
    .bind(company_id)
    .bind(start)
    .fetch_one(executor)
    .await?;
    Ok(v.unwrap_or(0.0))
}

async fn sum_gateway_cost_month<'e, E>(executor: E, company_id: Uuid) -> Result<f64, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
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
    .fetch_one(executor)
    .await?;
    Ok(v.unwrap_or(0.0))
}

const KILL_SWITCH_REFUSAL_MESSAGE: &str = "LLM gateway kill switch is enabled for this company";

fn daily_cap_refusal_message(spent: f64, cap: f64) -> String {
    format!(
        "daily LLM spend cap reached ({spent:.4} >= {cap:.4} USD); raise cap or wait for UTC midnight"
    )
}

fn monthly_cap_refusal_message(spent: f64, cap: f64) -> String {
    format!("monthly LLM spend cap reached ({spent:.4} >= {cap:.4} USD)")
}

/// Governance action recorded when a model call is refused by the company-wide
/// kill switch or daily/monthly spend cap at per-call admission.
pub const COMPANY_SPEND_REFUSED_ACTION: &str = "company_llm_budget.refused";

/// Why the per-call company-wide check refused a provider call.
#[derive(Debug, Clone, PartialEq)]
enum CompanySpendRefusal {
    KillSwitch,
    DailyCap { spent: f64, cap: f64 },
    MonthlyCap { spent: f64, cap: f64 },
}

impl CompanySpendRefusal {
    /// Same strings `enter_company_llm_scope` returns for the same conditions.
    fn message(&self) -> String {
        match self {
            Self::KillSwitch => KILL_SWITCH_REFUSAL_MESSAGE.to_string(),
            Self::DailyCap { spent, cap } => daily_cap_refusal_message(*spent, *cap),
            Self::MonthlyCap { spent, cap } => monthly_cap_refusal_message(*spent, *cap),
        }
    }

    fn reason_code(&self) -> &'static str {
        match self {
            Self::KillSwitch => "llm_kill_switch",
            Self::DailyCap { .. } => "daily_spend_cap",
            Self::MonthlyCap { .. } => "monthly_spend_cap",
        }
    }
}

/// Decision order matches `enter_company_llm_scope`: kill switch, then the
/// daily cap, then the monthly cap. A cap is reached at `spent >= cap`.
fn company_spend_refusal(
    kill_switch: bool,
    daily: (f64, f64),
    monthly: (f64, f64),
) -> Option<CompanySpendRefusal> {
    if kill_switch {
        return Some(CompanySpendRefusal::KillSwitch);
    }
    if daily.0 >= daily.1 {
        return Some(CompanySpendRefusal::DailyCap {
            spent: daily.0,
            cap: daily.1,
        });
    }
    if monthly.0 >= monthly.1 {
        return Some(CompanySpendRefusal::MonthlyCap {
            spent: monthly.0,
            cap: monthly.1,
        });
    }
    None
}

/// Per-call company-wide admission, inside the provider-attempt transaction.
///
/// `enter_company_llm_scope` checks the kill switch and spend caps once when a
/// run enters its gateway scope; a long run (or many concurrent runs) can pass
/// that check and then spend past the cap. This re-checks on every provider
/// call under the same advisory lock `spend.rs` takes before recording spend,
/// so the check serializes with spend recording for the company. On refusal it
/// writes the system governance receipt and returns the refusal message; the
/// caller commits (the receipt is evidence, not control flow) and returns it.
/// Gateway cost rows are written after a call completes, so concurrent
/// in-flight calls are not counted until they are recorded.
///
/// Capacity acquisition composes the same two steps itself so it can reuse
/// the window for the projected check; this pair is the tested seam.
#[cfg(test)]
async fn enforce_company_spend_caps_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<String>, String> {
    let window = read_company_spend_window_tx(tx, company_id).await?;
    refuse_company_spend_tx(tx, company_id, run_id, &window).await
}

/// Recorded company spend against its effective caps, read under the
/// company budget advisory lock.
#[derive(Clone, Copy, Debug)]
struct CompanySpendWindow {
    kill_switch: bool,
    /// `(spent, cap)` in USD for the current UTC day.
    day: (f64, f64),
    /// `(spent, cap)` in USD for the current UTC month.
    month: (f64, f64),
}

async fn read_company_spend_window_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<CompanySpendWindow, String> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-budget.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("company spend budget lock failed: {error}"))?;
    let policy = load_policy(&mut **tx, company_id)
        .await
        .map_err(|error| format!("company spend policy check failed: {error}"))?;
    let (daily_cap, monthly_cap) = (effective_daily_cap(&policy), effective_monthly_cap(&policy));
    // The kill switch short-circuits before any sum is read.
    let (spent_day, spent_month) = if policy.llm_kill_switch {
        (0.0, 0.0)
    } else {
        (
            sum_gateway_cost_day(&mut **tx, company_id)
                .await
                .map_err(|error| format!("company daily spend check failed: {error}"))?,
            sum_gateway_cost_month(&mut **tx, company_id)
                .await
                .map_err(|error| format!("company monthly spend check failed: {error}"))?,
        )
    };
    Ok(CompanySpendWindow {
        kill_switch: policy.llm_kill_switch,
        day: (spent_day, daily_cap),
        month: (spent_month, monthly_cap),
    })
}

async fn refuse_company_spend_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    window: &CompanySpendWindow,
) -> Result<Option<String>, String> {
    let Some(refusal) = company_spend_refusal(window.kill_switch, window.day, window.month) else {
        return Ok(None);
    };
    let message = refusal.message();
    // A receipt failure must not replace the refusal: the call is refused
    // either way, so log the lost evidence and let the caller refuse.
    if let Err(error) = record_company_spend_refusal_tx(tx, company_id, run_id, &refusal).await {
        tracing::warn!(target: "hsm_llm_gateway", %error, %company_id, %run_id, "company spend refusal receipt failed; refusal stands");
    }
    Ok(Some(message))
}

async fn record_company_spend_refusal_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    refusal: &CompanySpendRefusal,
) -> Result<Uuid, sqlx::Error> {
    let (window, spent, cap) = match refusal {
        CompanySpendRefusal::KillSwitch => ("kill_switch", None, None),
        CompanySpendRefusal::DailyCap { spent, cap } => ("utc_day", Some(*spent), Some(*cap)),
        CompanySpendRefusal::MonthlyCap { spent, cap } => ("utc_month", Some(*spent), Some(*cap)),
    };
    // Reachable only inside the admitted gateway scope of a governed run, so
    // the refusal opts into system origin like other runtime receipts.
    sqlx::query_scalar(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'system', $2, 'agent_run', $3, $4, 'warning', 'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(COMPANY_SPEND_REFUSED_ACTION)
    .bind(run_id.to_string())
    .bind(sqlx::types::Json(serde_json::json!({
        "schema": "hsm.company_os.company_llm_budget_refusal.v1",
        "reason_code": refusal.reason_code(),
        "run_id": run_id,
        "window": window,
        "spent_usd": spent,
        "cap_usd": cap,
        "message": refusal.message(),
        "refused_at": "provider_capacity_acquisition",
    })))
    .fetch_one(&mut **tx)
    .await
}

/// Remaining room under every ceiling that applies to this run's next call.
/// `run_cap` is the opt-in per-run ceiling
/// ([`spend_projection::RUN_PROJECTED_CAP_ENV`]); its spend is the run's
/// recorded `llm_gateway_events` cost. Gateway cost rows land after a call
/// completes, so calls still in flight are not yet counted.
async fn spend_headroom_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    window: &CompanySpendWindow,
    tree: Option<&company_os_core::guardrail_contract::TreeSpendVerdict>,
    run_cap: Option<f64>,
) -> Result<SpendHeadroom, String> {
    let run = match run_cap {
        Some(cap) => {
            let spent: f64 = sqlx::query_scalar(
                r#"SELECT COALESCE(SUM(cost_usd), 0)::float8 FROM llm_gateway_events
                   WHERE company_id = $1 AND run_id = $2"#,
            )
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|error| format!("run spend check failed: {error}"))?;
            Some((spent, cap))
        }
        None => None,
    };
    Ok(SpendHeadroom {
        company_day: Some(window.day),
        company_month: Some(window.month),
        run_tree: tree.map(|verdict| {
            (
                verdict.spent_micros as f64 / 1_000_000.0,
                verdict.ceiling_micros as f64 / 1_000_000.0,
            )
        }),
        run,
    })
}

fn is_local_provider(provider: &str) -> bool {
    matches!(
        provider.trim().to_ascii_lowercase().as_str(),
        "ollama" | "local"
    )
}

/// Price one model for projection: a local provider is free, then the
/// `model_pricing` row, then the global output price. `None` when nothing
/// prices the model; scope entry already refuses paid work in that state, so
/// the per-call projection is skipped rather than guessed.
async fn resolve_model_price_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    provider: &str,
    model: &str,
) -> Result<Option<ModelPrice>, String> {
    if is_local_provider(provider) {
        return Ok(Some(ModelPrice::LOCAL));
    }
    if provider == "opencode" && model == crate::model_config::OPENCODE_FREE_MODEL {
        return Ok(Some(ModelPrice {
            source: PriceSource::OpenCodeFree,
            ..ModelPrice::LOCAL
        }));
    }
    let row: Option<(f64, f64)> = sqlx::query_as(
        r#"SELECT input_cost_per_mtok::float8, output_cost_per_mtok::float8
           FROM model_pricing WHERE model_id = $1"#,
    )
    .bind(spend_projection::pricing_key(model))
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("model price lookup failed: {error}"))?;
    if let Some((input, output)) = row {
        return Ok(Some(ModelPrice {
            input_usd_per_mtok: input,
            output_usd_per_mtok: output,
            source: PriceSource::ModelPricing,
        }));
    }
    Ok(super::spend::configured_output_price_per_1k_usd()
        .map(ModelPrice::from_global_output_price_per_1k))
}

/// The transport a ladder rung runs on, inferred the same way the company
/// fallback binding infers it.
fn rung_provider(model: &str) -> Option<String> {
    HostModelBinding::company_adopted_fallback(model)
        .ok()
        .map(|binding| binding.provider)
}

/// Per-call projected admission inside the provider-attempt transaction,
/// after the recorded-spend checks have admitted the call. Refuses when the
/// call's projected cost exceeds the tightest remaining headroom, writing a
/// `company_llm_budget.refused` receipt with a `projected_*` reason code.
/// Never substitutes a model.
#[allow(clippy::too_many_arguments)]
async fn enforce_projected_spend_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    window: &CompanySpendWindow,
    tree: Option<&company_os_core::guardrail_contract::TreeSpendVerdict>,
    run_cap: Option<f64>,
    provider: &str,
    model: &str,
    usage: ProjectedUsage,
) -> Result<Option<String>, String> {
    let Some(price) = resolve_model_price_tx(tx, provider, model).await? else {
        return Ok(None);
    };
    let headroom = spend_headroom_tx(tx, company_id, run_id, window, tree, run_cap).await?;
    let SpendDecision::Refuse {
        projected_usd,
        limit,
        remaining_usd,
    } = spend_projection::decide(model, price, usage, &headroom, &[], false)
    else {
        return Ok(None);
    };
    let message = SpendDecision::refusal_message(model, projected_usd, limit, remaining_usd);
    // As with the cap refusal, a lost receipt does not admit the call.
    if let Err(error) = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'system', $2, 'agent_run', $3, $4, 'warning', 'system')"#,
    )
    .bind(company_id)
    .bind(COMPANY_SPEND_REFUSED_ACTION)
    .bind(run_id.to_string())
    .bind(sqlx::types::Json(serde_json::json!({
        "schema": "hsm.company_os.company_llm_budget_refusal.v1",
        "reason_code": limit.refusal_reason_code(),
        "run_id": run_id,
        "model": model,
        "price_source": price.source.as_str(),
        "prompt_tokens": usage.prompt_tokens,
        "max_output_tokens": usage.max_output_tokens,
        "projected_usd": projected_usd,
        "remaining_usd": remaining_usd,
        "message": message,
        "refused_at": "provider_capacity_acquisition",
    })))
    .execute(&mut **tx)
    .await
    {
        tracing::warn!(target: "hsm_llm_gateway", %error, %company_id, %run_id, "projected spend refusal receipt failed; refusal stands");
    }
    Ok(Some(message))
}

/// Governance action recorded when a call is stepped down the ladder.
pub const COMPANY_SPEND_DEGRADED_ACTION: &str = "company_llm_budget.degraded";

/// A planned step-down: dispatch `model` instead, under `binding` when the
/// call was host-bound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendStepDown {
    pub model: String,
    pub binding: Option<HostModelBinding>,
}

/// Plan whether the next call for `model` should step down the configured
/// degradation ladder instead of being refused at capacity acquisition.
///
/// Returns `Ok(None)` (dispatch `model` unchanged) when there is no gateway
/// scope, no ladder, the call fits, no rung fits, or the active host binding
/// forbids substitution. Only an unbound call or a company-adopted fallback
/// binding may step down; attended host bindings deny model fallback, so
/// their calls are refused by [`acquire_active_provider_capacity`] instead.
///
/// The plan is advisory: capacity acquisition re-checks the stepped-down
/// call under the company budget lock. A planned step-down writes a
/// `company_llm_budget.degraded` receipt.
pub async fn plan_active_spend_step_down(
    model: &str,
    usage: ProjectedUsage,
) -> Result<Option<SpendStepDown>, String> {
    let Some(gateway) = peek_active() else {
        return Ok(None);
    };
    let ladder = spend_projection::ladder_from_env();
    if ladder.is_empty() {
        return Ok(None);
    }
    let binding = active_host_model_binding();
    let mut tx =
        company_os_core::database::begin_tenant_transaction(&gateway.pool, gateway.company_id)
            .await
            .map_err(|error| error.to_string())?;
    let step = plan_spend_step_down_tx(
        &mut tx,
        gateway.company_id,
        gateway.run_id,
        binding.as_ref(),
        model,
        usage,
        &ladder,
        spend_projection::run_cap_from_env(),
    )
    .await?;
    if step.is_some() {
        tx.commit().await.map_err(|error| error.to_string())?;
    }
    Ok(step)
}

/// [`plan_active_spend_step_down`] inside the caller's tenant transaction.
/// On a step-down the degradation receipt is written to `tx`; the caller
/// commits.
#[allow(clippy::too_many_arguments)]
async fn plan_spend_step_down_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    binding: Option<&HostModelBinding>,
    model: &str,
    usage: ProjectedUsage,
    ladder: &[String],
    run_cap: Option<f64>,
) -> Result<Option<SpendStepDown>, String> {
    if binding.is_some_and(|binding| {
        binding.source != super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK
    }) {
        return Ok(None);
    }
    let provider = binding
        .map(|binding| binding.provider.clone())
        .or_else(|| rung_provider(model))
        .unwrap_or_else(|| "openrouter".to_owned());
    let window = read_company_spend_window_tx(tx, company_id).await?;
    if window.kill_switch {
        return Ok(None);
    }
    let tree = company_os_core::guardrail_contract::check_run_tree_spend_tx(tx, company_id, run_id)
        .await
        .map_err(|error| format!("run tree spend check failed: {error}"))?;
    let headroom =
        spend_headroom_tx(tx, company_id, run_id, &window, tree.as_ref(), run_cap).await?;
    let Some(price) = resolve_model_price_tx(tx, &provider, model).await? else {
        return Ok(None);
    };
    let mut priced = Vec::with_capacity(ladder.len());
    for rung in ladder {
        let Some(rung_provider) = rung_provider(rung) else {
            continue;
        };
        if let Some(rung_price) = resolve_model_price_tx(tx, &rung_provider, rung).await? {
            priced.push(PricedRung {
                model: rung.clone(),
                price: rung_price,
            });
        }
    }
    let SpendDecision::StepDown {
        model: to_model,
        price: to_price,
        projected_usd,
        original_projected_usd,
        limit,
        remaining_usd,
    } = spend_projection::decide(model, price, usage, &headroom, &priced, true)
    else {
        return Ok(None);
    };
    let reason = format!(
        "spend_degradation: {model} projected {original_projected_usd:.4} USD exceeds {} headroom {remaining_usd:.4} USD",
        limit.refusal_reason_code()
    );
    let degraded_binding = binding
        .map(|binding| binding.spend_degraded(&to_model, &reason))
        .transpose()?;
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'system', $2, 'agent_run', $3, $4, 'warning', 'system')"#,
    )
    .bind(company_id)
    .bind(COMPANY_SPEND_DEGRADED_ACTION)
    .bind(run_id.to_string())
    .bind(sqlx::types::Json(serde_json::json!({
        "schema": "hsm.company_os.company_llm_budget_degradation.v1",
        "reason_code": limit.refusal_reason_code(),
        "run_id": run_id,
        "from_model": model,
        "from_price_source": price.source.as_str(),
        "from_projected_usd": original_projected_usd,
        "to_model": to_model,
        "to_price_source": to_price.source.as_str(),
        "to_projected_usd": projected_usd,
        "remaining_usd": remaining_usd,
        "prompt_tokens": usage.prompt_tokens,
        "max_output_tokens": usage.max_output_tokens,
        "host_bound": degraded_binding.is_some(),
    })))
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("spend degradation receipt failed: {error}"))?;
    Ok(Some(SpendStepDown {
        model: to_model,
        binding: degraded_binding,
    }))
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
    run_fork_branch_id: Option<Uuid>,
    budget_scope: Option<&str>,
    spend_company_agent_id: Option<Uuid>,
    spend_agent_ref: Option<&str>,
) -> Result<ActiveLlmGateway, String> {
    // Snapshot and validate the process credential boundary before policy
    // selection or any BYO secret can be loaded from the tenant vault.
    let credential_boundary =
        company_os_core::credential_boundary::CredentialBoundaryConfig::from_env()
            .map_err(|error| error.to_string())?;
    // Production posture must not read the platform key from the host
    // environment: the isolated credential gateway is the only supported key
    // provenance. Fail closed rather than admitting paid work with an ambient
    // key. Local/dev (no APP_ENV) keeps the documented OPENROUTER_API_KEY path.
    if super::runtime_policy::is_production_app_env() && !credential_boundary.is_enforced() {
        return Err("production posture requires the credential boundary: set \
             HSM_CREDENTIAL_BOUNDARY=openrouter-gateway-v1 and a generated gateway key; refusing \
             to read OPENROUTER_API_KEY from the host environment"
            .to_string());
    }
    let evidence_pool =
        evidence_pool.ok_or_else(|| "trusted LLM gateway evidence lane unavailable".to_string())?;
    let policy = load_policy(pool, company_id)
        .await
        .map_err(|e| e.to_string())?;

    let policy_key_mode = policy.openrouter_key_mode.trim().to_ascii_lowercase();
    if credential_boundary.is_enforced() && policy_key_mode == "byo" {
        return Err("credential boundary refuses BYO OpenRouter credentials".to_string());
    }

    if policy.llm_kill_switch {
        return Err(KILL_SWITCH_REFUSAL_MESSAGE.to_string());
    }

    // Paid work needs a resolvable price before it is admitted. Provider-reported
    // cost is credited when a response carries one, but admission cannot depend
    // on a response that has not happened yet (review finding AG-2).
    if super::spend::configured_output_price_per_1k_usd().is_none() {
        return Err(super::spend::unpriced_refusal());
    }

    let daily_cap = effective_daily_cap(&policy);
    let spent = sum_gateway_cost_day(pool, company_id)
        .await
        .map_err(|e| e.to_string())?;
    if spent >= daily_cap {
        let message = daily_cap_refusal_message(spent, daily_cap);
        crate::observability::emit_alert(crate::observability::Alert {
            severity: crate::observability::AlertSeverity::Warning,
            title: format!("LLM gateway daily spend cap reached: company {company_id}"),
            message: format!("company {company_id}: {message}"),
        });
        return Err(message);
    }

    let monthly_cap = effective_monthly_cap(&policy);
    let spent = sum_gateway_cost_month(pool, company_id)
        .await
        .map_err(|e| e.to_string())?;
    if spent >= monthly_cap {
        let message = monthly_cap_refusal_message(spent, monthly_cap);
        crate::observability::emit_alert(crate::observability::Alert {
            severity: crate::observability::AlertSeverity::Warning,
            title: format!("LLM gateway monthly spend cap reached: company {company_id}"),
            message: format!("company {company_id}: {message}"),
        });
        return Err(message);
    }

    if let Some(tid) = thread_id {
        let max_t = effective_max_turns(&policy);
        let n = count_thread_turns(pool, tid)
            .await
            .map_err(|e| e.to_string())?;
        if n >= max_t as i64 {
            return Err(format!(
                "thread turn limit reached ({n} >= {max_t} user/assistant messages)"
            ));
        }
    }

    let mode = policy_key_mode;
    let key_mode = if mode == "byo" { "byo" } else { "platform" }.to_string();

    let openrouter_api_key = if credential_boundary.is_enforced() {
        credential_boundary.openrouter_api_key().map(str::to_owned)
    } else if key_mode == "byo" {
        let k = load_byo_openrouter_key(pool, company_id).await?;
        let s = k.filter(|v| !v.trim().is_empty()).ok_or_else(|| {
            "BYO OpenRouter mode is enabled but no `openrouter_api_key` credential is configured"
                .to_string()
        })?;
        Some(s)
    } else {
        std::env::var("OPENROUTER_API_KEY")
            .ok()
            .filter(|value| !value.trim().is_empty())
    };
    let openrouter_base_url = if credential_boundary.is_enforced() {
        company_os_core::credential_boundary::OPENROUTER_GATEWAY_URL.to_owned()
    } else {
        crate::llm::client::openrouter_endpoint()?
    };
    let local_allowed = !credential_boundary.is_enforced();
    let ollama_base_url = local_allowed.then(transport::ollama_endpoint);
    transport::verify_run(pool, company_id, run_id).await?;
    credential_boundary
        .validate_provider(
            "openrouter",
            &openrouter_base_url,
            openrouter_api_key.as_deref(),
        )
        .map_err(|error| error.to_string())?;

    let max_completion_tokens_per_run = Some(effective_max_tokens_per_run(&policy));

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

    if run_fork_branch_id.is_some() != budget_scope.is_some() {
        return Err(
            "run-fork gateway attribution requires branch id and budget scope together".to_string(),
        );
    }
    let budget_scope = budget_scope
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_string);
    if run_fork_branch_id.is_some() && budget_scope.is_none() {
        return Err("run-fork budget scope cannot be empty".to_string());
    }

    let guardrail_contract =
        company_os_core::guardrail_contract::load_effective_guardrails(pool, company_id, run_id)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| {
                "Company LLM scope requires a sealed effective guardrail contract".to_string()
            })?;
    let context_config =
        super::effective_guardrails::context_config_from_contract(&guardrail_contract)?;
    let request_charge_id = Uuid::new_v4();
    let mut budget_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| error.to_string())?;
    company_os_core::guardrail_contract::charge_run_budget_tx(
        &mut budget_tx,
        company_os_core::guardrail_contract::RunBudgetCharge::new(
            company_id,
            run_id,
            format!("gateway-request:{request_charge_id}"),
            company_os_core::guardrail_contract::BudgetDimension::Requests,
            1,
            "company_llm_scope",
        ),
    )
    .await
    .map_err(|error| error.to_string())?;
    budget_tx
        .commit()
        .await
        .map_err(|error| error.to_string())?;

    let g = ActiveLlmGateway {
        pool: pool.clone(),
        evidence_pool: evidence_pool.clone(),
        company_id,
        thread_id,
        task_id,
        run_id,
        key_mode: key_mode.clone(),
        openrouter_api_key,
        openrouter_base_url,
        ollama_base_url,
        vllm: local_allowed
            .then(|| transport::local_server("vllm"))
            .flatten(),
        sglang: local_allowed
            .then(|| transport::local_server("sglang"))
            .flatten(),
        tokens_this_run: std::sync::Arc::new(AtomicUsize::new(0)),
        calls_this_run: std::sync::Arc::new(AtomicUsize::new(0)),
        api_token_sha256: bearer_sha256,
        max_completion_tokens_per_run,
        spend_company_agent_id,
        spend_agent_ref,
        run_fork_branch_id,
        budget_scope,
        guardrail_contract,
        context_config,
        provider_capacity_holder: format!("run:{run_id}:scope:{}", Uuid::new_v4()),
    };

    Ok(g)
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

/// Bounded retry attempts for a spend record before it is given up on. A
/// `cost_usd` row is the only record of what a completed call spent; losing
/// it to one transient insert failure silently under-counts spend against
/// the daily/monthly caps, so a single failure must not be the end of the
/// attempt.
const SPEND_LOG_MAX_ATTEMPTS: u32 = 5;

// 13 arguments plus the usage detail: this is the gateway event record, one
// parameter per column the receipt carries. A params struct here would be the
// same fields with an extra name, and both call sites already pass them
// positionally from a single site.
#[allow(clippy::too_many_arguments)]
pub fn spawn_log_llm_gateway_event(
    pool: PgPool,
    company_id: Uuid,
    thread_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Uuid,
    model: String,
    prompt_tokens: i32,
    cached_input_tokens: Option<i32>,
    cache_creation_input_tokens: Option<i32>,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
    latency_ms: i64,
    key_mode: String,
    api_token_sha256: Option<String>,
    detail: GatewayUsageDetail,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_error = None;
        for attempt in 0..SPEND_LOG_MAX_ATTEMPTS {
            if attempt > 0 {
                let backoff_ms = 200u64 * (1u64 << (attempt - 1));
                tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
            }
            match record_llm_gateway_event(
                &pool,
                company_id,
                thread_id,
                task_id,
                run_id,
                &model,
                prompt_tokens,
                cached_input_tokens,
                cache_creation_input_tokens,
                completion_tokens,
                total_tokens,
                cost_usd,
                latency_ms,
                &key_mode,
                api_token_sha256.as_deref(),
                detail,
            )
            .await
            {
                Ok(()) => return,
                Err(e) => last_error = Some(e),
            }
        }
        if let Some(e) = last_error {
            tracing::warn!(
                target: "hsm_llm_gateway",
                error = %e,
                %company_id,
                %run_id,
                cost_usd = ?cost_usd,
                attempts = SPEND_LOG_MAX_ATTEMPTS,
                "llm_gateway_events insert failed after retries; spend for this call is not recorded"
            );
        }
    })
}

// Same fields as `spawn_log_llm_gateway_event`, which is its only caller.
#[allow(clippy::too_many_arguments)]
async fn record_llm_gateway_event(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Option<Uuid>,
    task_id: Option<Uuid>,
    run_id: Uuid,
    model: &str,
    prompt_tokens: i32,
    cached_input_tokens: Option<i32>,
    cache_creation_input_tokens: Option<i32>,
    completion_tokens: i32,
    total_tokens: i32,
    cost_usd: Option<f64>,
    latency_ms: i64,
    key_mode: &str,
    api_token_sha256: Option<&str>,
    detail: GatewayUsageDetail,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    sqlx::query(
        r#"SELECT public.company_record_llm_gateway_event_with_cache(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11::numeric,$12,$13,$14,$15,$16,$17,$18
           )"#,
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(task_id)
    .bind(run_id)
    .bind(model)
    .bind(prompt_tokens)
    .bind(cached_input_tokens)
    .bind(cache_creation_input_tokens)
    .bind(completion_tokens)
    .bind(total_tokens)
    .bind(cost_usd)
    .bind(latency_ms)
    .bind(key_mode)
    .bind(api_token_sha256)
    .bind(detail.cache_read_input_tokens)
    .bind(detail.cache_creation_input_tokens)
    .bind(detail.reasoning_output_tokens)
    .bind(detail.call_seq)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Billing classes beyond the prompt/completion totals, `None` when the
/// provider did not report them (migration 20260929010000).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GatewayUsageDetail {
    pub cache_read_input_tokens: Option<i32>,
    pub cache_creation_input_tokens: Option<i32>,
    pub reasoning_output_tokens: Option<i32>,
    pub call_seq: Option<i32>,
}

impl GatewayUsageDetail {
    /// Keeps only classes consistent with the row's totals. The recorder
    /// refuses cache tokens above `prompt_tokens` or reasoning above
    /// `completion_tokens`, and a refusal would drop the whole receipt, so an
    /// inconsistent provider report is recorded as not reported instead.
    fn from_billing(
        billing: &hsm_agent_transport::TokenUsage,
        call_seq: usize,
        prompt_tokens: i32,
        completion_tokens: i32,
    ) -> Self {
        let narrow = |value: Option<u64>| value.and_then(|value| i32::try_from(value).ok());
        let (cache_read, cache_write) = (
            narrow(billing.cache_read_input_tokens),
            narrow(billing.cache_creation_input_tokens),
        );
        let cache_fits = i64::from(cache_read.unwrap_or(0)) + i64::from(cache_write.unwrap_or(0))
            <= i64::from(prompt_tokens);
        let reasoning = narrow(billing.reasoning_output_tokens)
            .filter(|reasoning| *reasoning <= completion_tokens);
        Self {
            cache_read_input_tokens: cache_read.filter(|_| cache_fits),
            cache_creation_input_tokens: cache_write.filter(|_| cache_fits),
            reasoning_output_tokens: reasoning,
            call_seq: i32::try_from(call_seq).ok(),
        }
    }
}

/// Top-level `cache_control` marker for an OpenRouter request, when it pays.
///
/// OpenRouter caches OpenAI, DeepSeek and similar models automatically, but
/// Anthropic models only when the request asks; the top-level form follows
/// the growing conversation like Anthropic's automatic caching. Returns
/// `None` for other endpoints and models, or when
/// `HSM_OPENROUTER_PROMPT_CACHE` is `0`/`false`/`off`.
pub(crate) fn openrouter_prompt_cache_marker(base_url: &str, model: &str) -> Option<Value> {
    let disabled = std::env::var("HSM_OPENROUTER_PROMPT_CACHE")
        .map(|value| matches!(value.trim(), "0" | "false" | "off"))
        .unwrap_or(false);
    let anthropic = model
        .trim()
        .trim_start_matches("openrouter/")
        .starts_with("anthropic/");
    (!disabled && anthropic && base_url.contains("openrouter.ai"))
        .then(|| serde_json::json!({"type": "ephemeral"}))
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
    let (cached_input_tokens, cache_creation_input_tokens) = cache_token_counts(usage);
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
    let billing = hsm_agent_transport::TokenUsage::from_openai_chat(usage);
    let call_seq = g.calls_this_run.fetch_add(1, Ordering::Relaxed) + 1;
    let pool = g.evidence_pool.clone();
    // Fire-and-forget from this synchronous call site; the handle itself is
    // what makes the write awaitable for a caller (or test) that has one.
    let _spend_log_handle = spawn_log_llm_gateway_event(
        pool,
        g.company_id,
        g.thread_id,
        g.task_id,
        g.run_id,
        model.to_string(),
        pt,
        cached_input_tokens,
        cache_creation_input_tokens,
        ct,
        tt,
        cost,
        latency_ms as i64,
        g.key_mode.clone(),
        g.api_token_sha256.clone(),
        GatewayUsageDetail::from_billing(&billing, call_seq, pt, ct),
    );
    tracing::info!(
        target: "hsm_llm_gateway",
        company_id = %g.company_id,
        thread_id = ?g.thread_id,
        task_id = ?g.task_id,
        run_id = %g.run_id,
        call_seq,
        model = %model,
        prompt_tokens = pt,
        cached_input_tokens = ?cached_input_tokens,
        provider_cache_creation_input_tokens = ?cache_creation_input_tokens,
        completion_tokens = ct,
        total_tokens = tt,
        uncached_input_tokens = ?billing.input_tokens,
        cache_read_input_tokens = ?billing.cache_read_input_tokens,
        cache_creation_input_tokens = ?billing.cache_creation_input_tokens,
        cache_hit = billing.cache_read_input_tokens.is_some_and(|read| read > 0),
        reasoning_output_tokens = ?billing.reasoning_output_tokens,
        cost_usd = ?cost,
        latency_ms,
        key_mode = %g.key_mode,
        api_token_sha256 = ?g.api_token_sha256,
        "openrouter completion"
    );
}

fn cache_token_counts(usage: &Value) -> (Option<i32>, Option<i32>) {
    let to_nonnegative_i32 = |value: Option<&Value>| {
        value
            .and_then(Value::as_i64)
            .filter(|value| *value >= 0)
            .and_then(|value| i32::try_from(value).ok())
    };
    let details = usage
        .get("prompt_tokens_details")
        .or_else(|| usage.get("input_tokens_details"));
    let cached = to_nonnegative_i32(
        details
            .and_then(|details| details.get("cached_tokens"))
            .or_else(|| usage.get("cached_input_tokens"))
            .or_else(|| usage.get("cache_read_input_tokens")),
    );
    let created = to_nonnegative_i32(
        details
            .and_then(|details| {
                details
                    .get("cache_creation_tokens")
                    .or_else(|| details.get("cache_write_tokens"))
            })
            .or_else(|| usage.get("cache_creation_input_tokens"))
            .or_else(|| usage.get("cache_write_input_tokens")),
    );
    (cached, created)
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

    #[test]
    fn context_history_limits_charge_the_fixed_prompt_with_the_route_counter() {
        #[derive(Debug)]
        struct OneTokenPerKilobyte;
        impl hsm_agent_context::TokenCounter for OneTokenPerKilobyte {
            fn count_text(&self, text: &str) -> usize {
                text.len().div_ceil(1_000)
            }
            fn source(&self) -> hsm_agent_context::TokenCountSource {
                hsm_agent_context::TokenCountSource::Tokenizer {
                    name: "kilobyte".into(),
                }
            }
        }
        let config = hsm_agent_context::ContextConfig {
            context_window_tokens: 10_000,
            compact_at_percent: 100,
            retained_message_token_budget: usize::MAX,
            min_preserved_recent_turns: 2,
            ..hsm_agent_context::ContextConfig::default()
        };
        let system_prompt = "s".repeat(20_000);
        let (approx_budget, floor) = context_history_limits(
            &config,
            &system_prompt,
            "hi",
            &hsm_agent_context::ApproxTokenCounter,
        );
        let (cheap_budget, _) =
            context_history_limits(&config, &system_prompt, "hi", &OneTokenPerKilobyte);
        assert_eq!(floor, 2);
        assert!(
            approx_budget < 5_000,
            "bytes ÷ 4 charges the 20 kB prompt ~5k tokens: {approx_budget}"
        );
        assert!(
            cheap_budget > 9_900,
            "a cheaper tokenizer leaves the history almost the whole window: {cheap_budget}"
        );
    }

    #[test]
    fn cache_token_counts_preserve_missing_and_supported_provider_fields() {
        let openrouter = serde_json::json!({
            "prompt_tokens_details": {"cached_tokens": 17, "cache_write_tokens": 4}
        });
        assert_eq!(cache_token_counts(&openrouter), (Some(17), Some(4)));

        let openai = serde_json::json!({
            "input_tokens_details": {"cached_tokens": 12}
        });
        assert_eq!(cache_token_counts(&openai), (Some(12), None));

        let anthropic_style = serde_json::json!({
            "cache_read_input_tokens": 9,
            "cache_creation_input_tokens": 3
        });
        assert_eq!(cache_token_counts(&anthropic_style), (Some(9), Some(3)));

        assert_eq!(cache_token_counts(&serde_json::json!({})), (None, None));
        assert_eq!(
            cache_token_counts(&serde_json::json!({"cached_input_tokens": -1})),
            (None, None)
        );
    }

    #[test]
    fn gateway_usage_detail_keeps_only_classes_consistent_with_totals() {
        let billing = hsm_agent_transport::TokenUsage {
            input_tokens: Some(50),
            cache_read_input_tokens: Some(800),
            cache_creation_input_tokens: Some(150),
            output_tokens: Some(40),
            reasoning_output_tokens: Some(20),
        };
        assert_eq!(
            GatewayUsageDetail::from_billing(&billing, 3, 1000, 40),
            GatewayUsageDetail {
                cache_read_input_tokens: Some(800),
                cache_creation_input_tokens: Some(150),
                reasoning_output_tokens: Some(20),
                call_seq: Some(3),
            }
        );
        let unfit = GatewayUsageDetail::from_billing(&billing, 1, 0, 10);
        assert_eq!(
            (
                unfit.cache_read_input_tokens,
                unfit.cache_creation_input_tokens,
                unfit.reasoning_output_tokens
            ),
            (None, None, None),
            "a report the recorder would refuse is kept as not reported, so the receipt still lands"
        );
    }

    #[test]
    fn openrouter_prompt_cache_marker_only_targets_anthropic_on_openrouter() {
        let openrouter = "https://openrouter.ai/api/v1";
        assert_eq!(
            openrouter_prompt_cache_marker(openrouter, "anthropic/claude-sonnet-5"),
            Some(serde_json::json!({"type": "ephemeral"}))
        );
        assert!(
            openrouter_prompt_cache_marker(openrouter, "openrouter/anthropic/claude-sonnet-5")
                .is_some()
        );
        assert_eq!(
            openrouter_prompt_cache_marker(openrouter, "openai/gpt-5.6"),
            None,
            "OpenAI models cache automatically"
        );
        assert_eq!(
            openrouter_prompt_cache_marker(
                "http://127.0.0.1:11434/v1",
                "anthropic/claude-sonnet-5"
            ),
            None,
            "only OpenRouter understands the marker"
        );
    }

    #[test]
    fn ceilings_fall_back_to_finite_platform_defaults() {
        let unconfigured = PolicyRow::default();
        assert_eq!(
            unconfigured.daily_spend_cap_usd, None,
            "fixture must model a company with no policy row"
        );
        assert_eq!(
            resolve_ceiling(None, None, PLATFORM_DEFAULT_DAILY_SPEND_CAP_USD),
            25.0
        );
        assert_eq!(
            resolve_ceiling(None, None, PLATFORM_DEFAULT_MONTHLY_SPEND_CAP_USD),
            250.0
        );
        assert_eq!(
            resolve_ceiling(None, None, PLATFORM_DEFAULT_MAX_THREAD_TURNS),
            200
        );
        assert_eq!(
            resolve_ceiling(None, None, PLATFORM_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN),
            200_000
        );
        assert!(PLATFORM_DEFAULT_DAILY_SPEND_CAP_USD > 0.0);
        assert!(PLATFORM_DEFAULT_MONTHLY_SPEND_CAP_USD > 0.0);
        assert!(PLATFORM_DEFAULT_MAX_THREAD_TURNS > 0);
        assert!(PLATFORM_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN > 0);
    }

    #[test]
    fn company_policy_wins_over_environment_which_wins_over_platform_default() {
        assert_eq!(resolve_ceiling(Some(7.5), Some(40.0), 25.0), 7.5);
        assert_eq!(resolve_ceiling(None, Some(40.0), 25.0), 40.0);
        assert_eq!(resolve_ceiling(Some(12), Some(300), 200), 12);
        assert_eq!(resolve_ceiling(None, Some(300), 200), 300);
    }

    #[test]
    fn non_positive_values_are_not_ceilings_and_do_not_reopen_the_gateway() {
        assert_eq!(resolve_ceiling(Some(0.0), None, 25.0), 25.0);
        assert_eq!(resolve_ceiling(Some(-1.0), Some(0.0), 25.0), 25.0);
        assert_eq!(resolve_ceiling(None, Some(-5), 200), 200);
        assert_eq!(resolve_ceiling(Some(0), Some(90), 200), 90);
    }

    #[test]
    fn company_spend_refusal_orders_kill_switch_then_daily_then_monthly() {
        assert_eq!(
            company_spend_refusal(true, (99.0, 1.0), (99.0, 1.0)),
            Some(CompanySpendRefusal::KillSwitch),
            "the kill switch wins over any cap"
        );
        assert_eq!(
            company_spend_refusal(false, (1.0, 1.0), (99.0, 1.0)),
            Some(CompanySpendRefusal::DailyCap {
                spent: 1.0,
                cap: 1.0
            }),
            "a cap is reached at spent == cap, and daily is decided before monthly"
        );
        assert_eq!(
            company_spend_refusal(false, (0.5, 1.0), (2.0, 2.0)),
            Some(CompanySpendRefusal::MonthlyCap {
                spent: 2.0,
                cap: 2.0
            })
        );
        assert_eq!(company_spend_refusal(false, (0.5, 1.0), (1.5, 2.0)), None);
    }

    #[test]
    fn per_call_refusal_messages_match_the_scope_entry_strings() {
        assert_eq!(
            CompanySpendRefusal::DailyCap {
                spent: 2.0,
                cap: 1.0
            }
            .message(),
            "daily LLM spend cap reached (2.0000 >= 1.0000 USD); raise cap or wait for UTC midnight"
        );
        assert_eq!(
            CompanySpendRefusal::MonthlyCap {
                spent: 3.0,
                cap: 2.5
            }
            .message(),
            "monthly LLM spend cap reached (3.0000 >= 2.5000 USD)"
        );
        assert_eq!(
            CompanySpendRefusal::KillSwitch.message(),
            "LLM gateway kill switch is enabled for this company"
        );
    }

    async fn seed_company_with_gateway_policy(
        pool: &PgPool,
        slug: &str,
        daily_cap: f64,
        kill_switch: bool,
    ) -> Uuid {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_llm_gateway_policy(company_id,daily_spend_cap_usd,llm_kill_switch) VALUES($1,$2,$3)",
        )
        .bind(company_id)
        .bind(daily_cap)
        .bind(kill_switch)
        .execute(pool)
        .await
        .unwrap();
        company_id
    }

    async fn company_spend_receipt_reasons(
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
    ) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT payload->>'reason_code' FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3",
        )
        .bind(company_id)
        .bind(COMPANY_SPEND_REFUSED_ACTION)
        .bind(run_id.to_string())
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn per_call_check_refuses_over_the_daily_cap_and_ledgers_the_refusal(pool: PgPool) {
        let company_id = seed_company_with_gateway_policy(&pool, "per-call-cap", 1.0, false).await;
        let run_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO llm_gateway_events(company_id,run_id,provider,model,cost_usd) VALUES($1,$2,'gateway','fixture',2.0)",
        )
        .bind(company_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let refused = enforce_company_spend_caps_tx(&mut tx, company_id, run_id)
            .await
            .unwrap()
            .expect("recorded spend over the daily cap must refuse the call");
        tx.commit().await.unwrap();

        assert!(
            refused.starts_with("daily LLM spend cap reached"),
            "refusal must reuse the scope-entry message, got {refused:?}"
        );
        assert_eq!(
            company_spend_receipt_reasons(&pool, company_id, run_id).await,
            vec!["daily_spend_cap".to_string()],
            "the refusal must leave exactly one governance receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn per_call_check_refuses_when_the_kill_switch_is_flipped_mid_run(pool: PgPool) {
        let company_id =
            seed_company_with_gateway_policy(&pool, "per-call-kill", 100.0, true).await;
        let run_id = Uuid::new_v4();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let refused = enforce_company_spend_caps_tx(&mut tx, company_id, run_id)
            .await
            .unwrap()
            .expect("the kill switch must refuse the call");
        tx.commit().await.unwrap();

        assert_eq!(
            refused,
            "LLM gateway kill switch is enabled for this company"
        );
        assert_eq!(
            company_spend_receipt_reasons(&pool, company_id, run_id).await,
            vec!["llm_kill_switch".to_string()]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn per_call_check_admits_under_the_cap_without_a_receipt(pool: PgPool) {
        let company_id = seed_company_with_gateway_policy(&pool, "per-call-ok", 100.0, false).await;
        let run_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO llm_gateway_events(company_id,run_id,provider,model,cost_usd) VALUES($1,$2,'gateway','fixture',0.5)",
        )
        .bind(company_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let verdict = enforce_company_spend_caps_tx(&mut tx, company_id, run_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(verdict, None, "spend under both caps must be admitted");
        assert!(company_spend_receipt_reasons(&pool, company_id, run_id)
            .await
            .is_empty());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
            None,
            None,
            2,
            3,
            Some(0.125_f64),
            10,
            "platform",
            None,
            GatewayUsageDetail::default(),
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn spawn_log_llm_gateway_event_is_awaitable_and_persists(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('gateway-awaitable-spend','Gateway awaitable spend') RETURNING id",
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

        // Before the fix, spawn_log_llm_gateway_event returned `()`: nothing
        // let a caller (or test) await the write it kicked off, so a failed
        // insert was unrecoverable and unobservable. Owning and joining the
        // handle is exactly the async-completion seam AGENTS.md requires, and
        // it is what makes this assertion possible at all.
        let handle = spawn_log_llm_gateway_event(
            pool.clone(),
            company_id,
            None,
            Some(task_id),
            run_id,
            "openrouter/test".to_string(),
            1,
            None,
            None,
            2,
            3,
            Some(0.5_f64),
            10,
            "platform".to_string(),
            None,
            GatewayUsageDetail::default(),
        );
        handle.await.expect("spend-log task must not panic");

        let cost: f64 = sqlx::query_scalar(
            "SELECT cost_usd::float8 FROM llm_gateway_events WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("the spend row must be persisted once the awaited task completes");
        assert_eq!(cost, 0.5);
    }

    async fn seed_model_price(pool: &PgPool, model_id: &str, input: f64, output: f64) {
        sqlx::query(
            "INSERT INTO model_pricing(model_id,provider,input_cost_per_mtok,output_cost_per_mtok) VALUES($1,'openrouter',$2,$3)",
        )
        .bind(model_id)
        .bind(input)
        .bind(output)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn record_gateway_cost(pool: &PgPool, company_id: Uuid, run_id: Uuid, cost_usd: f64) {
        sqlx::query(
            "INSERT INTO llm_gateway_events(company_id,run_id,provider,model,cost_usd) VALUES($1,$2,'gateway','fixture',$3)",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(cost_usd)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn receipt_payloads(pool: &PgPool, company_id: Uuid, action: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2 ORDER BY created_at",
        )
        .bind(company_id)
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// 10k prompt + 4k output at 15/75 USD per Mtok projects 0.45 USD.
    const FRONTIER_USAGE: ProjectedUsage = ProjectedUsage {
        prompt_tokens: 10_000,
        max_output_tokens: 4_000,
    };

    /// Runs the recorded-spend checks and then the projected check, as
    /// capacity acquisition does, and returns the projected verdict.
    async fn projected_verdict(
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
        run_cap: Option<f64>,
        provider: &str,
        model: &str,
    ) -> Option<String> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .unwrap();
        let window = read_company_spend_window_tx(&mut tx, company_id)
            .await
            .unwrap();
        assert_eq!(
            refuse_company_spend_tx(&mut tx, company_id, run_id, &window)
                .await
                .unwrap(),
            None,
            "fixture must stay under every recorded-spend cap"
        );
        let verdict = enforce_projected_spend_tx(
            &mut tx,
            company_id,
            run_id,
            &window,
            None,
            run_cap,
            provider,
            model,
            FRONTIER_USAGE,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        verdict
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn projected_check_refuses_a_call_that_would_cross_the_daily_cap(pool: PgPool) {
        let company_id = seed_company_with_gateway_policy(&pool, "projected-day", 1.0, false).await;
        seed_model_price(&pool, "test/frontier", 15.0, 75.0).await;
        record_gateway_cost(&pool, company_id, Uuid::new_v4(), 0.9).await;
        let run_id = Uuid::new_v4();

        let refused = projected_verdict(
            &pool,
            company_id,
            run_id,
            None,
            "openrouter",
            "openrouter/test/frontier",
        )
        .await
        .expect("0.9 recorded + 0.45 projected crosses the 1.0 daily cap");

        assert!(refused.starts_with("projected LLM spend"), "{refused}");
        let receipts = receipt_payloads(&pool, company_id, COMPANY_SPEND_REFUSED_ACTION).await;
        assert_eq!(
            receipts.len(),
            1,
            "exactly one refusal receipt: {receipts:?}"
        );
        assert_eq!(receipts[0]["reason_code"], "projected_daily_spend_cap");
        assert_eq!(receipts[0]["price_source"], "model_pricing");
        assert_eq!(receipts[0]["run_id"], run_id.to_string());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn projected_check_admits_a_call_that_fits_without_a_receipt(pool: PgPool) {
        let company_id = seed_company_with_gateway_policy(&pool, "projected-fit", 1.0, false).await;
        seed_model_price(&pool, "test/frontier", 15.0, 75.0).await;
        record_gateway_cost(&pool, company_id, Uuid::new_v4(), 0.1).await;

        let verdict = projected_verdict(
            &pool,
            company_id,
            Uuid::new_v4(),
            None,
            "openrouter",
            "test/frontier",
        )
        .await;

        assert_eq!(verdict, None, "0.1 + 0.45 stays under the 1.0 daily cap");
        assert!(
            receipt_payloads(&pool, company_id, COMPANY_SPEND_REFUSED_ACTION)
                .await
                .is_empty()
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn opt_in_run_cap_refuses_on_the_runs_own_recorded_spend(pool: PgPool) {
        let company_id =
            seed_company_with_gateway_policy(&pool, "projected-run", 100.0, false).await;
        seed_model_price(&pool, "test/frontier", 15.0, 75.0).await;
        let run_id = Uuid::new_v4();
        record_gateway_cost(&pool, company_id, run_id, 0.3).await;
        // Another run's spend does not count against this run's cap.
        record_gateway_cost(&pool, company_id, Uuid::new_v4(), 5.0).await;

        assert_eq!(
            projected_verdict(
                &pool,
                company_id,
                run_id,
                None,
                "openrouter",
                "test/frontier"
            )
            .await,
            None,
            "without the opt-in cap only company caps apply"
        );
        projected_verdict(
            &pool,
            company_id,
            run_id,
            Some(0.5),
            "openrouter",
            "test/frontier",
        )
        .await
        .expect("0.3 recorded + 0.45 projected crosses the 0.5 run cap");

        let receipts = receipt_payloads(&pool, company_id, COMPANY_SPEND_REFUSED_ACTION).await;
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["reason_code"], "projected_run_spend_cap");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_local_provider_call_is_never_refused_by_projection(pool: PgPool) {
        let company_id =
            seed_company_with_gateway_policy(&pool, "projected-local", 100.0, false).await;
        let run_id = Uuid::new_v4();
        record_gateway_cost(&pool, company_id, run_id, 0.5).await;

        assert_eq!(
            projected_verdict(&pool, company_id, run_id, Some(0.5), "ollama", "qwen3:8b").await,
            None
        );
    }

    async fn plan_step_down(
        pool: &PgPool,
        company_id: Uuid,
        run_id: Uuid,
        binding: Option<&HostModelBinding>,
        ladder: &[&str],
    ) -> Option<SpendStepDown> {
        let ladder: Vec<String> = ladder.iter().map(|rung| (*rung).to_owned()).collect();
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .unwrap();
        let step = plan_spend_step_down_tx(
            &mut tx,
            company_id,
            run_id,
            binding,
            "test/frontier",
            FRONTIER_USAGE,
            &ladder,
            Some(0.5),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        step
    }

    async fn seed_ladder_fixture(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id = seed_company_with_gateway_policy(pool, slug, 100.0, false).await;
        seed_model_price(pool, "test/frontier", 15.0, 75.0).await;
        seed_model_price(pool, "test/mid", 3.0, 15.0).await;
        let run_id = Uuid::new_v4();
        record_gateway_cost(pool, company_id, run_id, 0.3).await;
        (company_id, run_id)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn worker_lane_call_steps_down_to_the_first_rung_that_fits_with_a_receipt(pool: PgPool) {
        let (company_id, run_id) = seed_ladder_fixture(&pool, "ladder-worker").await;
        let adopted = HostModelBinding::company_adopted_fallback("test/frontier").unwrap();

        let step = plan_step_down(
            &pool,
            company_id,
            run_id,
            Some(&adopted),
            &["test/frontier", "test/mid", "qwen3:8b"],
        )
        .await
        .expect("0.45 projected against 0.2 run headroom must step down");

        assert_eq!(step.model, "test/mid", "mid (0.09) fits and precedes local");
        let binding = step
            .binding
            .expect("a bound call steps down under a derived binding");
        assert_eq!(binding.model, "test/frontier");
        assert_eq!(binding.effective_model, "test/mid");
        binding.validate_for_event().unwrap();
        let receipts = receipt_payloads(&pool, company_id, COMPANY_SPEND_DEGRADED_ACTION).await;
        assert_eq!(receipts.len(), 1, "{receipts:?}");
        assert_eq!(receipts[0]["from_model"], "test/frontier");
        assert_eq!(receipts[0]["to_model"], "test/mid");
        assert_eq!(receipts[0]["reason_code"], "projected_run_spend_cap");
        assert_eq!(receipts[0]["host_bound"], true);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn exhausted_headroom_falls_through_to_the_local_rung(pool: PgPool) {
        let (company_id, run_id) = seed_ladder_fixture(&pool, "ladder-local").await;
        record_gateway_cost(&pool, company_id, run_id, 0.2).await;

        let step = plan_step_down(&pool, company_id, run_id, None, &["test/mid", "qwen3:8b"])
            .await
            .expect("an exhausted run cap must fall through to the free rung");

        assert_eq!(step.model, "qwen3:8b");
        assert_eq!(step.binding, None, "an unbound call stays unbound");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn attended_host_bindings_never_step_down(pool: PgPool) {
        let (company_id, run_id) = seed_ladder_fixture(&pool, "ladder-attended").await;
        let attended = HostModelBinding::host_selected(
            crate::company_os::host_model_binding::SOURCE_ZERON_SELECTED,
            "openrouter",
            "test/frontier",
            "zeron:test",
        )
        .unwrap();

        assert_eq!(
            plan_step_down(
                &pool,
                company_id,
                run_id,
                Some(&attended),
                &["test/mid", "qwen3:8b"]
            )
            .await,
            None,
            "an attended binding denies fallback, so capacity acquisition refuses instead"
        );
        assert!(
            receipt_payloads(&pool, company_id, COMPANY_SPEND_DEGRADED_ACTION)
                .await
                .is_empty()
        );
    }
}
