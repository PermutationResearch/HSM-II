//! Immutable effective guardrails resolved once for an admitted Company OS run.
//!
//! Callers provide independently evidenced narrowing layers. This module owns
//! composition, validation, stable ordering, and content addressing; callers
//! do not reimplement strictest-wins rules at each execution seam.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const EFFECTIVE_GUARDRAIL_SCHEMA: &str = "hsm.company_os.effective_guardrails.v1";

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct GuardrailSourceRef {
    pub kind: String,
    pub id: String,
    pub digest: String,
}

impl GuardrailSourceRef {
    #[must_use]
    pub fn new(kind: impl Into<String>, id: impl Into<String>, digest: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            digest: digest.into(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PartialRunBudgetLimits {
    pub requests: Option<u64>,
    pub provider_attempts: Option<u64>,
    pub tool_calls: Option<u64>,
    pub tokens: Option<u64>,
    pub wall_time_ms: Option<u64>,
    pub effort_units: Option<u64>,
    pub subagents: Option<u64>,
    pub recursion_depth: Option<u64>,
    pub spend_cents: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunBudgetLimits {
    pub requests: u64,
    pub provider_attempts: u64,
    pub tool_calls: u64,
    pub tokens: u64,
    pub wall_time_ms: u64,
    pub effort_units: u64,
    pub subagents: u64,
    pub recursion_depth: u64,
    pub spend_cents: u64,
}

impl From<RunBudgetLimits> for PartialRunBudgetLimits {
    fn from(value: RunBudgetLimits) -> Self {
        Self {
            requests: Some(value.requests),
            provider_attempts: Some(value.provider_attempts),
            tool_calls: Some(value.tool_calls),
            tokens: Some(value.tokens),
            wall_time_ms: Some(value.wall_time_ms),
            effort_units: Some(value.effort_units),
            subagents: Some(value.subagents),
            recursion_depth: Some(value.recursion_depth),
            spend_cents: Some(value.spend_cents),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PartialContextThresholds {
    pub window_tokens: Option<u64>,
    pub compact_at_percent: Option<u64>,
    pub tool_output_tokens: Option<u64>,
    pub retained_message_tokens: Option<u64>,
    pub min_preserved_recent_turns: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ContextThresholds {
    pub window_tokens: u64,
    pub compact_at_percent: u64,
    pub tool_output_tokens: u64,
    pub retained_message_tokens: u64,
    pub min_preserved_recent_turns: u64,
}

impl From<ContextThresholds> for PartialContextThresholds {
    fn from(value: ContextThresholds) -> Self {
        Self {
            window_tokens: Some(value.window_tokens),
            compact_at_percent: Some(value.compact_at_percent),
            tool_output_tokens: Some(value.tool_output_tokens),
            retained_message_tokens: Some(value.retained_message_tokens),
            min_preserved_recent_turns: Some(value.min_preserved_recent_turns),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolDisposition {
    Allow,
    Prompt,
    Deny,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct GuardrailLayer {
    pub source: GuardrailSourceRef,
    #[serde(default)]
    pub limits: PartialRunBudgetLimits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_providers: Option<BTreeSet<String>>,
    #[serde(default)]
    pub tool_policy: BTreeMap<String, ToolDisposition>,
    #[serde(default)]
    pub context: PartialContextThresholds,
    #[serde(default)]
    pub provider_concurrency: BTreeMap<String, u64>,
    #[serde(default)]
    pub require_deferred_tool_discovery: bool,
    #[serde(default)]
    pub require_read_receipts: bool,
    #[serde(default)]
    pub deny_generated_file_edits: bool,
}

impl GuardrailLayer {
    /// Compile only the explicit `guardrails` section of a RuntimePolicy,
    /// task, or workflow document. Unrelated policy keys cannot accidentally
    /// become authority merely because they share a familiar name.
    pub fn from_policy_document(
        source: GuardrailSourceRef,
        document: &serde_json::Value,
    ) -> Result<Self, String> {
        let raw = document
            .pointer("/run_capabilities/guardrails")
            .or_else(|| document.get("guardrails"));
        let Some(raw) = raw else {
            return Ok(Self {
                source,
                ..Self::default()
            });
        };
        let object = raw
            .as_object()
            .ok_or_else(|| "guardrails policy section must be an object".to_owned())?;
        if let Some(unknown) = object.keys().find(|key| {
            !matches!(
                key.as_str(),
                "limits"
                    | "allowed_providers"
                    | "tool_policy"
                    | "context"
                    | "provider_concurrency"
                    | "require_deferred_tool_discovery"
                    | "require_read_receipts"
                    | "deny_generated_file_edits"
            )
        }) {
            return Err(format!("unsupported guardrails policy field `{unknown}`"));
        }
        let limits = match object.get("limits") {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|error| format!("invalid guardrail limits: {error}"))?,
            None => PartialRunBudgetLimits::default(),
        };
        let allowed_providers = match object.get("allowed_providers") {
            Some(value) => Some(
                serde_json::from_value(value.clone())
                    .map_err(|error| format!("invalid allowed provider set: {error}"))?,
            ),
            None => None,
        };
        let tool_policy = match object.get("tool_policy") {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|error| format!("invalid tool policy: {error}"))?,
            None => BTreeMap::new(),
        };
        let context = match object.get("context") {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|error| format!("invalid context thresholds: {error}"))?,
            None => PartialContextThresholds::default(),
        };
        let provider_concurrency = match object.get("provider_concurrency") {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|error| format!("invalid provider concurrency: {error}"))?,
            None => BTreeMap::new(),
        };
        validate_provider_set(allowed_providers.as_ref())?;
        validate_tool_policy(&tool_policy)?;
        validate_provider_concurrency(&provider_concurrency)?;
        Ok(Self {
            source,
            limits,
            allowed_providers,
            tool_policy,
            context,
            provider_concurrency,
            require_deferred_tool_discovery: bool_field(object, "require_deferred_tool_discovery")?,
            require_read_receipts: bool_field(object, "require_read_receipts")?,
            deny_generated_file_edits: bool_field(object, "deny_generated_file_edits")?,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EffectiveGuardrailContract {
    pub schema: String,
    pub digest: String,
    pub sources: Vec<GuardrailSourceRef>,
    pub limits: RunBudgetLimits,
    pub allowed_providers: BTreeSet<String>,
    pub tool_policy: BTreeMap<String, ToolDisposition>,
    pub context: ContextThresholds,
    pub provider_concurrency: BTreeMap<String, u64>,
    pub require_deferred_tool_discovery: bool,
    pub require_read_receipts: bool,
    pub deny_generated_file_edits: bool,
}

#[derive(Serialize)]
struct DigestDocument<'a> {
    schema: &'a str,
    sources: &'a [GuardrailSourceRef],
    limits: &'a RunBudgetLimits,
    allowed_providers: &'a BTreeSet<String>,
    tool_policy: &'a BTreeMap<String, ToolDisposition>,
    context: &'a ContextThresholds,
    provider_concurrency: &'a BTreeMap<String, u64>,
    require_deferred_tool_discovery: bool,
    require_read_receipts: bool,
    deny_generated_file_edits: bool,
}

pub fn resolve_effective_guardrails(
    mut layers: Vec<GuardrailLayer>,
) -> Result<EffectiveGuardrailContract, String> {
    if layers.is_empty() {
        return Err("at least one guardrail layer is required".into());
    }
    for layer in &layers {
        validate_source(&layer.source)?;
        validate_provider_set(layer.allowed_providers.as_ref())?;
        validate_tool_policy(&layer.tool_policy)?;
        validate_provider_concurrency(&layer.provider_concurrency)?;
    }
    layers
        .sort_by(|left, right| source_sort_key(&left.source).cmp(&source_sort_key(&right.source)));

    let limits = RunBudgetLimits {
        requests: resolve_limit(&layers, "requests", |value| value.requests)?,
        provider_attempts: resolve_limit(&layers, "provider_attempts", |value| {
            value.provider_attempts
        })?,
        tool_calls: resolve_limit(&layers, "tool_calls", |value| value.tool_calls)?,
        tokens: resolve_limit(&layers, "tokens", |value| value.tokens)?,
        wall_time_ms: resolve_limit(&layers, "wall_time_ms", |value| value.wall_time_ms)?,
        effort_units: resolve_limit(&layers, "effort_units", |value| value.effort_units)?,
        subagents: resolve_limit(&layers, "subagents", |value| value.subagents)?,
        recursion_depth: resolve_limit(&layers, "recursion_depth", |value| value.recursion_depth)?,
        spend_cents: resolve_limit(&layers, "spend_cents", |value| value.spend_cents)?,
    };

    let allowed_providers = layers
        .iter()
        .filter_map(|layer| layer.allowed_providers.clone())
        .reduce(|left, right| left.intersection(&right).cloned().collect())
        .ok_or_else(|| "allowed_providers must be declared by at least one layer".to_owned())?;
    if allowed_providers.is_empty() {
        return Err("guardrail layers have no provider in common".into());
    }

    let mut tool_policy: BTreeMap<String, ToolDisposition> = BTreeMap::new();
    for layer in &layers {
        for (tool, disposition) in &layer.tool_policy {
            tool_policy
                .entry(tool.clone())
                .and_modify(|current| *current = (*current).max(*disposition))
                .or_insert(*disposition);
        }
    }
    let context = ContextThresholds {
        window_tokens: resolve_context_min(&layers, "window_tokens", |value| value.window_tokens)?,
        compact_at_percent: resolve_context_min(&layers, "compact_at_percent", |value| {
            value.compact_at_percent
        })?,
        tool_output_tokens: resolve_context_min(&layers, "tool_output_tokens", |value| {
            value.tool_output_tokens
        })?,
        retained_message_tokens: resolve_context_min(
            &layers,
            "retained_message_tokens",
            |value| value.retained_message_tokens,
        )?,
        min_preserved_recent_turns: layers
            .iter()
            .filter_map(|layer| layer.context.min_preserved_recent_turns)
            .max()
            .ok_or_else(|| {
                "guardrail context threshold `min_preserved_recent_turns` is missing".to_owned()
            })?,
    };
    validate_context(&context)?;
    let mut provider_concurrency = BTreeMap::new();
    for provider in &allowed_providers {
        let limit = layers
            .iter()
            .filter_map(|layer| layer.provider_concurrency.get(provider).copied())
            .min()
            .ok_or_else(|| format!("provider `{provider}` has no concurrency ceiling"))?;
        provider_concurrency.insert(provider.clone(), limit);
    }
    let require_deferred_tool_discovery = layers
        .iter()
        .any(|layer| layer.require_deferred_tool_discovery);
    let require_read_receipts = layers.iter().any(|layer| layer.require_read_receipts);
    let deny_generated_file_edits = layers.iter().any(|layer| layer.deny_generated_file_edits);
    let sources: Vec<_> = layers.into_iter().map(|layer| layer.source).collect();
    let digest = effective_digest(
        &sources,
        &limits,
        &allowed_providers,
        &tool_policy,
        &context,
        &provider_concurrency,
        require_deferred_tool_discovery,
        require_read_receipts,
        deny_generated_file_edits,
    )?;
    Ok(EffectiveGuardrailContract {
        schema: EFFECTIVE_GUARDRAIL_SCHEMA.into(),
        digest,
        sources,
        limits,
        allowed_providers,
        tool_policy,
        context,
        provider_concurrency,
        require_deferred_tool_discovery,
        require_read_receipts,
        deny_generated_file_edits,
    })
}

fn effective_digest(
    sources: &[GuardrailSourceRef],
    limits: &RunBudgetLimits,
    allowed_providers: &BTreeSet<String>,
    tool_policy: &BTreeMap<String, ToolDisposition>,
    context: &ContextThresholds,
    provider_concurrency: &BTreeMap<String, u64>,
    require_deferred_tool_discovery: bool,
    require_read_receipts: bool,
    deny_generated_file_edits: bool,
) -> Result<String, String> {
    let digest_document = DigestDocument {
        schema: EFFECTIVE_GUARDRAIL_SCHEMA,
        sources,
        limits,
        allowed_providers,
        tool_policy,
        context,
        provider_concurrency,
        require_deferred_tool_discovery,
        require_read_receipts,
        deny_generated_file_edits,
    };
    let encoded = serde_json::to_vec(&digest_document)
        .map_err(|error| format!("guardrail contract could not be encoded: {error}"))?;
    Ok(format!("sha256:{:x}", Sha256::digest(encoded)))
}

fn verify_contract(contract: &EffectiveGuardrailContract) -> Result<(), String> {
    if contract.schema != EFFECTIVE_GUARDRAIL_SCHEMA {
        return Err("effective guardrail schema is unsupported".into());
    }
    // Revalidate the sealed policy as well as its digest. This prevents an
    // older persisted wildcard grant from becoming a compatibility bypass.
    validate_tool_policy(&contract.tool_policy)?;
    let expected = effective_digest(
        &contract.sources,
        &contract.limits,
        &contract.allowed_providers,
        &contract.tool_policy,
        &contract.context,
        &contract.provider_concurrency,
        contract.require_deferred_tool_discovery,
        contract.require_read_receipts,
        contract.deny_generated_file_edits,
    )?;
    if contract.digest != expected {
        return Err("effective guardrail contract digest does not match its document".into());
    }
    Ok(())
}

/// Seal one resolved contract inside the caller's run-admission transaction.
/// Replaying the exact same document is idempotent; any mismatch fails closed.
pub async fn seal_effective_guardrails_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    contract: &EffectiveGuardrailContract,
) -> Result<(), sqlx::Error> {
    verify_contract(contract).map_err(sqlx::Error::Protocol)?;
    let document = serde_json::to_value(contract)
        .map_err(|error| sqlx::Error::Protocol(format!("encode guardrail contract: {error}")))?;
    let source_refs = serde_json::to_value(&contract.sources)
        .map_err(|error| sqlx::Error::Protocol(format!("encode guardrail sources: {error}")))?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO agent_run_guardrail_contracts
             (run_id,company_id,schema,digest,document,source_refs)
           SELECT run.id,run.company_id,$3,$4,$5,$6
           FROM agent_runs run
           WHERE run.id=$1 AND run.company_id=$2
           ON CONFLICT (run_id) DO NOTHING
           RETURNING run_id"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(EFFECTIVE_GUARDRAIL_SCHEMA)
    .bind(&contract.digest)
    .bind(&document)
    .bind(&source_refs)
    .fetch_optional(&mut **tx)
    .await?;
    if inserted.is_some() {
        return Ok(());
    }

    let existing: Option<(Uuid, String, serde_json::Value)> = sqlx::query_as(
        "SELECT company_id,digest,document FROM agent_run_guardrail_contracts WHERE run_id=$1",
    )
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    match existing {
        Some((stored_company, stored_digest, stored_document))
            if stored_company == company_id
                && stored_digest == contract.digest
                && stored_document == document =>
        {
            Ok(())
        }
        Some(_) => Err(sqlx::Error::Protocol(
            "effective guardrail contract is already sealed with different evidence".into(),
        )),
        None => Err(sqlx::Error::Protocol(
            "cannot seal guardrails for an unknown company run".into(),
        )),
    }
}

/// Load the exact contract admitted for a run. Absence is explicit so callers
/// can refuse governed execution rather than substituting live mutable policy.
pub async fn load_effective_guardrails(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<EffectiveGuardrailContract>, sqlx::Error> {
    let document: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT document FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await?;
    document.map(decode_contract_document).transpose()
}

/// Transaction-scoped variant used by final effect-admission paths so the
/// loaded immutable contract and the decision receipt share one commit.
pub async fn load_effective_guardrails_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<EffectiveGuardrailContract>, sqlx::Error> {
    let document: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT document FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    document.map(decode_contract_document).transpose()
}

fn decode_contract_document(
    document: serde_json::Value,
) -> Result<EffectiveGuardrailContract, sqlx::Error> {
    let contract: EffectiveGuardrailContract = serde_json::from_value(document)
        .map_err(|error| sqlx::Error::Protocol(format!("decode guardrail contract: {error}")))?;
    verify_contract(&contract).map_err(sqlx::Error::Protocol)?;
    Ok(contract)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetDimension {
    Requests,
    ProviderAttempts,
    ToolCalls,
    Tokens,
    WallTimeMs,
    EffortUnits,
    Subagents,
    RecursionDepth,
    SpendCents,
}

impl BudgetDimension {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::ProviderAttempts => "provider_attempts",
            Self::ToolCalls => "tool_calls",
            Self::Tokens => "tokens",
            Self::WallTimeMs => "wall_time_ms",
            Self::EffortUnits => "effort_units",
            Self::Subagents => "subagents",
            Self::RecursionDepth => "recursion_depth",
            Self::SpendCents => "spend_cents",
        }
    }

    fn limit(self, contract: &EffectiveGuardrailContract) -> u64 {
        match self {
            Self::Requests => contract.limits.requests,
            Self::ProviderAttempts => contract.limits.provider_attempts,
            Self::ToolCalls => contract.limits.tool_calls,
            Self::Tokens => contract.limits.tokens,
            Self::WallTimeMs => contract.limits.wall_time_ms,
            Self::EffortUnits => contract.limits.effort_units,
            Self::Subagents => contract.limits.subagents,
            Self::RecursionDepth => contract.limits.recursion_depth,
            Self::SpendCents => contract.limits.spend_cents,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunBudgetCharge {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub idempotency_key: String,
    pub dimension: BudgetDimension,
    pub amount: u64,
    pub source: String,
}

impl RunBudgetCharge {
    #[must_use]
    pub fn new(
        company_id: Uuid,
        run_id: Uuid,
        idempotency_key: impl Into<String>,
        dimension: BudgetDimension,
        amount: u64,
        source: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            run_id,
            idempotency_key: idempotency_key.into(),
            dimension,
            amount,
            source: source.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunBudgetReceipt {
    pub event_id: Uuid,
    pub usage_after: i64,
    pub admitted_limit: i64,
    pub contract_digest: String,
}

type UsageRow = (i64, i64, i64, i64, i64, i64, i64, i64, i64);

/// Atomically charges the one durable budget ledger owned by an admitted run.
/// The run row is serialized across processes; exact idempotent replays return
/// the original receipt without consuming the budget twice.
pub async fn charge_run_budget_tx(
    tx: &mut Transaction<'_, Postgres>,
    charge: RunBudgetCharge,
) -> Result<RunBudgetReceipt, sqlx::Error> {
    validate_budget_charge(&charge).map_err(sqlx::Error::Protocol)?;
    let document: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT document FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
    )
    .bind(charge.company_id)
    .bind(charge.run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let contract: EffectiveGuardrailContract = serde_json::from_value(
        document
            .ok_or_else(|| sqlx::Error::Protocol("run has no sealed guardrail contract".into()))?,
    )
    .map_err(|error| sqlx::Error::Protocol(format!("decode guardrail contract: {error}")))?;
    verify_contract(&contract).map_err(sqlx::Error::Protocol)?;
    let limit = i64::try_from(charge.dimension.limit(&contract))
        .map_err(|_| sqlx::Error::Protocol("admitted budget limit exceeds bigint".into()))?;
    let amount = i64::try_from(charge.amount)
        .map_err(|_| sqlx::Error::Protocol("budget charge exceeds bigint".into()))?;

    sqlx::query(
        r#"INSERT INTO agent_run_budget_usage(run_id,company_id)
           VALUES($1,$2) ON CONFLICT (run_id) DO NOTHING"#,
    )
    .bind(charge.run_id)
    .bind(charge.company_id)
    .execute(&mut **tx)
    .await?;
    let usage: UsageRow = sqlx::query_as(
        r#"SELECT requests,provider_attempts,tool_calls,tokens,wall_time_ms,
                  effort_units,subagents,recursion_depth,spend_cents
           FROM agent_run_budget_usage
           WHERE company_id=$1 AND run_id=$2 FOR UPDATE"#,
    )
    .bind(charge.company_id)
    .bind(charge.run_id)
    .fetch_one(&mut **tx)
    .await?;

    let existing: Option<(Uuid, String, i64, String, i64, i64, String)> = sqlx::query_as(
        r#"SELECT event_id,dimension,amount,source,usage_after,admitted_limit,contract_digest
           FROM agent_run_budget_events WHERE run_id=$1 AND idempotency_key=$2"#,
    )
    .bind(charge.run_id)
    .bind(&charge.idempotency_key)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((event_id, dimension, stored_amount, source, usage_after, admitted_limit, digest)) =
        existing
    {
        if dimension == charge.dimension.as_str()
            && stored_amount == amount
            && source == charge.source
            && digest == contract.digest
        {
            return Ok(RunBudgetReceipt {
                event_id,
                usage_after,
                admitted_limit,
                contract_digest: digest,
            });
        }
        return Err(sqlx::Error::Protocol(
            "budget idempotency key is already bound to a different charge".into(),
        ));
    }

    let current = usage_value(charge.dimension, usage);
    let usage_after = if charge.dimension == BudgetDimension::RecursionDepth {
        current.max(amount)
    } else {
        current
            .checked_add(amount)
            .ok_or_else(|| sqlx::Error::Protocol("budget usage overflow".into()))?
    };
    if usage_after > limit {
        return Err(sqlx::Error::Protocol(format!(
            "{} budget exhausted: charge {amount} would move usage from {current} to {usage_after} above admitted limit {limit}",
            charge.dimension.as_str()
        )));
    }
    let update_sql = match charge.dimension {
        BudgetDimension::Requests => "UPDATE agent_run_budget_usage SET requests=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::ProviderAttempts => "UPDATE agent_run_budget_usage SET provider_attempts=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::ToolCalls => "UPDATE agent_run_budget_usage SET tool_calls=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::Tokens => "UPDATE agent_run_budget_usage SET tokens=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::WallTimeMs => "UPDATE agent_run_budget_usage SET wall_time_ms=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::EffortUnits => "UPDATE agent_run_budget_usage SET effort_units=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::Subagents => "UPDATE agent_run_budget_usage SET subagents=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::RecursionDepth => "UPDATE agent_run_budget_usage SET recursion_depth=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
        BudgetDimension::SpendCents => "UPDATE agent_run_budget_usage SET spend_cents=$3,updated_at=clock_timestamp() WHERE company_id=$1 AND run_id=$2",
    };
    sqlx::query(update_sql)
        .bind(charge.company_id)
        .bind(charge.run_id)
        .bind(usage_after)
        .execute(&mut **tx)
        .await?;
    let event_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_budget_events
             (run_id,company_id,idempotency_key,dimension,amount,usage_after,
              admitted_limit,source,contract_digest)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING event_id"#,
    )
    .bind(charge.run_id)
    .bind(charge.company_id)
    .bind(&charge.idempotency_key)
    .bind(charge.dimension.as_str())
    .bind(amount)
    .bind(usage_after)
    .bind(limit)
    .bind(&charge.source)
    .bind(&contract.digest)
    .fetch_one(&mut **tx)
    .await?;
    Ok(RunBudgetReceipt {
        event_id,
        usage_after,
        admitted_limit: limit,
        contract_digest: contract.digest,
    })
}

fn validate_budget_charge(charge: &RunBudgetCharge) -> Result<(), String> {
    if charge.amount == 0 {
        return Err("budget charge amount must be greater than zero".into());
    }
    for (label, value) in [
        ("idempotency key", charge.idempotency_key.as_str()),
        ("source", charge.source.as_str()),
    ] {
        if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
            return Err(format!("budget charge {label} is invalid"));
        }
    }
    Ok(())
}

fn usage_value(dimension: BudgetDimension, usage: UsageRow) -> i64 {
    match dimension {
        BudgetDimension::Requests => usage.0,
        BudgetDimension::ProviderAttempts => usage.1,
        BudgetDimension::ToolCalls => usage.2,
        BudgetDimension::Tokens => usage.3,
        BudgetDimension::WallTimeMs => usage.4,
        BudgetDimension::EffortUnits => usage.5,
        BudgetDimension::Subagents => usage.6,
        BudgetDimension::RecursionDepth => usage.7,
        BudgetDimension::SpendCents => usage.8,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCapacityLeaseRequest {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub idempotency_key: String,
    pub provider: String,
    pub model: String,
    pub holder_id: String,
    pub ttl_seconds: u64,
}

impl ProviderCapacityLeaseRequest {
    #[must_use]
    pub fn new(
        company_id: Uuid,
        run_id: Uuid,
        idempotency_key: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
        holder_id: impl Into<String>,
        ttl_seconds: u64,
    ) -> Self {
        Self {
            company_id,
            run_id,
            idempotency_key: idempotency_key.into(),
            provider: provider.into(),
            model: model.into(),
            holder_id: holder_id.into(),
            ttl_seconds,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCapacityLease {
    pub lease_id: Uuid,
    pub fencing_token: i64,
    pub admitted_limit: i64,
    pub contract_digest: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

fn validate_capacity_request(request: &mut ProviderCapacityLeaseRequest) -> Result<(), String> {
    request.provider = request.provider.trim().to_ascii_lowercase();
    request.model = request.model.trim().to_owned();
    request.holder_id = request.holder_id.trim().to_owned();
    request.idempotency_key = request.idempotency_key.trim().to_owned();
    for (label, value, maximum) in [
        ("provider", request.provider.as_str(), 128),
        ("model", request.model.as_str(), 512),
        ("holder", request.holder_id.as_str(), 256),
        ("idempotency key", request.idempotency_key.as_str(), 256),
    ] {
        if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
            return Err(format!("provider capacity {label} is invalid"));
        }
    }
    if !(1..=3600).contains(&request.ttl_seconds) {
        return Err("provider capacity TTL must be between 1 and 3600 seconds".into());
    }
    Ok(())
}

/// Acquires one distributed tenant/provider/model lease under the exact
/// ceiling sealed for the run. The strictest ceiling among all live holders
/// participates, so a permissive later run cannot widen a restrictive active
/// contract. Exact retries return the original fenced lease.
pub async fn acquire_provider_capacity_lease_tx(
    tx: &mut Transaction<'_, Postgres>,
    mut request: ProviderCapacityLeaseRequest,
) -> Result<ProviderCapacityLease, sqlx::Error> {
    validate_capacity_request(&mut request).map_err(sqlx::Error::Protocol)?;
    let document: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT document FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
    )
    .bind(request.company_id)
    .bind(request.run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let contract: EffectiveGuardrailContract = serde_json::from_value(
        document
            .ok_or_else(|| sqlx::Error::Protocol("run has no sealed guardrail contract".into()))?,
    )
    .map_err(|error| sqlx::Error::Protocol(format!("decode guardrail contract: {error}")))?;
    verify_contract(&contract).map_err(sqlx::Error::Protocol)?;
    if !contract.allowed_providers.contains(&request.provider) {
        return Err(sqlx::Error::Protocol(format!(
            "provider `{}` is outside the admitted guardrail contract",
            request.provider
        )));
    }
    let requested_limit = contract
        .provider_concurrency
        .get(&request.provider)
        .copied()
        .ok_or_else(|| {
            sqlx::Error::Protocol(format!(
                "provider `{}` has no admitted concurrency ceiling",
                request.provider
            ))
        })?;
    let requested_limit = i64::try_from(requested_limit)
        .map_err(|_| sqlx::Error::Protocol("provider concurrency exceeds bigint".into()))?;
    let ttl_seconds = i64::try_from(request.ttl_seconds)
        .map_err(|_| sqlx::Error::Protocol("provider capacity TTL exceeds bigint".into()))?;

    let lock_key = format!(
        "{}\u{1f}{}\u{1f}{}",
        request.company_id, request.provider, request.model
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(lock_key)
        .execute(&mut **tx)
        .await?;

    type LeaseRow = (
        Uuid,
        String,
        String,
        String,
        i64,
        i64,
        i64,
        String,
        chrono::DateTime<chrono::Utc>,
    );
    let existing: Option<LeaseRow> = sqlx::query_as(
        r#"SELECT lease_id,provider,model,holder_id,ttl_seconds,fencing_token,
                  admitted_limit,contract_digest,expires_at
           FROM agent_provider_capacity_leases
           WHERE run_id=$1 AND idempotency_key=$2"#,
    )
    .bind(request.run_id)
    .bind(&request.idempotency_key)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((
        lease_id,
        provider,
        model,
        holder_id,
        stored_ttl,
        fencing_token,
        admitted_limit,
        digest,
        expires_at,
    )) = existing
    {
        if provider == request.provider
            && model == request.model
            && holder_id == request.holder_id
            && stored_ttl == ttl_seconds
            && digest == contract.digest
        {
            return Ok(ProviderCapacityLease {
                lease_id,
                fencing_token,
                admitted_limit,
                contract_digest: digest,
                expires_at,
            });
        }
        return Err(sqlx::Error::Protocol(
            "provider capacity idempotency key is already bound to another lease".into(),
        ));
    }

    let (live_count, active_minimum): (i64, Option<i64>) = sqlx::query_as(
        r#"SELECT count(*)::bigint,min(admitted_limit)
           FROM agent_provider_capacity_leases
           WHERE company_id=$1 AND provider=$2 AND model=$3
             AND released_at IS NULL AND expires_at > clock_timestamp()"#,
    )
    .bind(request.company_id)
    .bind(&request.provider)
    .bind(&request.model)
    .fetch_one(&mut **tx)
    .await?;
    let admitted_limit = active_minimum.map_or(requested_limit, |limit| limit.min(requested_limit));
    if live_count >= admitted_limit {
        return Err(sqlx::Error::Protocol(format!(
            "provider capacity exhausted for tenant/provider/model: {live_count} live leases at admitted limit {admitted_limit}"
        )));
    }

    let fencing_token: i64 = sqlx::query_scalar(
        r#"INSERT INTO agent_provider_capacity_fences
             (company_id,provider,model,fencing_token) VALUES($1,$2,$3,1)
           ON CONFLICT (company_id,provider,model) DO UPDATE
             SET fencing_token=agent_provider_capacity_fences.fencing_token+1
           RETURNING fencing_token"#,
    )
    .bind(request.company_id)
    .bind(&request.provider)
    .bind(&request.model)
    .fetch_one(&mut **tx)
    .await?;
    let (lease_id, expires_at): (Uuid, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        r#"INSERT INTO agent_provider_capacity_leases
             (company_id,run_id,idempotency_key,provider,model,holder_id,
              ttl_seconds,fencing_token,admitted_limit,contract_digest,expires_at)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,
                  clock_timestamp()+make_interval(secs=>$7::double precision))
           RETURNING lease_id,expires_at"#,
    )
    .bind(request.company_id)
    .bind(request.run_id)
    .bind(&request.idempotency_key)
    .bind(&request.provider)
    .bind(&request.model)
    .bind(&request.holder_id)
    .bind(ttl_seconds)
    .bind(fencing_token)
    .bind(admitted_limit)
    .bind(&contract.digest)
    .fetch_one(&mut **tx)
    .await?;
    Ok(ProviderCapacityLease {
        lease_id,
        fencing_token,
        admitted_limit,
        contract_digest: contract.digest,
        expires_at,
    })
}

/// Releases an exact fenced lease. Repeating the same release is idempotent;
/// stale holders or fencing tokens cannot release a successor.
pub async fn release_provider_capacity_lease_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    lease_id: Uuid,
    fencing_token: i64,
    holder_id: &str,
) -> Result<(), sqlx::Error> {
    let holder_id = holder_id.trim();
    if holder_id.is_empty() || holder_id.len() > 256 || holder_id.chars().any(char::is_control) {
        return Err(sqlx::Error::Protocol(
            "provider capacity release holder is invalid".into(),
        ));
    }
    let row: Option<(i64, String, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        r#"SELECT fencing_token,holder_id,released_at
           FROM agent_provider_capacity_leases
           WHERE company_id=$1 AND lease_id=$2 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(lease_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((stored_fence, stored_holder, released_at)) = row else {
        return Err(sqlx::Error::Protocol(
            "provider capacity lease does not exist".into(),
        ));
    };
    if stored_fence != fencing_token || stored_holder != holder_id {
        return Err(sqlx::Error::Protocol(
            "provider capacity lease release fence or holder does not match".into(),
        ));
    }
    if released_at.is_some() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE agent_provider_capacity_leases SET released_at=clock_timestamp() WHERE company_id=$1 AND lease_id=$2 AND released_at IS NULL",
    )
    .bind(company_id)
    .bind(lease_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn resolve_limit(
    layers: &[GuardrailLayer],
    name: &str,
    select: impl Fn(&PartialRunBudgetLimits) -> Option<u64>,
) -> Result<u64, String> {
    let value = layers
        .iter()
        .filter_map(|layer| select(&layer.limits))
        .min()
        .ok_or_else(|| format!("guardrail limit `{name}` is missing"))?;
    if value == 0 {
        return Err(format!(
            "guardrail limit `{name}` must be greater than zero"
        ));
    }
    Ok(value)
}

fn resolve_context_min(
    layers: &[GuardrailLayer],
    name: &str,
    select: impl Fn(&PartialContextThresholds) -> Option<u64>,
) -> Result<u64, String> {
    layers
        .iter()
        .filter_map(|layer| select(&layer.context))
        .min()
        .ok_or_else(|| format!("guardrail context threshold `{name}` is missing"))
}

fn validate_context(context: &ContextThresholds) -> Result<(), String> {
    if context.window_tokens == 0
        || !(1..=99).contains(&context.compact_at_percent)
        || context.tool_output_tokens == 0
        || context.tool_output_tokens > context.window_tokens
        || context.retained_message_tokens == 0
        || context.retained_message_tokens > context.window_tokens
        || context.min_preserved_recent_turns > 1_000
    {
        return Err("resolved context thresholds are invalid".into());
    }
    Ok(())
}

fn bool_field(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<bool, String> {
    match object.get(key) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("guardrails policy field `{key}` must be a boolean")),
        None => Ok(false),
    }
}

fn validate_source(source: &GuardrailSourceRef) -> Result<(), String> {
    for (label, value) in [
        ("source kind", source.kind.as_str()),
        ("source id", source.id.as_str()),
        ("source digest", source.digest.as_str()),
    ] {
        if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
            return Err(format!("guardrail {label} is invalid"));
        }
    }
    Ok(())
}

fn validate_provider_set(providers: Option<&BTreeSet<String>>) -> Result<(), String> {
    if let Some(providers) = providers {
        if providers.is_empty() || providers.len() > 64 {
            return Err("allowed provider set is invalid".into());
        }
        if providers.iter().any(|provider| invalid_key(provider)) {
            return Err("allowed provider identity is invalid".into());
        }
    }
    Ok(())
}

fn validate_tool_policy(policy: &BTreeMap<String, ToolDisposition>) -> Result<(), String> {
    if policy.len() > 4096 || policy.keys().any(|tool| invalid_key(tool)) {
        return Err("tool policy contains an invalid tool identity".into());
    }
    if matches!(
        policy.get("*"),
        Some(ToolDisposition::Allow | ToolDisposition::Prompt)
    ) {
        return Err(
            "wildcard tool policy may only deny; grants require exact tool bindings".into(),
        );
    }
    Ok(())
}

fn validate_provider_concurrency(limits: &BTreeMap<String, u64>) -> Result<(), String> {
    if limits.len() > 64
        || limits
            .iter()
            .any(|(provider, limit)| invalid_key(provider) || !(1..=1024).contains(limit))
    {
        return Err("provider concurrency limits are invalid".into());
    }
    Ok(())
}

fn invalid_key(value: &str) -> bool {
    value.trim().is_empty()
        || value.len() > 256
        || value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

fn source_sort_key(source: &GuardrailSourceRef) -> (u8, &str, &str) {
    let precedence = match source.kind.as_str() {
        "constitutional" => 0,
        "deployment" => 1,
        "runtime_policy" => 2,
        "task" => 3,
        "workflow" => 4,
        "run_capability" => 5,
        _ => 255,
    };
    (precedence, source.id.as_str(), source.digest.as_str())
}

/// Verdict of the run-tree spend ceiling for one run of the tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeSpendVerdict {
    pub root_run_id: Uuid,
    pub spent_micros: i64,
    pub ceiling_micros: i64,
    /// Recorded spend has reached the ceiling: the next model call of any
    /// run in the tree is refused.
    pub refused: bool,
}

/// The root of `run_id`'s tree: the spawn row's root when the run is a
/// bound subagent, else the run itself.
pub async fn root_run_id_for_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    let root: Option<Uuid> = sqlx::query_scalar(
        "SELECT root_run_id FROM company_os_subagent_spawns WHERE company_id=$1 AND child_run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(root.unwrap_or(run_id))
}

/// Recorded USD spend (micros) across every task of the tree rooted at
/// `root_run_id`: the root run's task plus every child task ever spawned
/// under it, failed dispatches included, because their spend was incurred.
pub async fn tree_spend_micros_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    root_run_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT COALESCE(ROUND(SUM(spend.amount) * 1000000),0)::bigint
           FROM spend_events spend
           WHERE spend.company_id=$1 AND spend.unit='usd'
             AND spend.task_id IN (
                 SELECT run.task_id FROM agent_runs_stored run
                  WHERE run.company_id=$1 AND run.id=$2 AND run.task_id IS NOT NULL
                 UNION
                 SELECT spawn.child_task_id FROM company_os_subagent_spawns spawn
                  WHERE spawn.company_id=$1 AND spawn.root_run_id=$2)"#,
    )
    .bind(company_id)
    .bind(root_run_id)
    .fetch_one(&mut **tx)
    .await
}

/// The ceiling set for a tree, if any.
pub async fn run_tree_ceiling_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    root_run_id: Uuid,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ceiling_micros FROM company_os_run_tree_budgets WHERE company_id=$1 AND root_run_id=$2",
    )
    .bind(company_id)
    .bind(root_run_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Sets (or raises/lowers) the ceiling for a tree. Returns the previous
/// ceiling so the caller's receipt can record the change.
pub async fn set_run_tree_ceiling_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    root_run_id: Uuid,
    ceiling_micros: i64,
    created_by: &str,
) -> Result<Option<i64>, sqlx::Error> {
    if ceiling_micros <= 0 {
        return Err(sqlx::Error::Protocol(
            "run tree ceiling must be a positive number of USD micros".into(),
        ));
    }
    let previous = run_tree_ceiling_tx(tx, company_id, root_run_id).await?;
    sqlx::query(
        r#"INSERT INTO company_os_run_tree_budgets(company_id, root_run_id, ceiling_micros, created_by)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (company_id, root_run_id) DO UPDATE
             SET ceiling_micros=EXCLUDED.ceiling_micros, created_by=EXCLUDED.created_by,
                 updated_at=clock_timestamp()"#,
    )
    .bind(company_id)
    .bind(root_run_id)
    .bind(ceiling_micros)
    .bind(created_by)
    .execute(&mut **tx)
    .await?;
    Ok(previous)
}

/// Checks the tree ceiling for `run_id`. `None` when the tree has no
/// ceiling; otherwise the verdict, refused once recorded spend has reached
/// the ceiling. Read-only: the caller writes the refusal receipt.
pub async fn check_run_tree_spend_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<TreeSpendVerdict>, sqlx::Error> {
    let root_run_id = root_run_id_for_tx(tx, company_id, run_id).await?;
    let Some(ceiling_micros) = run_tree_ceiling_tx(tx, company_id, root_run_id).await? else {
        return Ok(None);
    };
    let spent_micros = tree_spend_micros_tx(tx, company_id, root_run_id).await?;
    Ok(Some(TreeSpendVerdict {
        root_run_id,
        spent_micros,
        ceiling_micros,
        refused: spent_micros >= ceiling_micros,
    }))
}

#[cfg(test)]
mod tree_spend_tests {
    use super::*;

    async fn seed(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Tree Spend') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Root task','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
               VALUES($1,$2,'running','tree-test','{"task_lifecycle_authority":"none"}'::jsonb) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id, run_id)
    }

    async fn spend(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, usd: f64) {
        sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,kind,amount,unit) VALUES($1,$2,'llm_output_tokens',$3,'usd')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(usd)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_run_tree_over_its_ceiling_refuses_any_member_run(pool: sqlx::PgPool) {
        let (company_id, root_task, root_run) = seed(&pool, "tree-spend-root").await;
        // A child task + run spawned under the root.
        let child_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Child task','in_progress',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let child_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
               VALUES($1,$2,'running','tree-test','{"task_lifecycle_authority":"none"}'::jsonb) RETURNING id"#,
        )
        .bind(company_id)
        .bind(child_task)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_os_subagent_spawns
                 (company_id,parent_run_id,parent_task_id,root_run_id,spawn_depth,role,directive,spawn_key,actor,
                  child_task_id,child_run_id,dispatch_generation,state,dispatch_started_at,bound_at)
               VALUES ($1,$2,$3,$2,1,'scout','look around',$4,'parent',$5,$6,gen_random_uuid(),'bound',
                       clock_timestamp(),clock_timestamp())"#,
        )
        .bind(company_id)
        .bind(root_run)
        .bind(root_task)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(child_task)
        .bind(child_run)
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = crate::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        assert_eq!(
            check_run_tree_spend_tx(&mut tx, company_id, child_run)
                .await
                .unwrap(),
            None,
            "no ceiling row means no tree cap"
        );
        assert_eq!(
            set_run_tree_ceiling_tx(&mut tx, company_id, root_run, 1_000_000, "operator")
                .await
                .unwrap(),
            None
        );
        tx.commit().await.unwrap();

        // Spend lands on the root's task and on the child's task.
        spend(&pool, company_id, root_task, 0.40).await;
        spend(&pool, company_id, child_task, 0.30).await;
        let mut tx = crate::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let under = check_run_tree_spend_tx(&mut tx, company_id, child_run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            under.root_run_id, root_run,
            "the child resolves to its root"
        );
        assert_eq!(under.spent_micros, 700_000);
        assert!(!under.refused);
        tx.commit().await.unwrap();

        spend(&pool, company_id, child_task, 0.30).await;
        let mut tx = crate::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let root_verdict = check_run_tree_spend_tx(&mut tx, company_id, root_run)
            .await
            .unwrap()
            .unwrap();
        let child_verdict = check_run_tree_spend_tx(&mut tx, company_id, child_run)
            .await
            .unwrap()
            .unwrap();
        assert!(
            root_verdict.refused,
            "the root is refused once the tree is over"
        );
        assert!(
            child_verdict.refused,
            "the child is refused too, although its own task spent only 0.60"
        );
        assert_eq!(child_verdict.spent_micros, 1_000_000);
        // Raising the ceiling admits the tree again; the previous value is returned.
        assert_eq!(
            set_run_tree_ceiling_tx(&mut tx, company_id, root_run, 2_000_000, "operator")
                .await
                .unwrap(),
            Some(1_000_000)
        );
        assert!(
            !check_run_tree_spend_tx(&mut tx, company_id, child_run)
                .await
                .unwrap()
                .unwrap()
                .refused
        );
        assert!(
            set_run_tree_ceiling_tx(&mut tx, company_id, root_run, 0, "operator")
                .await
                .is_err(),
            "a non-positive ceiling is refused"
        );
        tx.commit().await.unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_tool_grants_are_rejected() {
        let policy = BTreeMap::from([("*".into(), ToolDisposition::Allow)]);
        assert!(validate_tool_policy(&policy).is_err());
        let policy = BTreeMap::from([("*".into(), ToolDisposition::Prompt)]);
        assert!(validate_tool_policy(&policy).is_err());
        let policy = BTreeMap::from([("*".into(), ToolDisposition::Deny)]);
        assert!(validate_tool_policy(&policy).is_ok());
    }
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    fn complete_limits(requests: u64) -> RunBudgetLimits {
        RunBudgetLimits {
            requests,
            provider_attempts: 20,
            tool_calls: 40,
            tokens: 100_000,
            wall_time_ms: 3_600_000,
            effort_units: 100,
            subagents: 8,
            recursion_depth: 4,
            spend_cents: 10_000,
        }
    }

    fn complete_context() -> ContextThresholds {
        ContextThresholds {
            window_tokens: 272_000,
            compact_at_percent: 90,
            tool_output_tokens: 12_000,
            retained_message_tokens: 64_000,
            min_preserved_recent_turns: 2,
        }
    }

    #[test]
    fn stricter_layers_resolve_to_one_stable_digest_addressed_contract() {
        let deployment = GuardrailLayer {
            source: GuardrailSourceRef::new("deployment", "runtime-defaults", "sha256:deployment"),
            limits: complete_limits(20).into(),
            allowed_providers: Some(BTreeSet::from(["openai".into(), "anthropic".into()])),
            tool_policy: BTreeMap::from([("shell".into(), ToolDisposition::Allow)]),
            context: complete_context().into(),
            provider_concurrency: BTreeMap::from([("openai".into(), 8), ("anthropic".into(), 8)]),
            ..GuardrailLayer::default()
        };
        let company = GuardrailLayer {
            source: GuardrailSourceRef::new("runtime_policy", "policy-7", "sha256:policy"),
            limits: PartialRunBudgetLimits {
                requests: Some(8),
                tool_calls: Some(12),
                ..PartialRunBudgetLimits::default()
            },
            allowed_providers: Some(BTreeSet::from(["anthropic".into(), "local".into()])),
            tool_policy: BTreeMap::from([("shell".into(), ToolDisposition::Prompt)]),
            ..GuardrailLayer::default()
        };

        let first = resolve_effective_guardrails(vec![deployment.clone(), company.clone()])
            .expect("valid narrowing contract");
        let second = resolve_effective_guardrails(vec![company, deployment])
            .expect("layer order cannot change authority");

        assert_eq!(first.schema, EFFECTIVE_GUARDRAIL_SCHEMA);
        assert_eq!(first.limits.requests, 8);
        assert_eq!(first.limits.tool_calls, 12);
        assert_eq!(
            first.allowed_providers,
            BTreeSet::from(["anthropic".into()])
        );
        assert_eq!(first.tool_policy["shell"], ToolDisposition::Prompt);
        assert_eq!(first.digest, second.digest);
        assert!(first.digest.starts_with("sha256:"));
        assert_eq!(first.sources[0].kind, "deployment");
        assert_eq!(first.sources[1].kind, "runtime_policy");
    }

    #[test]
    fn policy_documents_compile_only_explicit_narrowing_fields() {
        let layer = GuardrailLayer::from_policy_document(
            GuardrailSourceRef::new("runtime_policy", "policy-8", "sha256:policy-8"),
            &serde_json::json!({
                "unrelated": {"requests": 1},
                "guardrails": {
                    "limits": {"requests": 7, "tokens": 50000},
                    "allowed_providers": ["anthropic", "openai", "anthropic"],
                    "tool_policy": {"shell": "deny", "read_file": "allow"}
                }
            }),
        )
        .expect("valid explicit guardrail section");

        assert_eq!(layer.limits.requests, Some(7));
        assert_eq!(layer.limits.tokens, Some(50_000));
        assert_eq!(layer.limits.tool_calls, None);
        assert_eq!(layer.allowed_providers.unwrap().len(), 2);
        assert_eq!(layer.tool_policy["shell"], ToolDisposition::Deny);
    }

    #[test]
    fn context_capacity_discovery_and_editing_posture_are_resolved_once() {
        let deployment = GuardrailLayer {
            source: GuardrailSourceRef::new("deployment", "runtime-defaults", "sha256:deployment"),
            limits: complete_limits(20).into(),
            allowed_providers: Some(BTreeSet::from(["openai".into()])),
            context: ContextThresholds {
                window_tokens: 272_000,
                compact_at_percent: 90,
                tool_output_tokens: 12_000,
                retained_message_tokens: 64_000,
                min_preserved_recent_turns: 2,
            }
            .into(),
            provider_concurrency: BTreeMap::from([("openai".into(), 8)]),
            ..GuardrailLayer::default()
        };
        let company = GuardrailLayer {
            source: GuardrailSourceRef::new("runtime_policy", "policy-9", "sha256:policy-9"),
            context: PartialContextThresholds {
                window_tokens: Some(128_000),
                compact_at_percent: Some(80),
                min_preserved_recent_turns: Some(4),
                ..PartialContextThresholds::default()
            },
            provider_concurrency: BTreeMap::from([("openai".into(), 3)]),
            require_deferred_tool_discovery: true,
            require_read_receipts: true,
            deny_generated_file_edits: true,
            ..GuardrailLayer::default()
        };

        let contract = resolve_effective_guardrails(vec![deployment, company]).unwrap();
        assert_eq!(contract.context.window_tokens, 128_000);
        assert_eq!(contract.context.compact_at_percent, 80);
        assert_eq!(contract.context.tool_output_tokens, 12_000);
        assert_eq!(contract.context.min_preserved_recent_turns, 4);
        assert_eq!(contract.provider_concurrency["openai"], 3);
        assert!(contract.require_deferred_tool_discovery);
        assert!(contract.require_read_receipts);
        assert!(contract.deny_generated_file_edits);
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn sealing_is_idempotent_but_the_contract_cannot_be_replaced(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('guardrail-seal','Guardrail Seal') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','guardrail-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let contract = resolve_effective_guardrails(vec![GuardrailLayer {
            source: GuardrailSourceRef::new("deployment", "runtime-defaults", "sha256:deployment"),
            limits: complete_limits(20).into(),
            allowed_providers: Some(BTreeSet::from(["openai".into()])),
            context: complete_context().into(),
            provider_concurrency: BTreeMap::from([("openai".into(), 8)]),
            ..GuardrailLayer::default()
        }])
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        seal_effective_guardrails_tx(&mut tx, company_id, run_id, &contract)
            .await
            .expect("first seal");
        seal_effective_guardrails_tx(&mut tx, company_id, run_id, &contract)
            .await
            .expect("exact replay is idempotent");
        tx.commit().await.unwrap();

        assert_eq!(
            load_effective_guardrails(&pool, company_id, run_id)
                .await
                .unwrap(),
            Some(contract.clone())
        );

        let mut changed = contract;
        changed.limits.requests = 1;
        let mut tx = pool.begin().await.unwrap();
        let error = seal_effective_guardrails_tx(&mut tx, company_id, run_id, &changed)
            .await
            .expect_err("a different document cannot replace the seal");
        assert!(error.to_string().contains("digest does not match"));
        tx.rollback().await.unwrap();

        let error = sqlx::query("DELETE FROM agent_run_guardrail_contracts WHERE run_id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .expect_err("sealed evidence cannot be deleted");
        assert_eq!(
            error
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("55000")
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn one_budget_owner_is_atomic_idempotent_and_refuses_the_first_overage(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('guardrail-budget','Guardrail Budget') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','guardrail-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut limits = complete_limits(20);
        limits.tool_calls = 2;
        let contract = resolve_effective_guardrails(vec![GuardrailLayer {
            source: GuardrailSourceRef::new("deployment", "runtime-defaults", "sha256:deployment"),
            limits: limits.into(),
            allowed_providers: Some(BTreeSet::from(["openai".into()])),
            context: complete_context().into(),
            provider_concurrency: BTreeMap::from([("openai".into(), 8)]),
            ..GuardrailLayer::default()
        }])
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        seal_effective_guardrails_tx(&mut tx, company_id, run_id, &contract)
            .await
            .unwrap();

        let first = charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "tool-call-1",
                BudgetDimension::ToolCalls,
                1,
                "tool_registry",
            ),
        )
        .await
        .unwrap();
        let replay = charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "tool-call-1",
                BudgetDimension::ToolCalls,
                1,
                "tool_registry",
            ),
        )
        .await
        .unwrap();
        assert_eq!(first, replay);
        assert_eq!(first.usage_after, 1);
        assert_eq!(first.admitted_limit, 2);
        charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "tool-call-2",
                BudgetDimension::ToolCalls,
                1,
                "tool_registry",
            ),
        )
        .await
        .unwrap();
        let error = charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "tool-call-3",
                BudgetDimension::ToolCalls,
                1,
                "tool_registry",
            ),
        )
        .await
        .expect_err("third call exceeds the sealed limit");
        assert!(error.to_string().contains("tool_calls budget exhausted"));
        tx.commit().await.unwrap();

        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM agent_run_budget_events WHERE run_id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            event_count, 2,
            "idempotent replay writes no duplicate event"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn recursion_budget_tracks_high_water_depth_instead_of_summing_siblings(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('guardrail-depth','Guardrail Depth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','guardrail-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut limits = complete_limits(20);
        limits.recursion_depth = 3;
        let contract = resolve_effective_guardrails(vec![GuardrailLayer {
            source: GuardrailSourceRef::new("deployment", "runtime-defaults", "sha256:deployment"),
            limits: limits.into(),
            allowed_providers: Some(BTreeSet::from(["openai".into()])),
            context: complete_context().into(),
            provider_concurrency: BTreeMap::from([("openai".into(), 8)]),
            ..GuardrailLayer::default()
        }])
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        seal_effective_guardrails_tx(&mut tx, company_id, run_id, &contract)
            .await
            .unwrap();

        let depth_two = charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "spawn-depth-2",
                BudgetDimension::RecursionDepth,
                2,
                "subagent_delegation",
            ),
        )
        .await
        .unwrap();
        assert_eq!(depth_two.usage_after, 2);
        let shallower_sibling = charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "spawn-depth-1",
                BudgetDimension::RecursionDepth,
                1,
                "subagent_delegation",
            ),
        )
        .await
        .unwrap();
        assert_eq!(shallower_sibling.usage_after, 2);
        let error = charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                company_id,
                run_id,
                "spawn-depth-4",
                BudgetDimension::RecursionDepth,
                4,
                "subagent_delegation",
            ),
        )
        .await
        .expect_err("an observed depth beyond the sealed ceiling must fail");
        assert!(error
            .to_string()
            .contains("recursion_depth budget exhausted"));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn provider_capacity_is_shared_by_tenant_provider_and_model_with_fencing(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('guardrail-capacity','Guardrail Capacity') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let first_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','guardrail-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let second_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','guardrail-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let contract = resolve_effective_guardrails(vec![GuardrailLayer {
            source: GuardrailSourceRef::new("deployment", "runtime-defaults", "sha256:deployment"),
            limits: complete_limits(10).into(),
            allowed_providers: Some(BTreeSet::from(["openrouter".into()])),
            context: complete_context().into(),
            provider_concurrency: BTreeMap::from([("openrouter".into(), 1)]),
            ..GuardrailLayer::default()
        }])
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        seal_effective_guardrails_tx(&mut tx, company_id, first_run, &contract)
            .await
            .unwrap();
        seal_effective_guardrails_tx(&mut tx, company_id, second_run, &contract)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        let first = acquire_provider_capacity_lease_tx(
            &mut tx,
            ProviderCapacityLeaseRequest::new(
                company_id,
                first_run,
                "attempt-1",
                "openrouter",
                "anthropic/claude-sonnet-4",
                "worker-a",
                60,
            ),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(first.fencing_token, 1);
        assert_eq!(first.admitted_limit, 1);

        let mut tx = pool.begin().await.unwrap();
        let replay = acquire_provider_capacity_lease_tx(
            &mut tx,
            ProviderCapacityLeaseRequest::new(
                company_id,
                first_run,
                "attempt-1",
                "openrouter",
                "anthropic/claude-sonnet-4",
                "worker-a",
                60,
            ),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(replay.lease_id, first.lease_id);

        let mut tx = pool.begin().await.unwrap();
        let refusal = acquire_provider_capacity_lease_tx(
            &mut tx,
            ProviderCapacityLeaseRequest::new(
                company_id,
                second_run,
                "attempt-2",
                "openrouter",
                "anthropic/claude-sonnet-4",
                "worker-b",
                60,
            ),
        )
        .await
        .expect_err("the shared ceiling must refuse a second live lease");
        assert!(refusal.to_string().contains("provider capacity exhausted"));
        tx.rollback().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        release_provider_capacity_lease_tx(
            &mut tx,
            company_id,
            first.lease_id,
            first.fencing_token,
            "worker-a",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        let second = acquire_provider_capacity_lease_tx(
            &mut tx,
            ProviderCapacityLeaseRequest::new(
                company_id,
                second_run,
                "attempt-2",
                "openrouter",
                "anthropic/claude-sonnet-4",
                "worker-b",
                60,
            ),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(second.fencing_token, 2);
    }
}
