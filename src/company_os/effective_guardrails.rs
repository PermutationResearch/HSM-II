//! Company OS adapter that resolves the effective run guardrail contract from
//! server-owned runtime composition plus narrower company/task/run evidence.

use company_os_core::guardrail_contract::{
    resolve_effective_guardrails, ContextThresholds, EffectiveGuardrailContract, GuardrailLayer,
    GuardrailSourceRef, RunBudgetLimits, ToolDisposition,
};
use hsm_api_contract::canonical_input_digest;
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(crate) fn observation_projection_policy_from_contract(
    contract: &EffectiveGuardrailContract,
) -> hsm_agent_transport::ObservationProjectionPolicy {
    if contract.require_read_receipts {
        hsm_agent_transport::ObservationProjectionPolicy::VerifiedEvidenceReceipt {
            max_quote_lines: 8,
        }
    } else {
        hsm_agent_transport::ObservationProjectionPolicy::ImmediatePreview
    }
}

pub(crate) struct AdmissionGuardrailEvidence<'a> {
    pub runtime_composition_digest: &'a str,
    pub configured_providers: Vec<String>,
    pub active_runtime_policy: Option<(&'a str, &'a Value)>,
    pub task_id: Option<Uuid>,
    pub task_policy: Option<&'a Value>,
    pub requested_provider: Option<&'a str>,
}

/// Read-only tools that are safe to expose without a separately admitted
/// execution capability. Writes, shell access, network access, and background
/// execution must be named by a governed policy/capability binding.
const BASELINE_READ_ONLY_TOOLS: &[&str] = &[
    // The run's own thread memory (chat_memory_tool.rs): company and thread
    // are host scope, so these read nothing the turn could not already see.
    "chat_date",
    "chat_zoom",
    "company_list_tasks",
    "company_memory_search",
    "company_tool_describe",
    "company_tool_discover",
    "find",
    "grep",
    "list_directory",
    "read",
    // Deferred discovery (`require_deferred_tool_discovery`) exposes only this
    // schema, so without it no tool is reachable. It searches the turn's own
    // registry, which holds only contract-allowed tools, and grants nothing:
    // each activated tool still meets this contract on every call.
    hsm_agent_tools::tool_search::TOOL_SEARCH_NAME,
];

fn baseline_tool_policy() -> BTreeMap<String, ToolDisposition> {
    let mut policy: BTreeMap<_, _> = BASELINE_READ_ONLY_TOOLS
        .iter()
        .map(|tool| ((*tool).to_owned(), ToolDisposition::Allow))
        .collect();
    if hsm_agent_transport::task_aware_compression_enabled() {
        policy.insert("recall_tool_output".to_owned(), ToolDisposition::Allow);
    }
    policy
}

pub(crate) fn resolve_admission_contract(
    evidence: AdmissionGuardrailEvidence<'_>,
) -> Result<EffectiveGuardrailContract, String> {
    let configured_providers: BTreeSet<_> = evidence
        .configured_providers
        .into_iter()
        .map(|provider| provider.trim().to_ascii_lowercase())
        .filter(|provider| !provider.is_empty())
        .collect();
    let provider_concurrency = configured_providers
        .iter()
        .cloned()
        .map(|provider| (provider, 8))
        .collect();
    let mut layers = vec![GuardrailLayer {
        source: GuardrailSourceRef::new(
            "deployment",
            "effective-runtime-composition",
            evidence.runtime_composition_digest,
        ),
        // These are production-safe deployment ceilings over the existing
        // transport and Company OS limits. Later company/task/run layers may
        // only narrow them; an absent policy must never mean effectively
        // unbounded spend, tools, tokens, subagents, or wall time.
        limits: RunBudgetLimits {
            requests: 32,
            provider_attempts: 48,
            tool_calls: 128,
            tokens: 1_000_000,
            wall_time_ms: 1_800_000,
            effort_units: 100,
            subagents: 8,
            recursion_depth: 3,
            spend_cents: 2_500,
        }
        .into(),
        allowed_providers: Some(configured_providers),
        tool_policy: baseline_tool_policy(),
        context: ContextThresholds {
            window_tokens: 272_000,
            compact_at_percent: 90,
            tool_output_tokens: 12_000,
            retained_message_tokens: 64_000,
            min_preserved_recent_turns: 2,
        }
        .into(),
        provider_concurrency,
        require_deferred_tool_discovery: true,
        require_read_receipts: true,
        deny_generated_file_edits: true,
    }];

    if let Some((version, policy)) = evidence.active_runtime_policy {
        layers.push(GuardrailLayer::from_policy_document(
            GuardrailSourceRef::new("runtime_policy", version, canonical_input_digest(policy)),
            policy,
        )?);
    }
    if let (Some(task_id), Some(task_policy)) = (evidence.task_id, evidence.task_policy) {
        layers.push(GuardrailLayer::from_policy_document(
            GuardrailSourceRef::new(
                "task",
                task_id.to_string(),
                canonical_input_digest(task_policy),
            ),
            task_policy,
        )?);
    }
    if let Some(provider) = evidence
        .requested_provider
        .map(str::trim)
        .filter(|provider| !provider.is_empty())
    {
        let provider = provider.to_ascii_lowercase();
        layers.push(GuardrailLayer {
            source: GuardrailSourceRef::new(
                "run_capability",
                "requested-provider-narrowing",
                canonical_input_digest(&serde_json::json!({"provider": provider})),
            ),
            allowed_providers: Some(BTreeSet::from([provider])),
            ..GuardrailLayer::default()
        });
    }
    resolve_effective_guardrails(layers)
}

/// Resolve and seal guardrails for a run created by a server-owned admission
/// path other than the public run endpoint. The persisted run row owns the
/// task identity; a caller-supplied task is only a consistency assertion.
pub(crate) async fn resolve_and_seal_existing_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    expected_task_id: Option<Uuid>,
    requested_provider: Option<&str>,
) -> Result<EffectiveGuardrailContract, sqlx::Error> {
    let run_task_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT task_id FROM agent_runs WHERE company_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| sqlx::Error::Protocol("cannot seal guardrails for an unknown run".into()))?;
    if expected_task_id.is_some() && expected_task_id != run_task_id {
        return Err(sqlx::Error::Protocol(
            "guardrail admission task does not match the persisted run".into(),
        ));
    }

    let active_policy: Option<(String, sqlx::types::Json<Value>)> = sqlx::query_as(
        r#"SELECT version,policy
           FROM runtime_policy_versions
           WHERE company_id=$1 AND is_active=true
           ORDER BY activated_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let task_policy: Option<sqlx::types::Json<Value>> = match run_task_id {
        Some(task_id) => {
            sqlx::query_scalar("SELECT step_policy FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(task_id)
                .fetch_optional(&mut **tx)
                .await?
        }
        None => None,
    };
    let composition = super::runtime_composition::current();
    let mut configured_providers: Vec<String> = composition
        .manifest
        .providers
        .iter()
        .filter_map(|provider| provider.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    if let Some(provider) = requested_provider {
        configured_providers.push(provider.to_owned());
    }
    let contract = resolve_admission_contract(AdmissionGuardrailEvidence {
        runtime_composition_digest: &composition.digest,
        configured_providers,
        active_runtime_policy: active_policy
            .as_ref()
            .map(|(version, policy)| (version.as_str(), &policy.0)),
        task_id: run_task_id,
        task_policy: task_policy.as_ref().map(|policy| &policy.0),
        requested_provider,
    })
    .map_err(sqlx::Error::Protocol)?;
    company_os_core::guardrail_contract::seal_effective_guardrails_tx(
        tx, company_id, run_id, &contract,
    )
    .await?;
    let updated = sqlx::query(
        r#"UPDATE agent_runs
           SET meta=jsonb_set(
                 jsonb_set(COALESCE(meta,'{}'::jsonb),'{effective_guardrail_schema}',to_jsonb($3::text),true),
                 '{effective_guardrail_digest}',to_jsonb($4::text),true)
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(&contract.schema)
    .bind(&contract.digest)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol(
            "sealed guardrail run metadata could not be updated".into(),
        ));
    }
    Ok(contract)
}

/// The sealed contract's typed contribution for an exact tool. Absent entries
/// fail closed; no policy wildcard can grant tool authority.
pub(crate) fn tool_decision_from_contract(
    contract: &EffectiveGuardrailContract,
    tool_name: &str,
) -> hsm_agent_tools::ToolPolicyDecision {
    let disposition = company_os_run_capability::equivalent_world_tool_names(tool_name)
        .iter()
        .filter_map(|name| contract.tool_policy.get(*name))
        .copied()
        .max();
    match disposition {
        Some(ToolDisposition::Allow) => hsm_agent_tools::ToolPolicyDecision::allow(
            "company_os.effective_guardrails",
            "sealed_contract_allows_tool",
            "the admitted effective guardrail contract allows this tool",
        ),
        Some(ToolDisposition::Prompt) => hsm_agent_tools::ToolPolicyDecision::prompt(
            "company_os.effective_guardrails",
            "sealed_contract_prompts_for_tool",
            "the admitted effective guardrail contract requires approval for this tool",
            format!("guardrail:{}:{tool_name}", contract.digest),
        ),
        Some(ToolDisposition::Deny) => hsm_agent_tools::ToolPolicyDecision::deny(
            "company_os.effective_guardrails",
            "sealed_contract_denies_tool",
            "the admitted effective guardrail contract denies this tool",
        ),
        None => hsm_agent_tools::ToolPolicyDecision::deny(
            "company_os.effective_guardrails",
            "sealed_contract_has_no_tool_decision",
            "the admitted effective guardrail contract has no applicable tool decision",
        ),
    }
}

/// The subset of `names` the sealed contract will execute, in input order.
/// A route advertises only these: a tool the model can see but policy refuses
/// produces refusal churn, and a contract `prompt` has no approval issuer on
/// a route that cannot park the call.
pub(crate) fn contract_executable_tools(
    contract: &EffectiveGuardrailContract,
    names: Vec<String>,
) -> Vec<String> {
    names
        .into_iter()
        .filter(|name| tool_decision_from_contract(contract, name).is_executable())
        .collect()
}

/// Translate the admitted thresholds into the existing semantic compaction
/// module. This adapter does not alter the gate or compaction algorithm.
pub(crate) fn context_config_from_contract(
    contract: &EffectiveGuardrailContract,
) -> Result<hsm_agent_context::ContextConfig, String> {
    Ok(hsm_agent_context::ContextConfig {
        context_window_tokens: contract.context.window_tokens,
        compact_at_percent: contract.context.compact_at_percent,
        tool_output_token_limit: usize::try_from(contract.context.tool_output_tokens)
            .map_err(|_| "tool output threshold exceeds this host".to_owned())?,
        retained_message_token_budget: usize::try_from(contract.context.retained_message_tokens)
            .map_err(|_| "retained-message threshold exceeds this host".to_owned())?,
        min_preserved_recent_turns: usize::try_from(contract.context.min_preserved_recent_turns)
            .map_err(|_| "preserved-turn threshold exceeds this host".to_owned())?,
        ..hsm_agent_context::ContextConfig::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn admission_evidence_narrows_deployment_with_company_task_and_run() {
        let contract = resolve_admission_contract(AdmissionGuardrailEvidence {
            runtime_composition_digest: "sha256:composition",
            configured_providers: vec!["openai".into(), "anthropic".into()],
            active_runtime_policy: Some((
                "policy-9",
                &json!({"guardrails": {
                    "limits": {"requests": 10},
                    "allowed_providers": ["anthropic"]
                }}),
            )),
            task_id: Some(uuid::Uuid::nil()),
            task_policy: Some(&json!({"guardrails": {
                "limits": {"tool_calls": 9},
                "tool_policy": {"shell": "deny"}
            }})),
            requested_provider: Some("anthropic"),
        })
        .expect("valid admitted contract");

        assert_eq!(contract.limits.requests, 10);
        assert_eq!(contract.limits.tool_calls, 9);
        assert_eq!(contract.limits.provider_attempts, 48);
        assert_eq!(contract.limits.tokens, 1_000_000);
        assert_eq!(contract.limits.wall_time_ms, 1_800_000);
        assert_eq!(contract.limits.subagents, 8);
        assert_eq!(contract.limits.recursion_depth, 3);
        assert_eq!(contract.limits.spend_cents, 2_500);
        assert_eq!(contract.allowed_providers.len(), 1);
        assert!(contract.allowed_providers.contains("anthropic"));
        assert_eq!(
            contract.tool_policy["shell"],
            company_os_core::guardrail_contract::ToolDisposition::Deny
        );
        assert_eq!(
            contract.tool_policy["read"],
            company_os_core::guardrail_contract::ToolDisposition::Allow
        );
        assert!(!contract.tool_policy.contains_key("*"));
        assert_eq!(contract.sources.len(), 4);
        let context = context_config_from_contract(&contract).unwrap();
        assert_eq!(context.context_window_tokens, 272_000);
        assert_eq!(context.compact_at_percent, 90);
        assert!(matches!(
            observation_projection_policy_from_contract(&contract),
            hsm_agent_transport::ObservationProjectionPolicy::VerifiedEvidenceReceipt {
                max_quote_lines: 8
            }
        ));
    }

    #[test]
    fn world_transport_aliases_preserve_stricter_contract_restrictions() {
        for (canonical, alias, expected) in [
            (
                "deny",
                "allow",
                hsm_agent_tools::ToolPolicyDisposition::Deny,
            ),
            (
                "allow",
                "deny",
                hsm_agent_tools::ToolPolicyDisposition::Deny,
            ),
            (
                "prompt",
                "allow",
                hsm_agent_tools::ToolPolicyDisposition::Prompt,
            ),
            (
                "allow",
                "prompt",
                hsm_agent_tools::ToolPolicyDisposition::Prompt,
            ),
        ] {
            let policy = json!({"guardrails":{"tool_policy":{"company_world_propose":canonical,"company_os_world_propose":alias}}});
            let contract = resolve_admission_contract(AdmissionGuardrailEvidence {
                runtime_composition_digest: "sha256:composition",
                configured_providers: vec!["openai".into()],
                active_runtime_policy: None,
                task_id: Some(Uuid::nil()),
                task_policy: Some(&policy),
                requested_provider: None,
            })
            .unwrap();
            for name in ["company_world_propose", "company_os_world_propose"] {
                assert_eq!(
                    tool_decision_from_contract(&contract, name).disposition,
                    expected,
                    "alias weakened {canonical}/{alias} for {name}"
                );
            }
        }
    }

    #[test]
    fn only_contract_allowed_tools_are_advertised() {
        let contract = resolve_admission_contract(AdmissionGuardrailEvidence {
            runtime_composition_digest: "sha256:composition",
            configured_providers: vec!["openai".into()],
            active_runtime_policy: None,
            task_id: Some(uuid::Uuid::nil()),
            task_policy: Some(&json!({"guardrails": {
                "tool_policy": {"company_create_task": "prompt", "grep": "deny"}
            }})),
            requested_provider: None,
        })
        .expect("valid admitted contract");

        let advertised = contract_executable_tools(
            &contract,
            [
                "read",
                "bash",
                "company_create_task",
                "grep",
                "list_directory",
            ]
            .map(str::to_owned)
            .to_vec(),
        );

        // `bash` has no decision (fails closed), a `prompt` cannot be parked
        // on an advertising route, and a task-layer `deny` narrows the baseline.
        assert_eq!(advertised, vec!["read", "list_directory"]);
    }

    #[test]
    fn a_fresh_company_can_discover_its_baseline_tools() {
        // No runtime policy and no task policy: the contract a new company gets.
        let contract = resolve_admission_contract(AdmissionGuardrailEvidence {
            runtime_composition_digest: "sha256:composition",
            configured_providers: vec!["openrouter".into()],
            active_runtime_policy: None,
            task_id: None,
            task_policy: None,
            requested_provider: None,
        })
        .expect("valid admitted contract");
        assert!(
            contract.require_deferred_tool_discovery,
            "deferred discovery is the default disclosure mode"
        );
        assert_eq!(
            tool_decision_from_contract(&contract, hsm_agent_tools::tool_search::TOOL_SEARCH_NAME)
                .disposition,
            hsm_agent_tools::ToolPolicyDisposition::Allow,
            "deferred discovery exposes only tool_search, so refusing it hides every tool"
        );
    }

    #[test]
    fn a_task_can_still_deny_tool_search() {
        let contract = resolve_admission_contract(AdmissionGuardrailEvidence {
            runtime_composition_digest: "sha256:composition",
            configured_providers: vec!["openrouter".into()],
            active_runtime_policy: None,
            task_id: Some(uuid::Uuid::nil()),
            task_policy: Some(&json!({"guardrails": {"tool_policy": {"tool_search": "deny"}}})),
            requested_provider: None,
        })
        .expect("valid admitted contract");
        assert_eq!(
            tool_decision_from_contract(&contract, hsm_agent_tools::tool_search::TOOL_SEARCH_NAME)
                .disposition,
            hsm_agent_tools::ToolPolicyDisposition::Deny,
            "a narrower layer's deny wins over the baseline allow"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn non_http_run_admission_seals_the_same_effective_contract(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('guardrail-non-http','Guardrail Non HTTP') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,display_number,step_policy)
               VALUES($1,'Guarded task',1,$2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(sqlx::types::Json(json!({
            "guardrails": {"limits": {"tool_calls": 3}}
        })))
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,meta) VALUES($1,$2,'running','hsm_auto','{}') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        let contract =
            resolve_and_seal_existing_run_tx(&mut tx, company_id, run_id, Some(task_id), None)
                .await
                .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(contract.limits.tool_calls, 3);
        let stored = company_os_core::guardrail_contract::load_effective_guardrails(
            &pool, company_id, run_id,
        )
        .await
        .unwrap()
        .expect("sealed contract");
        assert_eq!(stored.digest, contract.digest);
        let meta_digest: String = sqlx::query_scalar(
            "SELECT meta->>'effective_guardrail_digest' FROM agent_runs WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(meta_digest, contract.digest);
    }
}
