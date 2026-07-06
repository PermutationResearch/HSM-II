//! Tool Registry - manages all available tools

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::time::{sleep, Duration, Instant};
use tracing::{debug, info, warn};

use super::bundle::ToolBundle;
use super::harness_gate::HarnessPolicyGate;
use super::tool_permissions::ToolPermissionContext;
use super::{Tool, ToolCall, ToolCallResult, ToolOutput};

/// Registry of all available tools
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
    /// Tool execution timeout
    timeout: Duration,
    /// Track tool usage statistics
    stats: HashMap<String, ToolStats>,
    /// Unified policy gate (allowlist + long-horizon lead/subagent rules).
    gate: HarnessPolicyGate,
    /// Default harness envelope when [`ToolCall::harness_run`] is unset (e.g. personal agent thread).
    harness_context: Option<crate::harness::HarnessRunEnvelope>,
    /// When set, firewall denials append `tool_denied` rows here
    audit_trail: Option<crate::personal::task_trail::TaskTrail>,
    /// Named bundles (metadata; tools must already be registered).
    bundles: HashMap<String, ToolBundle>,
    /// SEB execution broker for certificate-bound authority.
    seb: crate::harness::seb::ExecutionBroker,
    /// Current task state for context-aware sandbox decisions (LedgerAgent).
    task_state: Option<crate::harness::ledger::TaskState>,
    /// Current certificate ID for this execution session.
    active_certificate: Option<String>,
    /// Runtime canary detector for live tool-call regressions.
    canary: crate::harness::canary_detection::CanaryDetector,
}

#[derive(Clone, Debug, Default)]
pub struct ToolStats {
    pub calls: u64,
    pub successes: u64,
    pub failures: u64,
    pub avg_duration_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeToolEffect {
    ReadOnly,
    FileModification,
    NetworkRequest,
    CodeExecution,
    DatabaseMutation,
    Notification,
    UnclassifiedMutation,
}

struct RuntimeResearchPreflight {
    effect: RuntimeToolEffect,
    requires_checkpoint: bool,
    metadata: Value,
}

impl RuntimeToolEffect {
    fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::FileModification => "file_modification",
            Self::NetworkRequest => "network_request",
            Self::CodeExecution => "code_execution",
            Self::DatabaseMutation => "database_mutation",
            Self::Notification => "notification",
            Self::UnclassifiedMutation => "unclassified_mutation",
        }
    }

    fn deontic_action(self) -> &'static str {
        self.as_str()
    }

    fn to_program_effect(self) -> crate::harness::tool_program::EffectType {
        match self {
            Self::ReadOnly | Self::UnclassifiedMutation => {
                crate::harness::tool_program::EffectType::ReadOnly
            }
            Self::FileModification => crate::harness::tool_program::EffectType::FileModification,
            Self::NetworkRequest => crate::harness::tool_program::EffectType::NetworkRequest,
            Self::CodeExecution => crate::harness::tool_program::EffectType::CodeExecution,
            Self::DatabaseMutation => crate::harness::tool_program::EffectType::DatabaseMutation,
            Self::Notification => crate::harness::tool_program::EffectType::Notification,
        }
    }

    fn is_mutating(self) -> bool {
        matches!(
            self,
            Self::FileModification
                | Self::CodeExecution
                | Self::DatabaseMutation
                | Self::UnclassifiedMutation
        )
    }
}

fn classify_runtime_tool_effect(tool_name: &str, params: &Value) -> RuntimeToolEffect {
    let name = tool_name.to_ascii_lowercase();
    match name.as_str() {
        "read" | "read_file" | "file_view" | "file_info" | "list_directory" | "ls" | "grep"
        | "find" | "search_files" | "git_status" | "git_log" | "git_diff" | "calculator"
        | "json_parse" | "json_validate" | "text_split" | "text_join" | "text_case"
        | "text_truncate" | "word_count" | "regex_extract" | "template" | "hash" | "uuid"
        | "datetime" | "system_info" | "disk_usage" | "process_list" => RuntimeToolEffect::ReadOnly,
        "write" | "write_file" | "edit" | "edit_file" | "archive_create" | "archive_extract"
        | "git_add" | "git_commit" | "git_checkout" | "git_merge" | "git_reset" | "git_stash" => {
            RuntimeToolEffect::FileModification
        }
        "bash" | "exec" | "rlm_process" | "dap_bridge_request" | "lsp_bridge_request" => {
            RuntimeToolEffect::CodeExecution
        }
        "http"
        | "fetch"
        | "curl"
        | "http_request"
        | "webhook_send"
        | "web_search"
        | "firecrawl_scrape"
        | "company_integration_discover"
        | "browser_use_run"
        | "browser_navigate"
        | "browser_click"
        | "browser_type"
        | "browser_screenshot"
        | "browser_get_text"
        | "browser_wait"
        | "browser_close" => RuntimeToolEffect::NetworkRequest,
        "company_memory_add"
        | "company_memory_search"
        | "company_task_create"
        | "company_task_update"
        | "company_scenario_run"
        | "memory_checkpoint_action" => RuntimeToolEffect::DatabaseMutation,
        name if name.contains("notify") || name.contains("email") => {
            RuntimeToolEffect::Notification
        }
        _ => {
            let looks_like_write = name.contains("write")
                || name.contains("edit")
                || name.contains("delete")
                || (params.get("path").is_some() && params.get("content").is_some());
            if looks_like_write {
                RuntimeToolEffect::UnclassifiedMutation
            } else {
                RuntimeToolEffect::ReadOnly
            }
        }
    }
}

fn build_deontic_engine() -> crate::harness::deontic_policies::DeonticEngine {
    use crate::harness::deontic_policies::{
        ConflictResolution, DeonticEngine, DeonticOperator, DeonticRule,
    };
    use crate::harness::executable_memory::RuleSource;

    let mut engine = DeonticEngine::new(ConflictResolution::Strictest);
    for (id, action) in [
        ("permit_read", "read_only"),
        ("permit_file", "file_modification"),
        ("permit_network", "network_request"),
        ("permit_code", "code_execution"),
        ("permit_database", "database_mutation"),
        ("permit_notification", "notification"),
    ] {
        engine.register_policy(DeonticRule {
            id: id.into(),
            name: format!("Permit {action}"),
            operator: DeonticOperator::Permit,
            subject: "tool_registry".into(),
            action: action.into(),
            conditions: vec![],
            priority: 10,
            active: true,
            source: RuleSource::SystemGenerated,
        });
    }
    engine.register_policy(DeonticRule {
        id: "deny_unclassified_mutation".into(),
        name: "Deny unclassified mutation".into(),
        operator: DeonticOperator::Prohibit,
        subject: "tool_registry".into(),
        action: "unclassified_mutation".into(),
        conditions: vec![],
        priority: 100,
        active: true,
        source: RuleSource::SystemGenerated,
    });
    engine
}

fn build_runtime_memory_rules(
    tool_name: &str,
    effect: RuntimeToolEffect,
) -> Vec<crate::harness::executable_memory::RuleFiring> {
    use crate::harness::executable_memory::{
        Action, ActionType, Condition, Matcher, MemoryRule, MemoryRuleEngine, RuleSource,
    };

    fn add_fact(key: &str, value: &str) -> Action {
        Action {
            action_type: ActionType::AddFact,
            params: [
                ("key".to_string(), key.to_string()),
                ("value".to_string(), value.to_string()),
            ]
            .into_iter()
            .collect(),
        }
    }

    let mut engine = MemoryRuleEngine::new();
    engine.set_fact("tool.name", tool_name);
    engine.set_fact("tool.effect", effect.as_str());
    engine.set_fact(
        "tool.mutating",
        if effect.is_mutating() {
            "true"
        } else {
            "false"
        },
    );

    engine.register_rule(MemoryRule {
        id: "runtime_requires_checkpoint".into(),
        name: "Runtime mutating tools require checkpoint".into(),
        description: "Any mutating live tool call must write an execution-state capsule.".into(),
        conditions: vec![Condition {
            fact_key: "tool.mutating".into(),
            matcher: Matcher::Equals("true".into()),
            context: Some("live_tool_registry".into()),
        }],
        actions: vec![add_fact("requires_checkpoint", "true")],
        priority: 20,
        active: true,
        source: RuleSource::SystemGenerated,
        last_fired_ms: None,
        fire_count: 0,
    });

    engine.register_rule(MemoryRule {
        id: "runtime_denies_unclassified_mutation".into(),
        name: "Runtime denies unclassified mutation".into(),
        description: "Unknown write-like tools must be classified before execution.".into(),
        conditions: vec![Condition {
            fact_key: "tool.effect".into(),
            matcher: Matcher::Equals("unclassified_mutation".into()),
            context: Some("live_tool_registry".into()),
        }],
        actions: vec![add_fact("deny", "true")],
        priority: 100,
        active: true,
        source: RuleSource::SystemGenerated,
        last_fired_ms: None,
        fire_count: 0,
    });

    engine.evaluate()
}

async fn execute_tool_program_preflight(
    tool_name: &str,
    effect: RuntimeToolEffect,
) -> crate::harness::tool_program::ProgramResult {
    use crate::harness::tool_program::{ProgramExecutor, ProgramStep, StepResult, ToolProgram};

    let program = ToolProgram {
        id: format!("tool:{tool_name}"),
        name: format!("Live tool call: {tool_name}"),
        steps: vec![ProgramStep {
            id: "live_call".into(),
            tool: tool_name.into(),
            args: HashMap::new(),
            effect: effect.to_program_effect(),
            conditions: vec![],
            max_retries: 0,
            timeout_secs: 30,
        }],
        inputs: vec![],
        output_schema: None,
    };
    ProgramExecutor::new()
        .execute(&program, &HashMap::new(), |step, _state| StepResult {
            step_id: step.id.clone(),
            success: true,
            output: "runtime preflight accepted".into(),
            effect: step.effect.clone(),
            rollback_available: !matches!(
                step.effect,
                crate::harness::tool_program::EffectType::CodeExecution
            ),
        })
        .await
}

fn verify_runtime_purity(effect: RuntimeToolEffect, target: Option<&str>) -> Result<(), String> {
    use crate::harness::purity::{
        execute_through_purity, observe_only, unsandboxed, workspace_sandboxed,
    };

    match effect {
        RuntimeToolEffect::ReadOnly => {
            let mut ctx = observe_only();
            execute_through_purity(&mut ctx, "read", target).map_err(|e| e.to_string())
        }
        RuntimeToolEffect::FileModification | RuntimeToolEffect::DatabaseMutation => {
            let mut ctx = workspace_sandboxed();
            execute_through_purity(&mut ctx, "write", target).map_err(|e| e.to_string())
        }
        RuntimeToolEffect::NetworkRequest
        | RuntimeToolEffect::CodeExecution
        | RuntimeToolEffect::Notification => {
            let mut ctx = unsandboxed();
            execute_through_purity(&mut ctx, effect.as_str(), target).map_err(|e| e.to_string())
        }
        RuntimeToolEffect::UnclassifiedMutation => {
            Err("unclassified mutation has no purity context".into())
        }
    }
}

fn enforce_runtime_permissions(
    effect: RuntimeToolEffect,
    permissions: &crate::harness::permissions::PermissionSet,
    params: &Value,
) -> Result<(), String> {
    use crate::harness::permissions::AccessLevel;

    match effect {
        RuntimeToolEffect::ReadOnly | RuntimeToolEffect::Notification => {
            if permissions.has_permission("filesystem", &AccessLevel::Read)
                || permissions.has_permission("network", &AccessLevel::Read)
            {
                Ok(())
            } else {
                Err("TinyContainer denied read/notification capability".into())
            }
        }
        RuntimeToolEffect::FileModification | RuntimeToolEffect::DatabaseMutation => {
            if !permissions.has_permission("filesystem", &AccessLevel::Write)
                && !permissions.has_permission("database", &AccessLevel::Write)
            {
                return Err("TinyContainer denied write/database capability".into());
            }
            if let Some(content) = params.get("content").and_then(|v| v.as_str()) {
                if content.len() > permissions.max_write_bytes {
                    return Err(format!(
                        "TinyContainer denied write larger than {} bytes",
                        permissions.max_write_bytes
                    ));
                }
            }
            Ok(())
        }
        RuntimeToolEffect::NetworkRequest => {
            if permissions.has_permission("network", &AccessLevel::Read) {
                Ok(())
            } else {
                Err("TinyContainer denied network capability".into())
            }
        }
        RuntimeToolEffect::CodeExecution => {
            if permissions.has_permission("subprocess", &AccessLevel::Execute) {
                Ok(())
            } else {
                Err("TinyContainer denied subprocess capability".into())
            }
        }
        RuntimeToolEffect::UnclassifiedMutation => {
            Err("TinyContainer denied unclassified mutating tool".into())
        }
    }
}

fn apple_container_sandbox_policy(
    tool_name: &str,
    effect: RuntimeToolEffect,
    low_reputation: bool,
) -> Option<String> {
    let provider_is_apple_container = std::env::var("HSM_SANDBOX_PROVIDER")
        .map(|v| v.trim().eq_ignore_ascii_case("apple_container"))
        .unwrap_or(false);
    if !provider_is_apple_container || tool_name == "company_sandbox_exec" {
        return None;
    }

    let risky_effect = matches!(
        effect,
        RuntimeToolEffect::CodeExecution
            | RuntimeToolEffect::UnclassifiedMutation
            | RuntimeToolEffect::FileModification
            | RuntimeToolEffect::DatabaseMutation
    );
    if risky_effect || low_reputation {
        Some(format!(
            "Tool `{tool_name}` requires Apple Container sandbox; rerun through company_sandbox_exec because HSM_SANDBOX_PROVIDER=apple_container{}",
            if low_reputation {
                " and reputation-api returned low_reputation"
            } else {
                ""
            }
        ))
    } else {
        None
    }
}

fn merge_runtime_metadata(output: &mut ToolOutput, runtime_metadata: Value) {
    match output.metadata.take() {
        Some(Value::Object(mut obj)) => {
            obj.insert("runtime_research_layers".into(), runtime_metadata);
            output.metadata = Some(Value::Object(obj));
        }
        Some(existing) => {
            output.metadata = Some(json!({
                "tool_metadata": existing,
                "runtime_research_layers": runtime_metadata,
            }));
        }
        None => {
            output.metadata = Some(json!({
                "runtime_research_layers": runtime_metadata,
            }));
        }
    }
}

impl ToolRegistry {
    /// Create a new empty registry
    pub fn new() -> Self {
        Self::new_with_permissions(ToolPermissionContext::from_env())
    }

    pub fn new_with_permissions(permissions: ToolPermissionContext) -> Self {
        let hmac_secret = std::env::var("HSM_HMAC_SECRET")
            .unwrap_or_else(|_| "default-hmac-secret-change-me".to_string())
            .into_bytes();
        Self {
            tools: HashMap::new(),
            timeout: Duration::from_secs(60),
            stats: HashMap::new(),
            gate: HarnessPolicyGate::new(permissions),
            harness_context: None,
            audit_trail: None,
            bundles: HashMap::new(),
            seb: crate::harness::seb::ExecutionBroker::new(hmac_secret),
            task_state: None,
            active_certificate: None,
            canary: crate::harness::canary_detection::CanaryDetector::new(),
        }
    }

    /// Share the same [`TaskTrail`] as [`crate::personal::EnhancedPersonalAgent`] for unified JSONL audit.
    pub fn set_audit_trail(&mut self, trail: Option<crate::personal::task_trail::TaskTrail>) {
        self.audit_trail = trail;
    }

    /// Initialize task state for context-aware sandbox decisions (LedgerAgent).
    pub fn init_task_state(&mut self, task_id: &str, agent_id: u64, max_mutations: u32) {
        self.task_state = Some(crate::harness::ledger::TaskState::new(
            task_id.to_string(),
            agent_id,
            max_mutations,
        ));
    }

    /// Issue a certificate for the current task (SEB).
    pub async fn issue_certificate(
        &mut self,
        agent_id: u64,
        task_key: &str,
        scope: crate::harness::seb::CertificateScope,
    ) -> anyhow::Result<String> {
        let cert = self
            .seb
            .issue_certificate(crate::harness::seb::CertificateRequest {
                agent_id,
                task_key: task_key.to_string(),
                requested_scope: scope,
                justification: "task execution".into(),
            })
            .await?;
        let id = cert.id.clone();
        self.active_certificate = Some(id.clone());
        Ok(id)
    }

    /// Get context-aware sandbox decision from task state (LedgerAgent).
    pub fn sandbox_decision(&self) -> crate::harness::ledger::ContextAwareDecision {
        match &self.task_state {
            Some(state) => crate::harness::ledger::context_aware_sandbox_decision(state),
            None => crate::harness::ledger::ContextAwareDecision {
                sandbox_level: crate::harness::ledger::SandboxRecommendation::FullAccess,
                risk_score: 0.0,
                reasons: vec!["no task state initialized".into()],
                state_summary: crate::harness::ledger::TaskStateSummary {
                    task_id: String::new(),
                    agent_id: 0,
                    fact_count: 0,
                    active_constraints: 0,
                    conditions_met: 0,
                    mutation_count: 0,
                    max_mutations: 0,
                    tools_used_count: 0,
                    files_modified_count: 0,
                    age_secs: 0,
                },
            },
        }
    }

    /// Get dynamic permission set for a specific tool call (TinyContainer).
    pub fn permissions_for_tool(
        &self,
        tool_name: &str,
    ) -> crate::harness::permissions::PermissionSet {
        crate::harness::permissions::PermissionSet::for_tool(
            tool_name,
            &crate::harness::permissions::ToolCallContext::default(),
        )
    }

    /// Get the SEB audit log.
    pub async fn seb_audit_log(&self) -> Vec<crate::harness::seb::AuditEvent> {
        self.seb.get_audit_log().await
    }

    async fn runtime_research_preflight(
        &self,
        call: &ToolCall,
    ) -> Result<RuntimeResearchPreflight, String> {
        let effect = classify_runtime_tool_effect(&call.name, &call.parameters);
        let permissions = self.permissions_for_tool(&call.name);
        enforce_runtime_permissions(effect, &permissions, &call.parameters)
            .map_err(|e| format!("runtime policy denied by {e}"))?;

        let deontic = build_deontic_engine().evaluate("tool_registry", effect.deontic_action());
        if !deontic.permitted {
            return Err(format!(
                "runtime policy denied by Deontic Policies: {}",
                deontic.reason
            ));
        }

        let target = call.parameters.get("path").and_then(|v| v.as_str());
        verify_runtime_purity(effect, target)
            .map_err(|e| format!("runtime policy denied by Certified Purity: {e}"))?;

        let program = execute_tool_program_preflight(&call.name, effect).await;
        if !program.success {
            return Err(format!(
                "runtime policy denied by ToolPro: {:?}",
                program.step_results
            ));
        }

        let firings = build_runtime_memory_rules(&call.name, effect);
        let requires_checkpoint = firings
            .iter()
            .flat_map(|f| f.actions_taken.iter())
            .any(|a| a.contains("requires_checkpoint"));

        let role = if effect.is_mutating() {
            crate::harness::adaptive_context::WorkerRole::Implementer
        } else {
            crate::harness::adaptive_context::WorkerRole::Reviewer
        };
        let adaptive = crate::harness::adaptive_context::filter_context_for_role(
            "verify live tool policy\nimplement writes only after checkpoint\ncheck expected tool effect",
            &role,
            &call.name,
            vec![],
        );
        let role_name = match role {
            crate::harness::adaptive_context::WorkerRole::Planner => "Planner",
            crate::harness::adaptive_context::WorkerRole::Implementer => "Implementer",
            crate::harness::adaptive_context::WorkerRole::Reviewer => "Reviewer",
        };

        Ok(RuntimeResearchPreflight {
            effect,
            requires_checkpoint,
            metadata: json!({
                "effect": effect.as_str(),
                "tiny_container": {
                    "checked": true,
                    "max_write_bytes": permissions.max_write_bytes,
                    "max_execution_secs": permissions.max_execution_secs,
                },
                "deontic": {
                    "permitted": deontic.permitted,
                    "active_rules": deontic.active_rules,
                    "reason": deontic.reason,
                },
                "tool_program": {
                    "program_id": program.program_id,
                    "total_effect": format!("{:?}", program.total_effect),
                    "rollback_available": program.rollback_available,
                },
                "executable_memory": {
                    "firings": firings.iter().map(|f| f.rule_id.clone()).collect::<Vec<_>>(),
                    "requires_checkpoint": requires_checkpoint,
                },
                "purity": {
                    "checked": true,
                },
                "adaptive_context": {
                    "role": role_name,
                    "constraints": adaptive.constraints,
                    "filtered_out": adaptive.filtered_out,
                }
            }),
        })
    }

    pub fn permissions(&self) -> &ToolPermissionContext {
        &self.gate.tool_permissions
    }

    pub fn set_permissions(&mut self, permissions: ToolPermissionContext) {
        self.gate.tool_permissions = permissions;
    }

    pub fn harness_gate(&self) -> &HarnessPolicyGate {
        &self.gate
    }

    /// Per-thread default for [`HarnessRunEnvelope`] (merged with per-call [`ToolCall::harness_run`]).
    pub fn set_harness_context(&mut self, ctx: Option<crate::harness::HarnessRunEnvelope>) {
        self.harness_context = ctx;
    }

    pub fn harness_context(&self) -> Option<&crate::harness::HarnessRunEnvelope> {
        self.harness_context.as_ref()
    }

    /// Register a versioned bundle after verifying every named tool exists.
    pub fn register_bundle(&mut self, bundle: ToolBundle) -> Result<(), String> {
        for n in &bundle.tool_names {
            if !self.tools.contains_key(n) {
                return Err(format!(
                    "bundle `{}` references unknown tool `{n}`",
                    bundle.id
                ));
            }
        }
        self.bundles.insert(bundle.id.clone(), bundle);
        Ok(())
    }

    pub fn get_bundle(&self, id: &str) -> Option<&ToolBundle> {
        self.bundles.get(id)
    }

    pub fn list_bundle_ids(&self) -> Vec<&str> {
        let mut v: Vec<_> = self.bundles.keys().map(|s| s.as_str()).collect();
        v.sort();
        v
    }

    /// Create registry with default HSM-II tools
    pub fn with_default_tools() -> Self {
        let mut registry = Self::new();

        // Register default tools
        registry.register(Arc::new(super::web_search::WebSearchTool::new()));
        registry.register(Arc::new(super::file_tools::ReadTool::new()));
        registry.register(Arc::new(super::file_tools::WriteTool::new()));
        registry.register(Arc::new(super::file_tools::EditTool::new()));
        registry.register(Arc::new(super::shell_tools::BashTool::new()));
        registry.register(Arc::new(
            super::apple_container_tool::AppleContainerSandboxExecTool::new(),
        ));
        registry.register(Arc::new(super::shell_tools::GrepTool::new()));
        registry.register(Arc::new(super::shell_tools::FindTool::new()));

        info!("Registered {} default tools", registry.tools.len());
        registry
    }

    /// Register a tool
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        let name = tool.name().to_string();
        debug!("Registering tool: {}", name);
        self.tools.insert(name.clone(), tool);
        self.stats.entry(name).or_default();
    }

    /// Get a tool by name
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// Check if a tool exists
    pub fn has(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    /// List all available tools
    pub fn list_tools(&self) -> Vec<(&str, &str)> {
        self.tools
            .values()
            .map(|t| (t.name(), t.description()))
            .collect()
    }

    /// Get tool schemas for LLM function calling
    pub fn get_schemas(&self) -> Vec<Value> {
        self.tools
            .values()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.name(),
                        "description": t.description(),
                        "parameters": t.parameters_schema()
                    }
                })
            })
            .collect()
    }

    /// Execute a single tool call (no timeout - let tools complete)
    pub async fn execute(&mut self, call: ToolCall) -> ToolCallResult {
        let start = Instant::now();
        let timestamp = chrono::Utc::now();
        crate::runtime_control::mark_tool_activity(&call.name, &call.call_id, "start");
        crate::runtime_control::publish_completion(
            crate::runtime_control::CompletionEvent::tool_start_with_input(
                &call.name,
                &call.call_id,
                call.parameters.clone(),
                format!(
                    "tool started args={}",
                    crate::harness::redact_secrets(
                        &serde_json::to_string(&call.parameters).unwrap_or_else(|_| "{}".into())
                    )
                ),
            ),
        );

        let env_merged: Option<crate::harness::HarnessRunEnvelope> = call
            .harness_run
            .clone()
            .or_else(|| self.harness_context.clone());
        let envelope = env_merged.as_ref();
        let harness_correlation_id = envelope
            .and_then(|e| e.run.correlation_id.clone())
            .unwrap_or_default();
        let span = crate::harness::tool_execution_span(&call.name, envelope);
        let _span_guard = span.enter();

        if let Err(reason) = self.gate.check_tool(&call.name, envelope) {
            crate::harness::record_policy_result(&span, false, Some(&reason));
            warn!(target: "hsm_tool_firewall", tool = %call.name, %reason, "blocked");
            if let Some(ref trail) = self.audit_trail {
                if let Err(e) = trail.append_tool_denied(&call.name, &reason).await {
                    warn!("task trail append tool_denied failed: {}", e);
                }
            }
            crate::runtime_control::publish_completion(
                crate::runtime_control::CompletionEvent::tool_error(
                    &call.name,
                    &call.call_id,
                    format!("blocked by policy: {reason}"),
                ),
            );
            crate::runtime_control::mark_runtime_idle();
            return ToolCallResult {
                call,
                output: ToolOutput::error(format!("Tool blocked by policy: {reason}")),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }
        crate::harness::record_policy_result(&span, true, None);

        if should_enforce_strict_flow(&call) {
            if let Some(reason) = strict_flow_violation(&call) {
                crate::runtime_control::publish_completion(
                    crate::runtime_control::CompletionEvent::tool_error(
                        &call.name,
                        &call.call_id,
                        format!("blocked by strict flow: {reason}"),
                    ),
                );
                crate::runtime_control::mark_runtime_idle();
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(reason),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        }

        let runtime_preflight = match self.runtime_research_preflight(&call).await {
            Ok(preflight) => preflight,
            Err(reason) => {
                crate::runtime_control::publish_completion(
                    crate::runtime_control::CompletionEvent::tool_error(
                        &call.name,
                        &call.call_id,
                        reason.clone(),
                    ),
                );
                crate::runtime_control::mark_runtime_idle();
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(reason),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        };

        let reputation_gate = if crate::company_os::reputation::reputation_tool_gate_enabled() {
            let query = crate::harness::redact_secrets(&format!(
                "tool:{} params:{}",
                call.name, call.parameters
            ));
            Some(crate::company_os::reputation::query_reputation(&query).await)
        } else {
            None
        };

        let low_reputation = reputation_gate
            .as_ref()
            .map(|obs| obs.low_reputation)
            .unwrap_or(false);
        if let Some(reason) =
            apple_container_sandbox_policy(&call.name, runtime_preflight.effect, low_reputation)
        {
            crate::runtime_control::publish_completion(
                crate::runtime_control::CompletionEvent::tool_error(
                    &call.name,
                    &call.call_id,
                    reason.clone(),
                ),
            );
            crate::runtime_control::mark_runtime_idle();
            return ToolCallResult {
                call,
                output: ToolOutput::error(reason).with_metadata(json!({
                    "sandbox_provider": "apple_container",
                    "required_tool": "company_sandbox_exec",
                    "low_reputation": low_reputation,
                })),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }

        {
            let list_str = std::env::var("HSM_TOOL_APPROVAL_LIST").unwrap_or_default();
            let set: HashSet<String> = list_str
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let approval_required_by_reputation = low_reputation;
            if (!set.is_empty() && set.contains(&call.name)) || approval_required_by_reputation {
                let appr = crate::harness::ApprovalService::from_env();
                let key = format!(
                    "{}:{}",
                    call.name,
                    call.idempotency_key.as_deref().unwrap_or(&call.call_id)
                );
                let reputation_summary = reputation_gate
                    .as_ref()
                    .filter(|obs| obs.low_reputation)
                    .map(|obs| {
                        format!(
                            " reputation_gate=low score={} verdict={}",
                            obs.score
                                .map(|s| format!("{s:.2}"))
                                .unwrap_or_else(|| "unknown".to_string()),
                            obs.verdict.as_deref().unwrap_or("unknown")
                        )
                    })
                    .unwrap_or_default();
                let summary = crate::harness::redact_secrets(&format!(
                    "tool={} params={}{}",
                    call.name, call.parameters, reputation_summary
                ));
                let approval_wait_ms =
                    env_ms("HSM_TOOL_APPROVAL_WAIT_MS", 120_000, 0, 30 * 60 * 1000);
                let approval_poll_ms = env_ms("HSM_TOOL_APPROVAL_POLL_MS", 1_500, 200, 30_000);
                let paused_execution_id = uuid::Uuid::new_v4().to_string();
                let mut first_pause_emitted = false;
                let wait_deadline = Instant::now() + Duration::from_millis(approval_wait_ms);

                loop {
                    match appr.evaluate_or_queue(&key, &summary) {
                        Ok(crate::harness::ApprovalOutcome::Allow) => {
                            if first_pause_emitted {
                                crate::runtime_control::mark_tool_activity(
                                    &call.name,
                                    &call.call_id,
                                    "resumed_approval",
                                );
                                crate::runtime_control::publish_completion(
                                    crate::runtime_control::CompletionEvent::tool_start(
                                        &call.name,
                                        &call.call_id,
                                        format!(
                                            "resumed_approval execution_id={} approval_key={}",
                                            paused_execution_id, key
                                        ),
                                    ),
                                );
                            }
                            break;
                        }
                        Ok(crate::harness::ApprovalOutcome::Deny) => {
                            crate::runtime_control::publish_completion(
                                crate::runtime_control::CompletionEvent::tool_error(
                                    &call.name,
                                    &call.call_id,
                                    format!(
                                        "denied_approval execution_id={} approval_key={}",
                                        paused_execution_id, key
                                    ),
                                ),
                            );
                            crate::runtime_control::mark_runtime_idle();
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(
                                    "Tool denied by approval store".to_string(),
                                ),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                        Err(e) => {
                            let err = e.to_string();
                            if !first_pause_emitted {
                                first_pause_emitted = true;
                                crate::runtime_control::mark_tool_activity(
                                    &call.name,
                                    &call.call_id,
                                    "paused_approval",
                                );
                                crate::runtime_control::publish_completion(
                                    crate::runtime_control::CompletionEvent::tool_error(
                                        &call.name,
                                        &call.call_id,
                                        format!(
                                            "paused_approval execution_id={} approval_key={} message={}",
                                            paused_execution_id,
                                            key,
                                            crate::harness::redact_secrets(&err)
                                        ),
                                    ),
                                );
                            }
                            if approval_wait_ms == 0 || Instant::now() >= wait_deadline {
                                crate::runtime_control::mark_runtime_idle();
                                return ToolCallResult {
                                    call,
                                    output: ToolOutput::error(format!(
                                        "approval pending (execution_id={} approval_key={}): {}",
                                        paused_execution_id, key, err
                                    )),
                                    duration_ms: start.elapsed().as_millis() as u64,
                                    timestamp,
                                };
                            }
                            sleep(Duration::from_millis(approval_poll_ms)).await;
                        }
                    }
                }
            }
        }

        // ── SEB: Certificate verification ──
        if let Some(ref cert_id) = self.active_certificate.clone() {
            if let Err(e) = self
                .seb
                .verify(
                    cert_id,
                    &call.name,
                    call.parameters.get("path").and_then(|v| v.as_str()),
                )
                .await
            {
                warn!(target: "hsm_seb", tool = %call.name, "certificate verification failed: {}", e);
                crate::runtime_control::mark_runtime_idle();
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(format!("SEB denied: {e}")),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        }

        // ── Ledger: Record tool usage in task state ──
        if let Some(ref mut state) = self.task_state {
            state.record_tool_usage(
                &call.name,
                call.parameters.get("path").and_then(|v| v.as_str()),
                true,
            );
            // Record file modifications for write/edit tools
            if matches!(
                runtime_preflight.effect,
                RuntimeToolEffect::FileModification
            ) {
                if let Some(path) = call.parameters.get("path").and_then(|v| v.as_str()) {
                    state.record_file_modification(path);
                }
            }
        }

        // ── Checkpoint: save state before mutating tools ──
        let is_mutating =
            runtime_preflight.requires_checkpoint || runtime_preflight.effect.is_mutating();
        if is_mutating {
            if let Ok(dir) = std::env::var("HSM_HARNESS_CHECKPOINT_DIR") {
                let d = dir.trim().to_string();
                if !d.is_empty() {
                    let checkpoint = crate::harness::tool_checkpoint::ExecutionCheckpoint {
                        id: uuid::Uuid::new_v4().to_string(),
                        timestamp_ms: crate::harness::seb::now_millis(),
                        agent_id: self.task_state.as_ref().map(|s| s.agent_id.to_string()),
                        task_key: self.task_state.as_ref().map(|s| s.task_id.clone()),
                        sandbox_mode: "workspace".into(),
                        modified_files: self
                            .task_state
                            .as_ref()
                            .map(|s| s.files_modified.clone())
                            .unwrap_or_default(),
                        tool_calls: vec![serde_json::json!({
                            "tool": call.name,
                            "params": call.parameters,
                        })],
                        state: serde_json::Value::Null,
                    };
                    if let Err(e) =
                        crate::harness::tool_checkpoint::save_execution_checkpoint(&d, &checkpoint)
                            .await
                    {
                        warn!(target: "hsm.checkpoint", "save failed: {}", e);
                    }
                }
            }
        }

        let mut output = if let Some(tool) = self.tools.get(&call.name) {
            debug!(
                "Executing tool: {} with params: {:?}",
                call.name, call.parameters
            );

            let max_retry = std::env::var("HSM_TOOL_RETRY_MAX")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0)
                .min(8);
            let backoff_ms = std::env::var("HSM_TOOL_RETRY_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(400)
                .min(30_000);

            let exec_params = super::company_os_tools::prepare_company_tool_params(
                &call.name,
                call.parameters.clone(),
            );
            let mut result = tool.execute(exec_params.clone()).await;
            let mut retries = 0u32;
            while !result.success && retries < max_retry && transient_tool_failure(&result) {
                retries += 1;
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                result = tool.execute(exec_params.clone()).await;
            }

            self.update_stats(&call.name, result.success, start.elapsed());

            if let Ok(dir) = std::env::var("HSM_HARNESS_TOOL_CHECKPOINT_DIR") {
                let d = dir.trim();
                if !d.is_empty() {
                    let params_txt = crate::harness::redact_secrets(
                        &serde_json::to_string(&call.parameters).unwrap_or_else(|_| "{}".into()),
                    );
                    let row = serde_json::json!({
                        "ts": timestamp.to_rfc3339(),
                        "tool": call.name,
                        "call_id": call.call_id,
                        "idempotency_key": call.idempotency_key,
                        "correlation_id": harness_correlation_id,
                        "success": result.success,
                        "params_redacted": params_txt,
                        "error": result.error.as_ref().map(|e| crate::harness::redact_secrets(e)),
                    });
                    if let Err(e) = crate::harness::append_tool_checkpoint(d, &row).await {
                        warn!(target: "hsm.tool.checkpoint", "append failed: {}", e);
                    }
                }
            }

            result
        } else {
            warn!("Tool not found: {}", call.name);
            ToolOutput::error(format!("Tool '{}' not found", call.name))
        };

        let canary_regression =
            self.canary
                .record_and_check(crate::harness::canary_detection::EvalRun {
                    run_id: call.call_id.clone(),
                    timestamp_ms: crate::harness::seb::now_millis(),
                    task_id: call.name.clone(),
                    score: if output.success { 1.0 } else { 0.0 },
                    details: if output.success {
                        "tool call succeeded".into()
                    } else {
                        output
                            .error
                            .clone()
                            .unwrap_or_else(|| "tool call failed".into())
                    },
                    metadata: [
                        (
                            "effect".to_string(),
                            runtime_preflight.effect.as_str().to_string(),
                        ),
                        ("checkpoint_required".to_string(), is_mutating.to_string()),
                    ]
                    .into_iter()
                    .collect(),
                });
        let mut runtime_metadata = runtime_preflight.metadata;
        if let Some(obj) = runtime_metadata.as_object_mut() {
            obj.insert(
                "canary".into(),
                json!({
                    "recorded": true,
                    "regression": canary_regression.as_ref().map(|r| {
                        json!({
                            "task_id": r.task_id,
                            "expected_score": r.expected_score,
                            "actual_score": r.actual_score,
                            "severity": format!("{:?}", r.severity),
                        })
                    }),
                }),
            );
        }
        merge_runtime_metadata(&mut output, runtime_metadata);

        // ── SEB: Record mutation if tool succeeded and was a mutating action ──
        if output.success && runtime_preflight.effect.is_mutating() {
            if let Some(ref cert_id) = self.active_certificate.clone() {
                if let Err(e) = self.seb.record_mutation(cert_id).await {
                    warn!(target: "hsm_seb", "failed to record mutation: {}", e);
                }
            }
            if let Some(ref mut state) = self.task_state {
                state.record_mutation();
            }
        }

        // ── Checkpoint: restore on failure for mutating tools ──
        if !output.success && is_mutating {
            if let Ok(dir) = std::env::var("HSM_HARNESS_CHECKPOINT_DIR") {
                let d = dir.trim().to_string();
                if !d.is_empty() {
                    match crate::harness::tool_checkpoint::load_latest_checkpoint(&d).await {
                        Ok(Some(checkpoint)) => {
                            info!(target: "hsm.checkpoint", checkpoint_id = %checkpoint.id, task_key = ?checkpoint.task_key, "restored from checkpoint after failed tool '{}'", call.name);
                            // Update task state from checkpoint
                            if let Some(ref mut state) = self.task_state {
                                for file in &checkpoint.modified_files {
                                    state.record_file_modification(file);
                                }
                            }
                        }
                        Ok(None) => {
                            debug!(target: "hsm.checkpoint", "no checkpoint available for restore");
                        }
                        Err(e) => {
                            warn!(target: "hsm.checkpoint", "load checkpoint failed: {}", e);
                        }
                    }
                }
            }
        }

        if !output.success {
            if let Some(err_txt) = output.error.as_deref() {
                if looks_like_auth_pause(err_txt) {
                    let execution_id = uuid::Uuid::new_v4().to_string();
                    crate::runtime_control::mark_tool_activity(
                        &call.name,
                        &call.call_id,
                        "paused_auth",
                    );
                    crate::runtime_control::publish_completion(
                        crate::runtime_control::CompletionEvent::tool_error(
                            &call.name,
                            &call.call_id,
                            format!(
                                "paused_auth execution_id={} message={}",
                                execution_id,
                                crate::harness::redact_secrets(err_txt)
                            ),
                        ),
                    );
                }
            }
        }

        crate::runtime_control::mark_tool_activity(&call.name, &call.call_id, "finish");
        let output_len = output.result.len();
        let (telemetry_success, telemetry_message) = output.completion_telemetry();
        crate::runtime_control::publish_completion(
            crate::runtime_control::CompletionEvent::tool_completion_with_output(
                &call.name,
                &call.call_id,
                telemetry_success,
                telemetry_message,
                output_len,
            ),
        );
        crate::runtime_control::mark_runtime_idle();

        ToolCallResult {
            call,
            output,
            duration_ms: start.elapsed().as_millis() as u64,
            timestamp,
        }
    }

    /// Policy preflight for batch children (gate + strict flow); does not execute.
    fn preflight_tool_call(&self, call: &ToolCall) -> Option<String> {
        if super::batch_tools::BATCH_NESTING_DENY
            .iter()
            .any(|d| *d == call.name)
        {
            return Some(format!(
                "tool '{}' cannot run inside execute_tools_batch",
                call.name
            ));
        }

        let envelope = call
            .harness_run
            .clone()
            .or_else(|| self.harness_context.clone());
        if let Err(reason) = self.gate.check_tool(&call.name, envelope.as_ref()) {
            return Some(format!("blocked by policy: {reason}"));
        }
        if should_enforce_strict_flow(call) {
            if let Some(reason) = strict_flow_violation(call) {
                return Some(reason);
            }
        }
        if !self.tools.contains_key(&call.name) {
            return Some(format!("tool '{}' not found", call.name));
        }
        None
    }

    /// Pi-codemode-style batch: parse params and run many tools in one round-trip.
    pub async fn execute_tools_batch_from_params(&mut self, params: Value) -> ToolOutput {
        use super::batch_tools::EXECUTE_TOOLS_BATCH;

        let calls = match params.get("calls").and_then(|v| v.as_array()) {
            Some(c) if !c.is_empty() => c.clone(),
            Some(_) => {
                return ToolOutput::error(format!("{EXECUTE_TOOLS_BATCH}: calls array is empty"));
            }
            None => {
                return ToolOutput::error(format!("{EXECUTE_TOOLS_BATCH}: calls is required"));
            }
        };

        if calls.len() > 20 {
            return ToolOutput::error(format!("{EXECUTE_TOOLS_BATCH}: max 20 calls per batch"));
        }
        if calls.len() < 2 {
            return ToolOutput::error(format!(
                "{EXECUTE_TOOLS_BATCH}: minimum 2 calls (use a single tool call otherwise)"
            ));
        }

        let sequential = params
            .get("mode")
            .and_then(|v| v.as_str())
            .map(|s| s == "sequential")
            .unwrap_or(false);

        struct Resolved {
            id: String,
            call: ToolCall,
            tool: Arc<dyn Tool>,
        }

        let mut resolved: Vec<Resolved> = Vec::with_capacity(calls.len());
        for (i, entry) in calls.iter().enumerate() {
            let tool_name = match entry
                .get("tool")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(n) => n.to_string(),
                None => {
                    return ToolOutput::error(format!(
                        "{EXECUTE_TOOLS_BATCH}: calls[{i}] missing tool name"
                    ));
                }
            };
            let call_params = entry.get("params").cloned().unwrap_or_else(|| json!({}));
            let call_id = uuid::Uuid::new_v4().to_string();
            let call = ToolCall {
                name: tool_name.clone(),
                parameters: call_params,
                call_id: call_id.clone(),
                harness_run: self.harness_context.clone(),
                idempotency_key: None,
            };
            if let Some(reason) = self.preflight_tool_call(&call) {
                return ToolOutput::error(format!(
                    "{EXECUTE_TOOLS_BATCH}: calls[{i}] ({tool_name}): {reason}"
                ));
            }
            let tool = self
                .tools
                .get(&tool_name)
                .expect("preflight ensures exists")
                .clone();
            let id = entry
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{tool_name}[{i}]"));
            resolved.push(Resolved { id, call, tool });
        }

        let results: Vec<Value> = if sequential {
            let mut out = Vec::with_capacity(resolved.len());
            for r in resolved {
                let full = self.execute(r.call).await;
                let ok = full.output.success;
                out.push(json!({
                    "id": r.id,
                    "tool": full.call.name,
                    "ok": ok,
                    "result": if ok {
                        full.output.result
                    } else {
                        full.output.error.unwrap_or_default()
                    },
                    "duration_ms": full.duration_ms,
                }));
                if !ok {
                    break;
                }
            }
            out
        } else {
            let futs: Vec<_> = resolved
                .iter()
                .map(|r| {
                    let id = r.id.clone();
                    let tool = r.tool.clone();
                    let call = r.call.clone();
                    async move {
                        let start = Instant::now();
                        crate::runtime_control::mark_tool_activity(
                            &call.name,
                            &call.call_id,
                            "start",
                        );
                        crate::runtime_control::publish_completion(
                            crate::runtime_control::CompletionEvent::tool_start_with_input(
                                &call.name,
                                &call.call_id,
                                call.parameters.clone(),
                                "execute_tools_batch child".to_string(),
                            ),
                        );

                        let max_retry = std::env::var("HSM_TOOL_RETRY_MAX")
                            .ok()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0)
                            .min(8);
                        let backoff_ms = std::env::var("HSM_TOOL_RETRY_MS")
                            .ok()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(400)
                            .min(30_000);

                        let exec_params = super::company_os_tools::prepare_company_tool_params(
                            &call.name,
                            call.parameters.clone(),
                        );
                        let mut output = tool.execute(exec_params.clone()).await;
                        let mut retries = 0u32;
                        while !output.success
                            && retries < max_retry
                            && transient_tool_failure(&output)
                        {
                            retries += 1;
                            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                            output = tool.execute(exec_params.clone()).await;
                        }

                        let duration_ms = start.elapsed().as_millis() as u64;
                        crate::runtime_control::mark_tool_activity(
                            &call.name,
                            &call.call_id,
                            "finish",
                        );
                        crate::runtime_control::publish_completion(
                            crate::runtime_control::CompletionEvent::tool_completion_with_output(
                                &call.name,
                                &call.call_id,
                                output.success,
                                if output.success {
                                    "batch child completed".to_string()
                                } else {
                                    output
                                        .error
                                        .clone()
                                        .unwrap_or_else(|| "batch child failed".to_string())
                                },
                                output.result.len(),
                            ),
                        );
                        (id, call, output, duration_ms)
                    }
                })
                .collect();
            let outputs = futures::future::join_all(futs).await;
            let mut out = Vec::with_capacity(outputs.len());
            for (id, call, output, duration_ms) in outputs {
                self.update_stats(
                    &call.name,
                    output.success,
                    Duration::from_millis(duration_ms),
                );
                let ok = output.success;
                out.push(json!({
                    "id": id,
                    "tool": call.name,
                    "ok": ok,
                    "result": if ok {
                        output.result
                    } else {
                        output.error.unwrap_or_default()
                    },
                    "duration_ms": duration_ms,
                }));
            }
            out
        };

        let body = serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".into());
        ToolOutput::success(body).with_metadata(json!({
            "call_count": calls.len(),
            "mode": if sequential { "sequential" } else { "parallel" },
            "batch_tool": EXECUTE_TOOLS_BATCH,
        }))
    }

    /// Execute multiple tool calls in sequence (full policy path per call).
    pub async fn execute_all(&mut self, calls: Vec<ToolCall>) -> Vec<ToolCallResult> {
        let mut results = Vec::new();
        for call in calls {
            results.push(self.execute(call).await);
        }
        results
    }

    /// Get statistics for all tools
    pub fn get_stats(&self) -> &HashMap<String, ToolStats> {
        &self.stats
    }

    /// Update tool statistics
    fn update_stats(&mut self, name: &str, success: bool, duration: Duration) {
        if let Some(stats) = self.stats.get_mut(name) {
            stats.calls += 1;
            if success {
                stats.successes += 1;
            } else {
                stats.failures += 1;
            }
            // Update rolling average
            let duration_ms = duration.as_millis() as f64;
            stats.avg_duration_ms = (stats.avg_duration_ms * (stats.calls - 1) as f64
                + duration_ms)
                / stats.calls as f64;
        }
    }

    /// Set execution timeout
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }
}

fn transient_tool_failure(output: &ToolOutput) -> bool {
    let e = output.error.as_deref().unwrap_or("").to_ascii_lowercase();
    e.contains("timeout")
        || e.contains("timed out")
        || e.contains("429")
        || e.contains("rate limit")
        || e.contains("temporar")
}

fn env_ms(name: &str, default_ms: u64, min_ms: u64, max_ms: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(|v| v.clamp(min_ms, max_ms))
        .unwrap_or(default_ms.clamp(min_ms, max_ms))
}

fn boolish_env(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

fn should_enforce_strict_flow(call: &ToolCall) -> bool {
    if boolish_env("HSM_TOOL_STRICT_DISCOVER_DESCRIBE_CALL") {
        return true;
    }
    call.parameters
        .get("_strict_tool_flow")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn strict_flow_violation(call: &ToolCall) -> Option<String> {
    let flow = match call
        .parameters
        .get("flow")
        .or_else(|| call.parameters.get("_flow"))
    {
        Some(v) => v,
        None => {
            return Some(format!(
                "strict flow required discover->describe->call for `{}` (missing flow metadata)",
                call.name
            ))
        }
    };
    let discovered = flow
        .get("discovered_tool_keys")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .any(|k| k.trim().eq_ignore_ascii_case(&call.name))
        })
        .unwrap_or(false);
    let described = flow
        .get("described_tool_key")
        .and_then(|v| v.as_str())
        .map(|k| k.trim().eq_ignore_ascii_case(&call.name))
        .unwrap_or(false);
    if discovered && described {
        None
    } else {
        Some(format!(
            "strict flow required discover->describe->call for `{}`",
            call.name
        ))
    }
}

fn looks_like_auth_pause(error: &str) -> bool {
    let s = error.to_ascii_lowercase();
    [
        "api key",
        "missing key",
        "missing token",
        "unauthorized",
        "forbidden",
        "invalid token",
        "credentials",
        "auth required",
        "authentication",
        "401",
        "403",
    ]
    .iter()
    .any(|needle| s.contains(needle))
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::with_default_tools()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tool_permissions::ToolPermissionContext;
    use super::*;
    use serde_json::json;

    struct TestTool;

    #[async_trait::async_trait]
    impl Tool for TestTool {
        fn name(&self) -> &str {
            "test_tool"
        }

        fn description(&self) -> &str {
            "A test tool"
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "input": {"type": "string"}
                },
                "required": ["input"]
            })
        }

        async fn execute(&self, params: Value) -> ToolOutput {
            let input = params.get("input").and_then(|v| v.as_str()).unwrap_or("");
            ToolOutput::success(format!("Processed: {}", input))
        }
    }

    struct UnsafeWriteTool;

    #[async_trait::async_trait]
    impl Tool for UnsafeWriteTool {
        fn name(&self) -> &str {
            "unsafe_write"
        }

        fn description(&self) -> &str {
            "A deliberately unclassified mutating test tool"
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["path", "content"]
            })
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            ToolOutput::success("unsafe write executed")
        }
    }

    #[tokio::test]
    async fn runtime_research_layers_block_unclassified_mutation() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(UnsafeWriteTool));

        let result = registry
            .execute(ToolCall {
                name: "unsafe_write".to_string(),
                parameters: json!({"path": "target/unsafe.txt", "content": "nope"}),
                call_id: "runtime_research_block".to_string(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success);
        let error = result.output.error.unwrap_or_default();
        assert!(error.contains("runtime policy"), "{error}");
        assert!(error.contains("TinyContainer"), "{error}");
    }

    #[tokio::test]
    async fn runtime_research_layers_attach_metadata_to_successful_tool_call() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));

        let result = registry
            .execute(ToolCall {
                name: "test_tool".to_string(),
                parameters: json!({"input": "hello"}),
                call_id: "runtime_research_meta".to_string(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(result.output.success, "{:?}", result.output.error);
        let meta = result.output.metadata.expect("runtime metadata");
        let layers = meta
            .get("runtime_research_layers")
            .expect("runtime_research_layers metadata");
        assert_eq!(layers["tool_program"]["program_id"], "tool:test_tool");
        assert_eq!(layers["deontic"]["permitted"], true);
        assert_eq!(layers["adaptive_context"]["role"], "Reviewer");
        assert_eq!(layers["canary"]["recorded"], true);
    }

    #[tokio::test]
    async fn test_registry() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));

        assert!(registry.has("test_tool"));
        assert!(!registry.has("nonexistent"));

        let call = ToolCall {
            name: "test_tool".to_string(),
            parameters: json!({"input": "hello"}),
            call_id: "1".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        assert!(result.output.success);
        assert!(result.output.result.contains("hello"));
    }

    #[tokio::test]
    async fn test_tool_firewall_blocks_prefix() {
        let mut registry =
            ToolRegistry::new_with_permissions(ToolPermissionContext::with_blocked_prefixes([
                "bash",
            ]));
        registry.register(Arc::new(crate::tools::BashTool::new()));

        let call = ToolCall {
            name: "bash".to_string(),
            parameters: json!({"command": "echo hi"}),
            call_id: "1".to_string(),
            harness_run: None,
            idempotency_key: None,
        };
        let result = registry.execute(call).await;
        assert!(!result.output.success);
        assert!(
            result
                .output
                .error
                .as_deref()
                .unwrap_or("")
                .contains("blocked"),
            "{:?}",
            result.output.error
        );
    }

    #[tokio::test]
    async fn test_register_all_tools() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        // Should have 60+ tools registered
        let tools = registry.list_tools();
        assert!(tools.len() >= 40, "Expected 40+ tools, got {}", tools.len());

        // Core tools must exist (note: file tools are "read"/"write"/"edit", enhanced versions are "read_file")
        assert!(registry.has("read"), "read missing");
        assert!(registry.has("write"), "write missing");
        assert!(registry.has("read_file"), "read_file (enhanced) missing");
        assert!(registry.has("bash"), "bash missing");
        assert!(registry.has("grep"), "grep missing");
        assert!(registry.has("web_search"), "web_search missing");
        assert!(registry.has("firecrawl_scrape"), "firecrawl_scrape missing");
        assert!(registry.has("browser_navigate"), "browser_navigate missing");
        assert!(registry.has("browser_wait"), "browser_wait missing");
        assert!(registry.has("browser_use_run"), "browser_use_run missing");
        assert!(registry.has("git_status"), "git_status missing");
        assert!(
            registry.has("company_retrieval_program_run"),
            "company_retrieval_program_run missing"
        );
        assert!(
            registry.has("company_snapshot_session_run"),
            "company_snapshot_session_run missing"
        );
        assert!(
            registry.has("company_workspace_session_run"),
            "company_workspace_session_run missing"
        );
        assert!(
            registry.has("company_dynamic_workflow_run"),
            "company_dynamic_workflow_run missing"
        );
        assert!(
            registry.has("company_browser_snapshot_capture"),
            "company_browser_snapshot_capture missing"
        );
        assert!(registry.has("calculator"), "calculator missing");
        assert!(registry.has("system_info"), "system_info missing");
        assert!(
            registry.has(super::super::EXECUTE_TOOLS_BATCH),
            "execute_tools_batch missing"
        );
        assert!(
            registry.has("finalize_response"),
            "finalize_response missing"
        );
        assert!(
            registry.has("company_persona_sidecar_status"),
            "company_persona_sidecar_status missing"
        );
        assert!(
            registry.has("company_uri_resolve"),
            "company_uri_resolve missing"
        );
        assert!(
            registry.has("lsp_bridge_request"),
            "lsp_bridge_request missing"
        );
        assert!(
            registry.has("dap_bridge_request"),
            "dap_bridge_request missing"
        );
        assert!(
            registry.has("worktree_swarm_plan"),
            "worktree_swarm_plan missing"
        );
        assert!(
            registry.has("edit_preview_create"),
            "edit_preview_create missing"
        );
        assert!(
            registry.has("edit_resolve_apply"),
            "edit_resolve_apply missing"
        );
        assert!(
            registry.has("memory_checkpoint_action"),
            "memory_checkpoint_action missing"
        );
        let schemas = serde_json::to_string(&registry.get_schemas()).unwrap();
        assert!(schemas.contains("expected_sha256"));
        assert!(schemas.contains("stale edit anchor") || schemas.contains("hash-anchored"));
        assert!(schemas
            .contains("preview_only_until_edit_resolve_apply_receives_matching_expected_sha256"));
    }

    #[tokio::test]
    async fn test_finalize_response_tool_accepts_message_and_answer_alias() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        let result = registry
            .execute(ToolCall {
                name: "finalize_response".to_string(),
                parameters: json!({"message": "done from message"}),
                call_id: "test_finalize_message".to_string(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        assert!(result.output.success, "{:?}", result.output.error);
        assert_eq!(result.output.result, "done from message");
        assert_eq!(
            result
                .output
                .metadata
                .as_ref()
                .and_then(|m| m.get("finalized"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );

        let alias = registry
            .execute(ToolCall {
                name: "finalize_response".to_string(),
                parameters: json!({"answer": "done from answer"}),
                call_id: "test_finalize_answer".to_string(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        assert!(alias.output.success, "{:?}", alias.output.error);
        assert_eq!(alias.output.result, "done from answer");
    }

    #[tokio::test]
    async fn test_execute_tools_batch_parallel() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"id": "a", "tool": "test_tool", "params": {"input": "one"}},
                    {"id": "b", "tool": "test_tool", "params": {"input": "two"}},
                ]
            }))
            .await;
        assert!(out.success, "{:?}", out.error);
        assert!(out.result.contains("one"));
        assert!(out.result.contains("two"));
        let meta = out.metadata.unwrap();
        assert_eq!(meta.get("call_count").and_then(|v| v.as_u64()), Some(2));
    }

    #[tokio::test]
    async fn test_execute_tools_batch_rejects_nested_meta() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));
        registry.register(Arc::new(super::super::ExecuteToolsBatchTool::new()));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"tool": "test_tool", "params": {"input": "x"}},
                    {"tool": "execute_tools_batch", "params": {"calls": []}},
                ]
            }))
            .await;
        assert!(!out.success);
        assert!(out
            .error
            .as_deref()
            .unwrap_or("")
            .contains("cannot run inside execute_tools_batch"));
    }

    #[tokio::test]
    async fn test_execute_tools_batch_requires_two_calls() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [{"tool": "test_tool", "params": {"input": "solo"}}]
            }))
            .await;
        assert!(!out.success);
        assert!(out
            .error
            .as_deref()
            .unwrap_or("")
            .contains("minimum 2 calls"));
    }

    #[tokio::test]
    async fn test_real_tool_execution_read_file() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        // Execute read_file on Cargo.toml (should exist)
        let call = ToolCall {
            name: "read_file".to_string(),
            parameters: json!({"path": "Cargo.toml"}),
            call_id: "test_read".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        assert!(
            result.output.success,
            "read_file failed: {:?}",
            result.output.error
        );
        assert!(
            !result.output.result.is_empty(),
            "read_file returned empty result"
        );
        assert!(
            result.output.result.contains("[package]"),
            "Cargo.toml should contain [package]"
        );
    }

    #[tokio::test]
    async fn test_real_tool_execution_calculator() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        let call = ToolCall {
            name: "calculator".to_string(),
            parameters: json!({"expression": "2 + 2"}),
            call_id: "test_calc".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        assert!(
            result.output.success,
            "calculator failed: {:?}",
            result.output.error
        );
        assert!(
            result.output.result.contains("4"),
            "2+2 should equal 4, got: {}",
            result.output.result
        );
    }

    #[tokio::test]
    async fn test_real_tool_execution_system_info() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        let call = ToolCall {
            name: "system_info".to_string(),
            parameters: json!({}),
            call_id: "test_sysinfo".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        assert!(
            result.output.success,
            "system_info failed: {:?}",
            result.output.error
        );
        assert!(
            !result.output.result.is_empty(),
            "system_info returned empty result"
        );
    }

    #[tokio::test]
    async fn test_real_tool_execution_grep() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        let call = ToolCall {
            name: "grep".to_string(),
            parameters: json!({"pattern": "fn main", "path": "src/"}),
            call_id: "test_grep".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        assert!(
            result.output.success,
            "grep failed: {:?}",
            result.output.error
        );
        // Should find at least one fn main in src/
        assert!(
            !result.output.result.is_empty(),
            "grep for 'fn main' in src/ returned empty"
        );
    }

    #[tokio::test]
    async fn test_real_tool_execution_list_directory() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        let call = ToolCall {
            name: "list_directory".to_string(),
            parameters: json!({"path": "src/"}),
            call_id: "test_ls".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        assert!(
            result.output.success,
            "list_directory failed: {:?}",
            result.output.error
        );
        assert!(
            !result.output.result.is_empty(),
            "list_directory returned empty"
        );
    }

    #[tokio::test]
    async fn test_real_tool_execution_git_status() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut registry);

        let call = ToolCall {
            name: "git_status".to_string(),
            parameters: json!({}),
            call_id: "test_git".to_string(),
            harness_run: None,
            idempotency_key: None,
        };

        let result = registry.execute(call).await;
        // git_status should succeed if we're in a git repo
        assert!(
            result.output.success,
            "git_status failed: {:?}",
            result.output.error
        );
    }
}
