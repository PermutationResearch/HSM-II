//! Tool Registry - manages all available tools

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use tokio::time::{sleep, Duration, Instant};
use tracing::{debug, info, warn};

use company_os_core::credential_boundary::CredentialBoundaryConfig;
use company_os_core::deployment_profile::CompanyOsDeploymentProfile;
use hsm_agent_tools::{ToolPolicyDecision, ToolPolicyDisposition};

use super::bundle::ToolBundle;
use super::harness_gate::HarnessPolicyGate;
use super::tool_permissions::ToolPermissionContext;
use super::{Tool, ToolCall, ToolCallResult, ToolOutput};

static ACTIVE_REGISTRY_CALLS: AtomicUsize = AtomicUsize::new(0);
static ENV_MUTATION_EXECUTION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Registry of all available tools
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
    /// Immutable model-facing deployment profile. `None` means invalid configuration and denies
    /// discovery and execution rather than silently restoring Operational authority.
    model_tool_profile: Option<CompanyOsDeploymentProfile>,
    /// Immutable credential boundary snapshot. Invalid enabled configuration
    /// denies model discovery and execution rather than falling back.
    credential_boundary: Option<CredentialBoundaryConfig>,
    /// Present only in the dedicated authenticated operator diagnostic registry.
    /// This registry never escapes to model-facing tool discovery or dispatch.
    operator_workspace_baseline: Option<crate::harness::macos_workspace_baseline::BaselineScope>,
    operator_macos_runtime: Option<(
        crate::harness::macos_workspace_baseline::BaselineScope,
        uuid::Uuid,
        uuid::Uuid,
    )>,
    workspace_runtime_selection: crate::company_os::macos_runtime::RuntimeSelection,
    /// Tool execution timeout
    timeout: Duration,
    /// Borrowable usage snapshot retained for API compatibility.
    stats: HashMap<String, ToolStats>,
    /// Unified policy gate (allowlist + long-horizon lead/subagent rules).
    gate: HarnessPolicyGate,
    /// Default harness envelope when [`ToolCall::harness_run`] is unset (e.g. personal agent thread).
    harness_context: Option<crate::harness::HarnessRunEnvelope>,
    /// When set, firewall denials append `tool_denied` rows here
    audit_trail: Option<crate::personal::task_trail::TaskTrail>,
    /// When enabled, mutating Company OS tools require a boundary-verified
    /// principal carrying the tool's delegated scope.  Legacy/internal
    /// registries leave this off for compatibility; authenticated HTTP turns
    /// enable it from the company policy snapshot.
    principal_scope_enforcement: bool,
    /// Optional governed store for oversized model-visible tool results. This
    /// is configured only by an already-admitted Company OS worker; ordinary
    /// personal/interactive registries leave it unset.
    spill_store: Option<Arc<dyn hsm_agent_transport::SpillStore>>,
    spill_session_id: Option<String>,
    spill_preview_bytes: usize,
    /// Named bundles (metadata; tools must already be registered).
    bundles: HashMap<String, ToolBundle>,
    /// Mutable authority and observability state shared by canonical batch children.
    shared: Arc<SharedToolRegistryState>,
    /// Per-registry config overrides keep environment-sensitive tests isolated.
    #[cfg(test)]
    test_config: HashMap<&'static str, String>,
}

struct SharedToolRegistryState {
    registry_scope_id: String,
    stats: Mutex<HashMap<String, ToolStats>>,
    seb: crate::harness::seb::ExecutionBroker,
    task_state: Mutex<Option<crate::harness::ledger::TaskState>>,
    active_certificate: RwLock<Option<String>>,
    canary: Mutex<crate::harness::canary_detection::CanaryDetector>,
    checkpoint_log: tokio::sync::Mutex<()>,
    mutation_execution: tokio::sync::Mutex<()>,
    /// Company OS-only authority for encrypted tool-cycle records. A configured
    /// run refuses an unbound tool call rather than silently falling back to
    /// lossy runtime-control telemetry.
    private_tool_cycle_run:
        Mutex<Option<crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope>>,
    private_tool_cycle_calls:
        Mutex<HashMap<String, crate::company_os::tool_cycle_journal::ToolCycleJournalCallScope>>,
    private_provider_recovery_transport:
        Mutex<Arc<dyn crate::company_os::provider_recovery::ProviderRecoveryTransport>>,
    approval_waiters: AtomicUsize,
}

impl SharedToolRegistryState {
    fn new(hmac_secret: Vec<u8>) -> Self {
        Self {
            registry_scope_id: uuid::Uuid::new_v4().to_string(),
            stats: Mutex::new(HashMap::new()),
            seb: crate::harness::seb::ExecutionBroker::new(hmac_secret),
            task_state: Mutex::new(None),
            active_certificate: RwLock::new(None),
            canary: Mutex::new(crate::harness::canary_detection::CanaryDetector::new()),
            checkpoint_log: tokio::sync::Mutex::new(()),
            mutation_execution: tokio::sync::Mutex::new(()),
            private_tool_cycle_run: Mutex::new(None),
            private_tool_cycle_calls: Mutex::new(HashMap::new()),
            private_provider_recovery_transport: Mutex::new(Arc::new(
                crate::company_os::provider_recovery::ReconcileOnlyProviderRecoveryTransport,
            )),
            approval_waiters: AtomicUsize::new(0),
        }
    }
}

struct RuntimeActivityLease;

struct ApprovalWaitLease {
    shared: Arc<SharedToolRegistryState>,
}

impl ApprovalWaitLease {
    fn acquire(shared: Arc<SharedToolRegistryState>) -> Self {
        shared.approval_waiters.fetch_add(1, Ordering::SeqCst);
        Self { shared }
    }
}

impl Drop for ApprovalWaitLease {
    fn drop(&mut self) {
        self.shared.approval_waiters.fetch_sub(1, Ordering::SeqCst);
    }
}

impl RuntimeActivityLease {
    fn acquire() -> Self {
        ACTIVE_REGISTRY_CALLS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for RuntimeActivityLease {
    fn drop(&mut self) {
        let previous = ACTIVE_REGISTRY_CALLS.fetch_sub(1, Ordering::SeqCst);
        if previous <= 1 {
            crate::runtime_control::mark_runtime_idle();
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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
    ExternalMutation,
    CodeExecution,
    DatabaseMutation,
    Notification,
    UnclassifiedMutation,
}

struct RuntimeResearchPreflight {
    effect: RuntimeToolEffect,
    requires_network_scope: bool,
    requires_checkpoint: bool,
    approval_policy: String,
    descriptor_hash: String,
    metadata: Value,
}

struct MutationEvidenceDirs {
    checkpoint: String,
    receipt: String,
}

impl RuntimeToolEffect {
    fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::FileModification => "file_modification",
            Self::NetworkRequest => "network_request",
            Self::ExternalMutation => "external_mutation",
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
            Self::ExternalMutation => crate::harness::tool_program::EffectType::NetworkRequest,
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
                | Self::ExternalMutation
                | Self::Notification
                | Self::UnclassifiedMutation
        )
    }
}

#[cfg(test)]
fn classify_runtime_tool_effect(tool_name: &str, params: &Value) -> RuntimeToolEffect {
    let annotations = super::ToolAnnotations::for_tool(tool_name, params);
    runtime_tool_effect_from_annotation(annotations.effect.as_deref())
}

fn runtime_tool_effect_from_annotation(effect: Option<&str>) -> RuntimeToolEffect {
    match effect {
        Some("read_only") => RuntimeToolEffect::ReadOnly,
        Some("file_modification") => RuntimeToolEffect::FileModification,
        Some("network_request") => RuntimeToolEffect::NetworkRequest,
        Some("external_mutation") => RuntimeToolEffect::ExternalMutation,
        Some("code_execution") => RuntimeToolEffect::CodeExecution,
        Some("database_mutation") => RuntimeToolEffect::DatabaseMutation,
        Some("notification") => RuntimeToolEffect::Notification,
        _ => RuntimeToolEffect::UnclassifiedMutation,
    }
}

/// Return the Company OS governance scope required for a mutating tool.
///
/// This intentionally stays a closed, reviewable mapping at the registry
/// boundary. Read-only tools do not require a delegated scope; unknown
/// mutating `company_*` tools fall back to the coarse tools scope until they
/// receive an explicit classification.
const PRINCIPAL_SCOPE_TOOLS: &str = "company_os:tools";

fn required_principal_scope_for_tool(tool_name: &str, params: &Value) -> Option<&'static str> {
    let effect = runtime_tool_effect_from_annotation(
        super::ToolAnnotations::for_tool(tool_name, params)
            .effect
            .as_deref(),
    );
    if !effect.is_mutating() {
        return None;
    }

    let name = tool_name.to_ascii_lowercase();
    let tasks = matches!(
        name.as_str(),
        "company_create_task"
            | "company_delegate_subagent"
            | "company_update_task"
            | "company_task_requires_human"
            | "ask_user_question"
            | "company_papercut"
            | "company_run_feedback_append"
            | "company_promote_feedback_to_task"
            | "company_agent_mail_send"
            | "company_agent_mail_ack"
            | "agent_channel"
    );
    if tasks {
        return Some("company_os:tasks");
    }

    // `todo_write` is the ergonomic name for the goal-graph materializer;
    // retain that canonical tool's umbrella Company OS scope rather than
    // silently treating it as an unscoped local todo list.
    if name == "todo_write" {
        return Some(PRINCIPAL_SCOPE_TOOLS);
    }

    let memory = matches!(
        name.as_str(),
        "company_memory_append"
            | "company_memory_consolidate"
            | "company_memory_ingest_file"
            | "company_memory_ingest_web"
    );
    if memory {
        return Some("company_os:memory");
    }

    if name == "company_scenario_run" {
        return Some("company_os:scenario");
    }

    if matches!(name.as_str(), "company_integration_import") {
        return Some("company_os:connectors");
    }

    if matches!(
        name.as_str(),
        "company_validation_claim"
            | "company_validation_heartbeat"
            | "company_validation_complete"
            | "company_validation_fail"
    ) {
        return Some("company_os:validation");
    }

    // The tools scope is the explicit coarse grant for catalog calls, batch
    // dispatch, and future Company OS mutations that have not yet acquired a
    // narrower category. It is never applied to read-only tools.
    name.starts_with("company_")
        .then_some(PRINCIPAL_SCOPE_TOOLS)
}

/// Return the narrow scopes needed by every child of the native company batch
/// tool. The batch tool invokes its children directly (rather than re-entering
/// this registry), so the outer dispatch must inspect the child list before
/// allowing any side effect to begin. Malformed/empty batches retain the
/// explicit coarse tools grant and are left to the tool's normal validator for
/// the detailed shape error.
fn batch_child_principal_scopes(params: &Value) -> Vec<&'static str> {
    let Some(calls) = params.get("calls").and_then(Value::as_array) else {
        return vec![PRINCIPAL_SCOPE_TOOLS];
    };
    if calls.is_empty() {
        return vec![PRINCIPAL_SCOPE_TOOLS];
    }

    let empty_params = Value::Object(Default::default());
    let mut scopes = Vec::new();
    for child in calls {
        let Some(tool_name) = child
            .get("tool")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            scopes.push(PRINCIPAL_SCOPE_TOOLS);
            continue;
        };
        let child_params = child.get("params").unwrap_or(&empty_params);
        if let Some(scope) = required_principal_scope_for_tool(tool_name, child_params) {
            scopes.push(scope);
        }
    }
    if scopes.is_empty() {
        scopes.push(PRINCIPAL_SCOPE_TOOLS);
    }
    scopes.sort_unstable();
    scopes.dedup();
    scopes
}

/// Return a dispatch denial for a verified principal that lacks the exact
/// scope needed by a mutating Company OS tool. `company_os:tools` remains an
/// explicit umbrella grant; otherwise a batch requires every narrower scope
/// represented by its children.
fn principal_scope_denial(
    tool_name: &str,
    params: &Value,
    principal: Option<&crate::harness::PrincipalRef>,
) -> Option<String> {
    let normalized = tool_name.to_ascii_lowercase();
    if normalized == "company_tools_batch" {
        let required = batch_child_principal_scopes(params);
        let missing = match principal {
            None => required.clone(),
            Some(principal)
                if principal
                    .scopes
                    .iter()
                    .any(|scope| scope == PRINCIPAL_SCOPE_TOOLS) =>
            {
                return None;
            }
            Some(principal) => required
                .iter()
                .copied()
                .filter(|scope| !principal.scopes.iter().any(|owned| owned == scope))
                .collect(),
        };
        if missing.is_empty() {
            return None;
        }
        let required_text = required.join(", ");
        let missing_text = missing.join(", ");
        return Some(match principal {
            None => format!(
                "principal scope denied: tool `{tool_name}` requires child scope(s) `{required_text}` or the explicit `{PRINCIPAL_SCOPE_TOOLS}` umbrella, but no verified principal was attached"
            ),
            Some(principal) => format!(
                "principal scope denied: principal `{}` lacks batch child scope(s) `{missing_text}` for tool `{tool_name}` (required `{required_text}` or the explicit `{PRINCIPAL_SCOPE_TOOLS}` umbrella){}",
                crate::harness::redact_secrets(&principal.principal),
                principal
                    .on_behalf_of
                    .as_deref()
                    .map(|grantor| format!(
                        " (on_behalf_of {})",
                        crate::harness::redact_secrets(grantor)
                    ))
                    .unwrap_or_default()
            ),
        });
    }

    let required_scope = required_principal_scope_for_tool(tool_name, params)?;
    match principal {
        None => Some(format!(
            "principal scope denied: tool `{tool_name}` requires `{required_scope}` but no verified principal was attached"
        )),
        Some(principal) if !principal.scopes.iter().any(|scope| scope == required_scope) => {
            Some(format!(
                "principal scope denied: principal `{}` lacks `{required_scope}` for tool `{tool_name}`{}",
                crate::harness::redact_secrets(&principal.principal),
                principal
                    .on_behalf_of
                    .as_deref()
                    .map(|grantor| format!(
                        " (on_behalf_of {})",
                        crate::harness::redact_secrets(grantor)
                    ))
                    .unwrap_or_default()
            ))
        }
        Some(_) => None,
    }
}

#[cfg(test)]
fn required_principal_scope(tool_name: &str, params: &Value) -> Option<&'static str> {
    required_principal_scope_for_tool(tool_name, params)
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
        ("permit_external_mutation", "external_mutation"),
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

/// Runs a fixed, synthetic single-step `ToolProgram` through [`ProgramExecutor`]
/// purely to compute ToolPro-shaped effect/rollback bookkeeping
/// (`program_id`, `total_effect`, `rollback_available`) for the audit metadata
/// attached to a live tool call. This does NOT perform independent per-tool or
/// per-effect policy evaluation: the step executor below always reports
/// success regardless of `tool_name`/`effect`, and the program has no
/// conditions, no args needing resolution, and no output schema, so
/// `ProgramResult.success` can never be `false` here. Real enforcement for a
/// live call happens earlier in `runtime_research_preflight` via the
/// TinyContainer capability/permission checks, the descriptor approval
/// policy, the Deontic Policies engine, and Certified Purity. This result is
/// used only for audit metadata and is not a ToolPro governance gate.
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
            effect: step.effect,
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
        | RuntimeToolEffect::ExternalMutation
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

    let explicitly_grants = |resource: &str, level: AccessLevel| {
        permissions
            .granted
            .iter()
            .any(|permission| permission.resource == resource && permission.level == level)
    };

    match effect {
        RuntimeToolEffect::ReadOnly => Ok(()),
        RuntimeToolEffect::FileModification => {
            if !explicitly_grants("filesystem", AccessLevel::Write) {
                return Err("TinyContainer denied filesystem write capability".into());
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
            if explicitly_grants("network", AccessLevel::Read) {
                Ok(())
            } else {
                Err("TinyContainer denied network capability".into())
            }
        }
        RuntimeToolEffect::ExternalMutation | RuntimeToolEffect::Notification => {
            if explicitly_grants("network", AccessLevel::Write) {
                Ok(())
            } else {
                Err("TinyContainer denied external mutation capability".into())
            }
        }
        RuntimeToolEffect::DatabaseMutation => {
            if explicitly_grants("database", AccessLevel::Write) {
                Ok(())
            } else {
                Err("TinyContainer denied database write capability".into())
            }
        }
        RuntimeToolEffect::CodeExecution => {
            if explicitly_grants("subprocess", AccessLevel::Execute) {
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

fn permission_set_from_annotations(
    annotations: &super::ToolAnnotations,
) -> Result<crate::harness::permissions::PermissionSet, String> {
    use crate::harness::permissions::{AccessLevel, Permission, PermissionSet};

    let mut permissions = PermissionSet::none();
    permissions.max_execution_secs = 60;
    for capability in &annotations.permissions {
        let (resource, level) = capability
            .split_once(':')
            .ok_or_else(|| format!("unknown capability `{capability}`"))?;
        let level = match level {
            "read" => AccessLevel::Read,
            "write" => AccessLevel::Write,
            "execute" => AccessLevel::Execute,
            _ => return Err(format!("unknown capability `{capability}`")),
        };
        let valid = matches!(
            (resource, &level),
            ("filesystem", AccessLevel::Read | AccessLevel::Write)
                | ("network", AccessLevel::Read | AccessLevel::Write)
                | ("database", AccessLevel::Read | AccessLevel::Write)
                | ("subprocess", AccessLevel::Execute)
        );
        if !valid {
            return Err(format!("unknown capability `{capability}`"));
        }
        permissions.granted.push(Permission {
            resource: resource.to_string(),
            level,
        });
    }
    if permissions
        .granted
        .iter()
        .any(|permission| permission.level == AccessLevel::Write)
    {
        permissions.max_write_bytes = 1024 * 1024;
    }
    Ok(permissions)
}

fn validate_effect_capabilities(
    effect: RuntimeToolEffect,
    capabilities: &[String],
) -> Result<(), String> {
    let allowed = |capability: &str| match effect {
        RuntimeToolEffect::ReadOnly => capability.ends_with(":read"),
        RuntimeToolEffect::NetworkRequest => capability == "network:read",
        RuntimeToolEffect::ExternalMutation | RuntimeToolEffect::Notification => {
            matches!(
                capability,
                "network:read" | "network:write" | "filesystem:read" | "subprocess:execute"
            )
        }
        RuntimeToolEffect::FileModification => {
            matches!(
                capability,
                "filesystem:read" | "filesystem:write" | "network:write"
            )
        }
        RuntimeToolEffect::DatabaseMutation => {
            matches!(
                capability,
                "database:read" | "database:write" | "filesystem:read"
            )
        }
        RuntimeToolEffect::CodeExecution => capability == "subprocess:execute",
        RuntimeToolEffect::UnclassifiedMutation => false,
    };
    if let Some(capability) = capabilities.iter().find(|capability| !allowed(capability)) {
        return Err(format!(
            "capability `{capability}` exceeds declared {} effect",
            effect.as_str()
        ));
    }
    Ok(())
}

fn call_sensitive_external_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "http"
            | "fetch"
            | "curl"
            | "http_request"
            | "webhook_send"
            | "git_push"
            | "browser_use_run"
            | "browser_click"
            | "browser_type"
            | "browser_webmcp_call_tool"
    )
}

fn stricter_approval_policy<'a>(descriptor: &'a str, dynamic: &'a str) -> &'a str {
    let rank = |policy: &str| match policy {
        "always" => 5,
        "required" => 4,
        "runtime_policy" => 3,
        "none" | "never" => 2,
        "denied" => 6,
        _ => 7,
    };
    if rank(descriptor) >= rank(dynamic) {
        descriptor
    } else {
        dynamic
    }
}

/// Consequential effects derive their human gate from the server-side effect
/// classification. A descriptor or caller may request a stricter policy, but
/// neither may downgrade an external side effect or model-authored code
/// execution to an ungated execution.
fn approval_required_for_effect(effect: RuntimeToolEffect) -> bool {
    matches!(
        effect,
        RuntimeToolEffect::ExternalMutation
            | RuntimeToolEffect::CodeExecution
            | RuntimeToolEffect::Notification
            | RuntimeToolEffect::UnclassifiedMutation
    )
}

fn merge_call_sensitive_annotations(
    descriptor: super::ToolAnnotations,
    dynamic: super::ToolAnnotations,
) -> super::ToolAnnotations {
    let mut permissions = descriptor.permissions;
    for permission in dynamic.permissions {
        if !permissions.contains(&permission) {
            permissions.push(permission);
        }
    }
    permissions.sort();
    let descriptor_approval = descriptor.approval.as_deref().unwrap_or("denied");
    let dynamic_approval = dynamic.approval.as_deref().unwrap_or("denied");
    let effect_rank = |effect: Option<&str>| match effect {
        Some("read_only") => 0,
        Some("network_request") => 1,
        Some("file_modification")
        | Some("external_mutation")
        | Some("code_execution")
        | Some("database_mutation")
        | Some("notification") => 2,
        _ => 3,
    };
    let effect =
        if effect_rank(descriptor.effect.as_deref()) >= effect_rank(dynamic.effect.as_deref()) {
            descriptor.effect
        } else {
            dynamic.effect
        };
    super::ToolAnnotations {
        safety: dynamic.safety.or(descriptor.safety),
        effect,
        permissions,
        approval: Some(stricter_approval_policy(descriptor_approval, dynamic_approval).to_string()),
        compaction: None,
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
            | RuntimeToolEffect::ExternalMutation
            | RuntimeToolEffect::Notification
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

fn redact_telemetry_value(value: &Value) -> Value {
    fn sensitive_key(key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        [
            "api_key",
            "apikey",
            "authorization",
            "credential",
            "password",
            "secret",
            "token",
            "cookie",
        ]
        .iter()
        .any(|needle| key.contains(needle))
    }

    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        if sensitive_key(key) {
                            Value::String("[REDACTED]".into())
                        } else {
                            redact_telemetry_value(value)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(redact_telemetry_value).collect()),
        Value::String(value) => Value::String(crate::harness::redact_secrets(value)),
        other => other.clone(),
    }
}

/// Only expose the versioned Company OS presentation envelope to live
/// operator surfaces. Generic tool data can contain secrets or provider
/// payloads, so it must not be copied into the broadcast completion stream.
fn bounded_company_os_result_projection(value: Option<&Value>) -> Option<Value> {
    let value = value?;
    let object = value.as_object()?;
    if object.get("schema").and_then(Value::as_str) != Some("hsm.company_os.result.v1") {
        return None;
    }
    let bytes = serde_json::to_vec(value).ok()?;
    (bytes.len() <= 256 * 1024).then(|| value.clone())
}

/// Preserve the one refusal marker needed by the native receipt monitor while
/// keeping arbitrary tool metadata out of the live completion stream.
fn bounded_credential_boundary_projection(value: Option<&Value>) -> Option<Value> {
    let object = value?.as_object()?;
    (object.get("reason_code").and_then(Value::as_str) == Some("credential_boundary_tool_denied"))
        .then(|| json!({"reason_code": "credential_boundary_tool_denied"}))
}

fn redacted_tool_parameters(tool_name: &str, parameters: &Value) -> Value {
    let mut redacted = redact_telemetry_value(parameters);
    if tool_name.eq_ignore_ascii_case("env") && parameters.get("set").is_some_and(Value::is_object)
    {
        if let (Some(redacted_object), Some(set)) =
            (redacted.as_object_mut(), parameters["set"].as_object())
        {
            redacted_object.insert(
                "set".into(),
                Value::Object(
                    set.keys()
                        .map(|key| (key.clone(), Value::String("[REDACTED]".into())))
                        .collect(),
                ),
            );
        }
    }
    redacted
}

fn idempotency_digest(key: Option<&str>) -> Option<String> {
    key.map(|key| format!("sha256:{:x}", Sha256::digest(key.as_bytes())))
}

fn stable_batch_child_identity(
    cycle_id: &str,
    turn: u64,
    ordinal: usize,
    tool_name: &str,
    parameters: &Value,
) -> String {
    let canonical = super::canonicalize_json(&json!({
        "schema": "company_os.stable_batch_tool_call_identity.v1",
        "cycle_id": cycle_id,
        "turn": turn,
        "ordinal": ordinal,
        "tool_name": tool_name,
        "parameters": parameters,
    }));
    let bytes = serde_json::to_vec(&canonical).expect("canonical batch identity is serializable");
    format!("toolcycle-batch:{:x}", Sha256::digest(bytes))
}

fn receipt_failure_after_execution(result: &ToolOutput, receipt_error: &str) -> ToolOutput {
    match result.error.as_deref() {
        Some(execution_error) => ToolOutput::error(format!(
            "{execution_error}; canonical post-attempt receipt also failed: {receipt_error}"
        )),
        None => ToolOutput::error(receipt_error.to_string()),
    }
}

fn validate_receipt_destination(path: &str) -> Result<(), String> {
    let mut candidate = std::path::PathBuf::from(path);
    if candidate.is_relative() {
        candidate = std::env::current_dir()
            .map_err(|error| format!("cannot resolve receipt destination: {error}"))?
            .join(candidate);
    }
    loop {
        match std::fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_dir() => return Ok(()),
            Ok(_) => {
                return Err(format!(
                    "required mutation receipt destination '{}' is not a directory; execution did not begin",
                    candidate.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                candidate = candidate.parent().map(Path::to_path_buf).ok_or_else(|| {
                    format!(
                        "required mutation receipt destination '{path}' has no valid parent; execution did not begin"
                    )
                })?;
            }
            Err(error) => {
                return Err(format!(
                    "required mutation receipt destination '{}' is inaccessible; execution did not begin: {error}",
                    candidate.display()
                ));
            }
        }
    }
}

fn scp_like_git_host(remote: &str) -> Option<&str> {
    let authority = remote
        .split_once('@')
        .map_or(remote, |(_, authority)| authority);
    let (host, _) = authority.split_once(':')?;
    (!host.is_empty() && !host.contains('/')).then_some(host)
}

const MAX_GIT_CONFIG_BYTES: u64 = 1024 * 1024;

struct NetworkDestination {
    url: Option<String>,
    host: Option<String>,
    port: Option<u16>,
}

fn parsed_network_destination(remote: &str) -> Option<NetworkDestination> {
    if reqwest::Url::parse(remote).is_ok() {
        return Some(NetworkDestination {
            url: Some(remote.to_string()),
            host: None,
            port: None,
        });
    }
    scp_like_git_host(remote).map(|host| NetworkDestination {
        url: None,
        host: Some(host.to_string()),
        port: Some(22),
    })
}

struct GitConfigEntry {
    key: String,
    value: String,
}

fn parse_bounded_git_config(
    output: String,
    tool_name: &str,
) -> Result<Vec<GitConfigEntry>, String> {
    let mut entries = Vec::new();
    for record in output.split_terminator('\0') {
        let (key, value) = record
            .split_once('\n')
            .ok_or_else(|| format!("SEB denied: {tool_name} repository metadata is unavailable"))?;
        let normalized_key = key.to_ascii_lowercase();
        if normalized_key == "include.path"
            || (normalized_key.starts_with("includeif.") && normalized_key.ends_with(".path"))
        {
            return Err(format!(
                "SEB denied: {tool_name} repository metadata is unavailable"
            ));
        }
        entries.push(GitConfigEntry {
            key: key.to_string(),
            value: value.to_string(),
        });
    }
    Ok(entries)
}

fn git_remote_config_values(
    entries: &[GitConfigEntry],
    remote: &str,
    variable: &str,
) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| {
            let key = entry.key.strip_prefix("remote.")?;
            let subsection = key.strip_suffix(&format!(".{variable}"))?;
            (subsection == remote).then(|| entry.value.clone())
        })
        .collect()
}

fn best_git_url_rewrite(
    entries: &[GitConfigEntry],
    url: &str,
    variable: &str,
    tool_name: &str,
) -> Result<Option<String>, String> {
    let suffix = format!(".{variable}");
    let mut best: Option<(usize, String)> = None;
    for entry in entries {
        let Some(key) = entry.key.strip_prefix("url.") else {
            continue;
        };
        let Some(base) = key.strip_suffix(&suffix) else {
            continue;
        };
        if entry.value.is_empty() || !url.starts_with(&entry.value) {
            continue;
        }
        let candidate = format!("{base}{}", &url[entry.value.len()..]);
        match &best {
            Some((length, existing)) if *length > entry.value.len() => {}
            Some((length, existing)) if *length == entry.value.len() => {
                if existing != &candidate {
                    return Err(format!(
                        "SEB denied: {tool_name} remote destination is ambiguous"
                    ));
                }
            }
            _ => best = Some((entry.value.len(), candidate)),
        }
    }
    Ok(best.map(|(_, rewritten)| rewritten))
}

fn rewrite_git_destination(
    entries: &[GitConfigEntry],
    url: &str,
    tool_name: &str,
    explicit_pushurl: bool,
) -> Result<String, String> {
    if tool_name.eq_ignore_ascii_case("git_push") && !explicit_pushurl {
        if let Some(rewritten) = best_git_url_rewrite(entries, url, "pushinsteadof", tool_name)? {
            return Ok(rewritten);
        }
    }
    Ok(best_git_url_rewrite(entries, url, "insteadof", tool_name)?
        .unwrap_or_else(|| url.to_string()))
}

async fn resolve_scoped_git_remote(
    tool_name: &str,
    params: &Value,
    deadline: Instant,
) -> Result<Vec<NetworkDestination>, String> {
    let remote = match params.get("remote") {
        None => "origin",
        Some(Value::String(remote)) if !remote.trim().is_empty() => remote.trim(),
        _ => {
            return Err(format!(
                "SEB denied: {tool_name} remote is missing or ambiguous"
            ));
        }
    };
    if remote.starts_with('-') || remote.chars().any(char::is_control) {
        return Err(format!(
            "SEB denied: {tool_name} remote is missing or ambiguous"
        ));
    }
    let literal_destination = parsed_network_destination(remote);

    let working_dir = params
        .get("working_dir")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .unwrap_or(".");
    let working_dir = crate::tools::security::sanitize_working_dir_input(working_dir)
        .and_then(crate::harness::resolve_tool_fs_path)
        .map_err(|_| format!("SEB denied: {tool_name} repository metadata is unavailable"))?;
    let git_dir = working_dir.join(".git");
    let git_dir_metadata = tokio::time::timeout_at(deadline, tokio::fs::symlink_metadata(&git_dir))
        .await
        .map_err(|_| "whole-call deadline expired during git remote resolution".to_string())?;
    let git_dir_metadata = match git_dir_metadata {
        Ok(metadata) => metadata,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && literal_destination.is_some() =>
        {
            return Ok(vec![
                literal_destination.expect("checked literal destination")
            ]);
        }
        Err(_) => {
            return Err(format!(
                "SEB denied: {tool_name} repository metadata is unavailable"
            ));
        }
    };
    if !git_dir_metadata.is_dir() || git_dir_metadata.file_type().is_symlink() {
        return Err(format!(
            "SEB denied: {tool_name} repository metadata is unavailable"
        ));
    }

    let worktree_config_path = git_dir.join("config.worktree");
    let worktree_config_metadata =
        tokio::time::timeout_at(deadline, tokio::fs::symlink_metadata(&worktree_config_path))
            .await
            .map_err(|_| "whole-call deadline expired during git remote resolution".to_string())?;
    match worktree_config_metadata {
        Ok(_) => {
            return Err(format!(
                "SEB denied: {tool_name} repository metadata is unavailable"
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(format!(
                "SEB denied: {tool_name} repository metadata is unavailable"
            ));
        }
    }

    let config_path = git_dir.join("config");
    let config_metadata =
        tokio::time::timeout_at(deadline, tokio::fs::symlink_metadata(&config_path))
            .await
            .map_err(|_| "whole-call deadline expired during git remote resolution".to_string())?
            .map_err(|_| format!("SEB denied: {tool_name} repository metadata is unavailable"))?;
    if !config_metadata.is_file()
        || config_metadata.file_type().is_symlink()
        || config_metadata.len() > MAX_GIT_CONFIG_BYTES
    {
        return Err(format!(
            "SEB denied: {tool_name} repository metadata is unavailable"
        ));
    }
    let mut command = tokio::process::Command::new("git");
    crate::tools::subprocess_env::apply_minimal_env_tokio(&mut command);
    command.kill_on_drop(true);
    command
        .arg("config")
        .arg("--file")
        .arg(&config_path)
        .arg("--no-includes")
        .arg("--null")
        .arg("--list");
    let output = tokio::time::timeout_at(deadline, command.output())
        .await
        .map_err(|_| "whole-call deadline expired during git remote resolution".to_string())?
        .map_err(|_| format!("SEB denied: {tool_name} repository metadata is unavailable"))?;
    if !output.status.success()
        || output.stdout.len() as u64 > MAX_GIT_CONFIG_BYTES.saturating_mul(2)
    {
        return Err(format!(
            "SEB denied: {tool_name} repository metadata is unavailable"
        ));
    }
    let config = String::from_utf8(output.stdout)
        .map_err(|_| format!("SEB denied: {tool_name} repository metadata is unavailable"))?;
    let entries = parse_bounded_git_config(config, tool_name)?;
    if entries
        .iter()
        .any(|entry| entry.key.eq_ignore_ascii_case("extensions.worktreeconfig"))
    {
        return Err(format!(
            "SEB denied: {tool_name} repository metadata is unavailable"
        ));
    }

    let (remote_urls, explicit_pushurl) = if literal_destination.is_some() {
        (vec![remote.to_string()], false)
    } else if tool_name.eq_ignore_ascii_case("git_push") {
        let pushurls = git_remote_config_values(&entries, remote, "pushurl");
        if pushurls.is_empty() {
            (git_remote_config_values(&entries, remote, "url"), false)
        } else {
            (pushurls, true)
        }
    } else {
        let mut urls = git_remote_config_values(&entries, remote, "url");
        urls.truncate(1);
        (urls, false)
    };
    if remote_urls.is_empty() || remote_urls.iter().any(|url| url.is_empty()) {
        return Err(format!(
            "SEB denied: {tool_name} remote is missing or ambiguous"
        ));
    }

    remote_urls
        .into_iter()
        .map(|url| {
            let rewritten = rewrite_git_destination(&entries, &url, tool_name, explicit_pushurl)?;
            parsed_network_destination(&rewritten)
                .ok_or_else(|| format!("SEB denied: {tool_name} remote destination is unsupported"))
        })
        .collect()
}

async fn registry_network_destinations(
    tool_name: &str,
    params: &Value,
    deadline: Instant,
) -> Result<Vec<NetworkDestination>, String> {
    let url = ["url", "endpoint", "webhook_url", "uri"]
        .into_iter()
        .find_map(|key| params.get(key).and_then(Value::as_str));
    let host = params.get("host").and_then(Value::as_str);
    let port = params
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok());
    match tool_name.to_ascii_lowercase().as_str() {
        "git_pull" | "git_push" => resolve_scoped_git_remote(tool_name, params, deadline).await,
        "git_clone" => url
            .and_then(parsed_network_destination)
            .map(|destination| vec![destination])
            .ok_or_else(|| "SEB denied: git clone destination is unsupported".into()),
        _ => Ok(vec![NetworkDestination {
            url: url.map(str::to_string),
            host: host.map(str::to_string),
            port,
        }]),
    }
}

#[derive(Clone, Copy)]
enum FilesystemAccess {
    Read,
    Write,
}

struct FilesystemTarget {
    access: FilesystemAccess,
    path: String,
}

fn required_filesystem_string<'a>(
    params: &'a Value,
    key: &str,
    tool_name: &str,
) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("SEB denied: tool '{tool_name}' requires filesystem target '{key}'"))
}

/// Extract every path a known filesystem tool can access. `None` means that
/// the tool has no registry-known filesystem surface; `Some(Err(_))` is
/// deliberately fail-closed for missing or malformed targets.
fn registry_filesystem_targets(
    tool_name: &str,
    params: &Value,
) -> Option<Result<Vec<FilesystemTarget>, String>> {
    const MAX_PRESENT_TARGETS: usize = 20;
    const MAX_PRESENT_PATH_CHARS: usize = 2_000;
    let read_path = || {
        required_filesystem_string(params, "path", tool_name).map(|path| {
            vec![FilesystemTarget {
                access: FilesystemAccess::Read,
                path: path.to_string(),
            }]
        })
    };
    let write_path = || {
        required_filesystem_string(params, "path", tool_name).map(|path| {
            vec![FilesystemTarget {
                access: FilesystemAccess::Write,
                path: path.to_string(),
            }]
        })
    };
    let read_path_or_workspace = || {
        let path = match params.get("path") {
            None => ".",
            Some(Value::String(path)) if !path.trim().is_empty() => path.as_str(),
            Some(Value::String(_)) => ".",
            Some(_) => {
                return Err(format!(
                    "SEB denied: tool '{tool_name}' requires filesystem target 'path' to be a string"
                ));
            }
        };
        Ok(vec![FilesystemTarget {
            access: FilesystemAccess::Read,
            path: path.to_string(),
        }])
    };

    match tool_name.to_ascii_lowercase().as_str() {
        "read" | "read_file" | "file_view" | "file_info" | "list_directory" | "ls" | "grep"
        | "find" | "search_files" => Some(read_path()),
        "glob" => Some(read_path_or_workspace()),
        "read_image" => Some(read_path()),
        "present" => Some((|| {
            let mut targets = Vec::new();
            for key in ["files", "paths"] {
                match params.get(key) {
                    None => {}
                    Some(Value::Array(values)) => {
                        for value in values {
                            let path = value.as_str().filter(|path| !path.trim().is_empty()).ok_or_else(|| {
                                format!(
                                    "SEB denied: tool '{tool_name}' requires every filesystem target in '{key}' to be a non-empty string"
                                )
                            })?;
                            if path.chars().count() > MAX_PRESENT_PATH_CHARS {
                                return Err(format!(
                                    "SEB denied: tool '{tool_name}' filesystem target in '{key}' exceeds {MAX_PRESENT_PATH_CHARS} characters"
                                ));
                            }
                            targets.push(FilesystemTarget {
                                access: FilesystemAccess::Read,
                                path: path.to_string(),
                            });
                        }
                    }
                    Some(_) => {
                        return Err(format!(
                            "SEB denied: tool '{tool_name}' requires filesystem target '{key}' to be an array"
                        ));
                    }
                }
            }
            if params.get("path").is_some() {
                let path = required_filesystem_string(params, "path", tool_name)?;
                if path.chars().count() > MAX_PRESENT_PATH_CHARS {
                    return Err(format!(
                        "SEB denied: tool '{tool_name}' filesystem target 'path' exceeds {MAX_PRESENT_PATH_CHARS} characters"
                    ));
                }
                targets.push(FilesystemTarget {
                    access: FilesystemAccess::Read,
                    path: path.to_string(),
                });
            }
            if targets.is_empty() {
                return Err(format!(
                    "SEB denied: tool '{tool_name}' requires filesystem target 'files', 'paths', or 'path'"
                ));
            }
            if targets.len() > MAX_PRESENT_TARGETS {
                return Err(format!(
                    "SEB denied: tool '{tool_name}' accepts at most {MAX_PRESENT_TARGETS} filesystem targets"
                ));
            }
            Ok(targets)
        })()),
        "write" | "write_file" | "edit" | "edit_file" => Some(write_path()),
        "archive_extract" => Some((|| {
            let archive = required_filesystem_string(params, "archive", tool_name)?;
            let destination = required_filesystem_string(params, "destination", tool_name)?;
            Ok(vec![
                FilesystemTarget {
                    access: FilesystemAccess::Read,
                    path: archive.to_string(),
                },
                FilesystemTarget {
                    access: FilesystemAccess::Write,
                    path: destination.to_string(),
                },
            ])
        })()),
        "archive_create" => Some((|| {
            let malformed = || {
                format!(
                    "SEB denied: tool '{tool_name}' requires every filesystem target in 'files' to be a non-empty string"
                )
            };
            let files = match params.get("files") {
                Some(Value::String(files)) => {
                    let files: Vec<&str> = files.split_whitespace().collect();
                    (!files.is_empty()).then_some(files).ok_or_else(malformed)?
                }
                Some(Value::Array(files)) if !files.is_empty() => files
                    .iter()
                    .map(|file| {
                        file.as_str()
                            .filter(|path| !path.trim().is_empty())
                            .ok_or_else(malformed)
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => {
                    return Err(format!(
                        "SEB denied: tool '{tool_name}' requires filesystem target 'files'"
                    ));
                }
            };
            let mut targets = Vec::with_capacity(files.len() + 1);
            for path in files {
                targets.push(FilesystemTarget {
                    access: FilesystemAccess::Read,
                    path: path.to_string(),
                });
            }
            targets.push(FilesystemTarget {
                access: FilesystemAccess::Write,
                path: required_filesystem_string(params, "output", tool_name)?.to_string(),
            });
            Ok(targets)
        })()),
        "git_clone" => Some((|| {
            let url = required_filesystem_string(params, "url", tool_name)?;
            let directory = params
                .get("directory")
                .and_then(Value::as_str)
                .filter(|directory| !directory.trim().is_empty())
                .map(str::to_string)
                .or_else(|| {
                    url.trim_end_matches('/')
                        .rsplit(['/', ':'])
                        .next()
                        .map(|name| name.trim_end_matches(".git"))
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                })
                .ok_or_else(|| {
                    format!(
                        "SEB denied: tool '{tool_name}' cannot derive filesystem target 'directory'"
                    )
                })?;
            Ok(vec![FilesystemTarget {
                access: FilesystemAccess::Write,
                path: directory,
            }])
        })()),
        "git_status" | "git_log" | "git_diff" | "git_push" => Some(Ok(vec![FilesystemTarget {
            access: FilesystemAccess::Read,
            path: params
                .get("working_dir")
                .and_then(Value::as_str)
                .filter(|path| !path.trim().is_empty())
                .unwrap_or(".")
                .to_string(),
        }])),
        "git_add" | "git_commit" | "git_pull" | "git_branch" | "git_checkout" => {
            Some(Ok(vec![FilesystemTarget {
                access: FilesystemAccess::Write,
                path: params
                    .get("working_dir")
                    .and_then(Value::as_str)
                    .filter(|path| !path.trim().is_empty())
                    .unwrap_or(".")
                    .to_string(),
            }]))
        }
        "bash" => Some(
            required_filesystem_string(params, "working_dir", tool_name).map(|path| {
                vec![FilesystemTarget {
                    access: FilesystemAccess::Write,
                    path: path.to_string(),
                }]
            }),
        ),
        _ => None,
    }
}

/// Approval identity is deliberately independent from transport call IDs and
/// user-supplied idempotency keys. It commits an approval to the exact canonical
/// request, execution scope, and descriptor version that was reviewed.
fn approval_identity(
    call: &ToolCall,
    execution_scope: Option<&Value>,
    descriptor_hash: Option<&str>,
) -> String {
    let identity = json!({
        "version": 1,
        "tool": call.name,
        "parameters": call.parameters,
        "execution_scope": execution_scope.cloned().unwrap_or(Value::Null),
        "descriptor_hash": descriptor_hash.unwrap_or("unregistered"),
    });
    let canonical = super::canonicalize_json(&identity);
    let bytes = serde_json::to_vec(&canonical).expect("approval identity is JSON serializable");
    format!("approval:v1:{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ApprovalPolicySignals {
    descriptor: bool,
    high_stakes_effect: bool,
    configured_tool: bool,
    low_reputation: bool,
    /// The Company run has read untrusted content (`run_untrusted_ingest`)
    /// and this call has a mutating effect.
    tainted_session: bool,
}

/// Effects that change something. Once a Company run has read untrusted
/// content, each of these needs a person: the run may be acting on
/// instructions inside that content. Reads and plain network requests stay
/// ungated so the run can keep researching.
fn taint_gated_effect(effect: RuntimeToolEffect) -> bool {
    !matches!(
        effect,
        RuntimeToolEffect::ReadOnly | RuntimeToolEffect::NetworkRequest
    )
}

fn approval_policy_decision(
    signals: ApprovalPolicySignals,
    approval_request_id: &str,
) -> ToolPolicyDecision {
    approval_policy_decision_with_operator_admission(signals, approval_request_id, None)
}

fn approval_policy_decision_with_operator_admission(
    signals: ApprovalPolicySignals,
    approval_request_id: &str,
    operator: Option<crate::harness::macos_workspace_baseline::BaselineScope>,
) -> ToolPolicyDecision {
    approval_policy_decision_with_fixed_operator(
        signals,
        approval_request_id,
        operator,
        "tool_registry.operator_workspace_baseline",
    )
}

fn approval_policy_decision_with_fixed_operator(
    signals: ApprovalPolicySignals,
    approval_request_id: &str,
    operator: Option<crate::harness::macos_workspace_baseline::BaselineScope>,
    admission_source: &'static str,
) -> ToolPolicyDecision {
    fn source(
        required: bool,
        source: &str,
        prompt_code: &str,
        prompt_detail: &str,
        allow_code: &str,
        approval_request_id: &str,
    ) -> ToolPolicyDecision {
        if required {
            ToolPolicyDecision::prompt(source, prompt_code, prompt_detail, approval_request_id)
        } else {
            ToolPolicyDecision::allow(source, allow_code, "approval not required by this source")
        }
    }

    let effect = source(
        signals.high_stakes_effect,
        "tool_registry.effect",
        "high_stakes_effect_requires_approval",
        "the derived high-stakes effect requires human approval",
        "effect_allows_without_approval",
        approval_request_id,
    );
    // Resolve only this effect's prompt: the authenticated human explicitly
    // requested the compiled fixed recipe. Other approval sources still compose.
    let effect = match operator {
        Some(scope) => effect.resolve_prompt_with_approval(
            admission_source,
            "fixed_fixture_operator_admitted",
            format!("fixed operator recipe admitted for company={} task={} run={} generation={} call={}",
                scope.company_id, scope.task_id, scope.run_id, scope.dispatch_generation, scope.call_id),
            Some(approval_request_id.into()),
        ),
        None => effect,
    };
    ToolPolicyDecision::compose([
        source(
            signals.descriptor,
            "tool_registry.descriptor",
            "descriptor_requires_approval",
            "tool descriptor requires human approval",
            "descriptor_allows_without_approval",
            approval_request_id,
        ),
        effect,
        source(
            signals.configured_tool,
            "tool_registry.configured_approval_list",
            "configured_tool_requires_approval",
            "the tool is in the configured approval list",
            "tool_not_in_configured_approval_list",
            approval_request_id,
        ),
        source(
            signals.low_reputation,
            "tool_registry.reputation",
            "low_reputation_requires_approval",
            "low or unavailable reputation requires human approval",
            "reputation_allows_without_approval",
            approval_request_id,
        ),
        source(
            signals.tainted_session,
            "tool_registry.untrusted_input",
            "tainted_session_requires_approval",
            "the run has read untrusted input; a person approves its mutating effects",
            "session_not_tainted",
            approval_request_id,
        ),
    ])
}

/// Validate the deliberately small JSON-Schema subset used by native tool
/// descriptors: `type`, `enum`, object `required`/`properties`, and array `items`.
/// Structural JSON-schema check (type, enum, required, properties, items)
/// shared by tool output contracts and MCP input contracts. It is not a full
/// draft validator; it refuses the mismatches a model most often produces.
pub(crate) fn validate_structured_output(
    schema: &Value,
    data: &Value,
    path: &str,
) -> Result<(), String> {
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
        if !allowed.contains(data) {
            return Err(format!("{path} is not one of the declared enum values"));
        }
    }

    if let Some(expected) = schema.get("type").and_then(Value::as_str) {
        let type_matches = match expected {
            "object" => data.is_object(),
            "array" => data.is_array(),
            "string" => data.is_string(),
            "number" => data.is_number(),
            "integer" => data.as_i64().is_some() || data.as_u64().is_some(),
            "boolean" => data.is_boolean(),
            "null" => data.is_null(),
            unsupported => {
                return Err(format!(
                    "{path} uses unsupported schema type `{unsupported}`"
                ));
            }
        };
        if !type_matches {
            return Err(format!(
                "{path} must be {expected}, got {}",
                json_type(data)
            ));
        }
    }

    if let Some(object) = data.as_object() {
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(key) {
                    return Err(format!("{path}.{key} is required"));
                }
            }
        }
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (key, property_schema) in properties {
                if let Some(value) = object.get(key) {
                    validate_structured_output(property_schema, value, &format!("{path}.{key}"))?;
                }
            }
        }
    }

    if let (Some(items), Some(values)) = (schema.get("items"), data.as_array()) {
        for (index, value) in values.iter().enumerate() {
            validate_structured_output(items, value, &format!("{path}[{index}]"))?;
        }
    }
    Ok(())
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Prefix of the refusal every mutating tool returns when its evidence store is
/// unconfigured. Callers match on this to tell a lane misconfiguration -- which
/// dooms every mutating tool for the whole process and which no amount of model
/// retrying can fix -- apart from an ordinary tool failure the model should
/// handle itself. `mutation_evidence_marker_is_stable` pins the pairing.
pub const MUTATION_EVIDENCE_UNSET_MARKER: &str = "required mutation evidence store";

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
            model_tool_profile: CompanyOsDeploymentProfile::from_environment().ok(),
            credential_boundary: CredentialBoundaryConfig::from_env().ok(),
            operator_workspace_baseline: None,
            operator_macos_runtime: None,
            workspace_runtime_selection:
                crate::company_os::macos_runtime::RuntimeSelection::from_environment(),
            timeout: Duration::from_secs(60),
            stats: HashMap::new(),
            gate: HarnessPolicyGate::new(permissions),
            harness_context: None,
            audit_trail: None,
            principal_scope_enforcement: false,
            spill_store: None,
            spill_session_id: None,
            spill_preview_bytes: 12 * 1024,
            bundles: HashMap::new(),
            shared: Arc::new(SharedToolRegistryState::new(hmac_secret)),
            #[cfg(test)]
            test_config: HashMap::new(),
        }
    }

    fn config_value(&self, name: &'static str) -> Option<String> {
        #[cfg(test)]
        if let Some(value) = self.test_config.get(name) {
            return Some(value.clone());
        }
        std::env::var(name).ok()
    }

    /// Build a private registry containing only the fixed operator self-test.
    /// The HTTP owner must first perform authenticated company/task admission.
    pub(crate) fn for_workspace_baseline_operator(
        scope: crate::harness::macos_workspace_baseline::BaselineScope,
        pins: crate::harness::macos_workspace_baseline::ExecutorPins,
        permissions: ToolPermissionContext,
    ) -> Result<Self, String> {
        let name = super::workspace_baseline::TOOL_NAME;
        ToolPermissionContext::from_env().check(name)?;
        permissions.check(name)?;
        let mut registry = Self::new_with_permissions(permissions);
        registry.operator_workspace_baseline = Some(scope.clone());
        registry.register(Arc::new(
            super::workspace_baseline::WorkspaceBaselineTool::new(scope, pins),
        ));
        Ok(registry)
    }

    /// Private owner-admitted integration recipe plus one exact never-executed Bash probe.
    pub(crate) fn for_macos_runtime_integration_operator(
        scope: crate::harness::macos_workspace_baseline::BaselineScope,
        probe_call_id: uuid::Uuid,
        command_call_id: uuid::Uuid,
        pins: crate::company_os::macos_runtime::DriverPins,
        principal: String,
        bearer: String,
    ) -> Result<Self, String> {
        let name = crate::company_os::macos_runtime::TOOL;
        ToolPermissionContext::from_env().check(name)?;
        ToolPermissionContext::from_env().check("bash")?;
        let mut registry =
            Self::new_with_permissions(ToolPermissionContext::allow_only([name, "bash"]));
        if registry.workspace_runtime_selection
            != crate::company_os::macos_runtime::RuntimeSelection::MacosPilot
        {
            return Err("macos_runtime_selection_required".into());
        }
        registry.operator_macos_runtime = Some((scope, probe_call_id, command_call_id));
        // The owned controller's shorter deadline includes process-group cleanup
        // before the registry's whole-call timeout can publish a completion.
        registry.timeout = Duration::from_secs(120);
        registry.register(Arc::new(
            super::macos_runtime_integration::MacosRuntimeIntegrationTool::new(
                scope, pins, principal, bearer,
            ),
        ));
        registry.register(Arc::new(super::shell_tools::BashTool::new()));
        Ok(registry)
    }

    fn admitted_operator_runtime(
        &self,
        call: &ToolCall,
    ) -> Option<crate::harness::macos_workspace_baseline::BaselineScope> {
        let (scope, probe_call_id, command_call_id) = self.operator_macos_runtime?;
        let principal = super::company_os_tools::scope_principal()?;
        let exact_call = (call.name == crate::company_os::macos_runtime::TOOL
            && call.call_id == scope.call_id.to_string()
            && call
                .parameters
                .as_object()
                .is_some_and(|row| row.is_empty()))
            || (call.name == "bash"
                && call.call_id == probe_call_id.to_string()
                && call.parameters == json!({"argv":["/usr/bin/true"]}))
            || (call.name == "bash"
                && call.call_id == command_call_id.to_string()
                && call.parameters == json!({"command":"/usr/bin/true"}));
        (exact_call
            && call.harness_run.is_none()
            && self.harness_context.is_none()
            && crate::company_os::model_gateway::peek_active().is_none()
            && principal.token_id.is_some()
            && principal
                .on_behalf_of
                .as_deref()
                .is_none_or(|grantor| grantor == principal.principal.as_str())
            && super::company_tool_http::scope_company_id().as_deref()
                == Some(scope.company_id.to_string().as_str())
            && super::company_tool_http::scope_task_id().as_deref()
                == Some(scope.task_id.to_string().as_str()))
        .then_some(scope)
    }

    #[cfg(test)]
    pub(crate) fn set_test_config(&mut self, name: &'static str, value: impl Into<String>) {
        self.test_config.insert(name, value.into());
    }

    /// Snapshot immutable execution configuration while sharing all mutable
    /// governance state. Release any outer registry mutex before awaiting
    /// execution on the returned fork.
    pub(crate) fn fork_for_execution(&self) -> Self {
        Self {
            tools: self.tools.clone(),
            model_tool_profile: self.model_tool_profile,
            credential_boundary: self.credential_boundary.clone(),
            operator_workspace_baseline: self.operator_workspace_baseline.clone(),
            operator_macos_runtime: self.operator_macos_runtime,
            workspace_runtime_selection: self.workspace_runtime_selection,
            timeout: self.timeout,
            stats: self.stats.clone(),
            gate: self.gate.clone(),
            harness_context: self.harness_context.clone(),
            audit_trail: self.audit_trail.clone(),
            principal_scope_enforcement: self.principal_scope_enforcement,
            spill_store: self.spill_store.clone(),
            spill_session_id: self.spill_session_id.clone(),
            spill_preview_bytes: self.spill_preview_bytes,
            bundles: self.bundles.clone(),
            shared: self.shared.clone(),
            #[cfg(test)]
            test_config: self.test_config.clone(),
        }
    }

    async fn evaluate_approval(
        &self,
        service: &crate::harness::ApprovalService,
        key: &str,
        summary: &str,
        deadline: Instant,
    ) -> anyhow::Result<crate::harness::ApprovalOutcome> {
        #[cfg(test)]
        if let Some(outcome) = self.test_config.get("HSM_TEST_APPROVAL_OUTCOME") {
            return match outcome.as_str() {
                "allow" => Ok(crate::harness::ApprovalOutcome::Allow),
                "deny" => Ok(crate::harness::ApprovalOutcome::Deny),
                "pending" => Err(anyhow::anyhow!("approval pending in isolated test store")),
                other => Err(anyhow::anyhow!(
                    "invalid isolated approval outcome `{other}`"
                )),
            };
        }
        let service = service.clone();
        let key = key.to_string();
        let summary = summary.to_string();
        match tokio::time::timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || service.evaluate_or_queue(&key, &summary)),
        )
        .await
        {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => Err(anyhow::anyhow!("approval worker failed: {error}")),
            Err(_) => Err(anyhow::anyhow!("approval I/O exceeded whole-call deadline")),
        }
    }

    /// Share the same [`TaskTrail`] as [`crate::personal::EnhancedPersonalAgent`] for unified JSONL audit.
    pub fn set_audit_trail(&mut self, trail: Option<crate::personal::task_trail::TaskTrail>) {
        self.audit_trail = trail;
    }

    /// Enable/disable the turn-local Company OS principal scope preflight.
    /// This is a policy snapshot, not an authority grant: the principal and
    /// its scopes still come only from a verified harness envelope or task
    /// scope.
    pub fn set_principal_scope_enforcement(&mut self, enabled: bool) {
        self.principal_scope_enforcement = enabled;
    }

    pub fn principal_scope_enforcement(&self) -> bool {
        self.principal_scope_enforcement
    }

    /// Install the server-owned oversized-result sink for one admitted native
    /// worker session. The store is deliberately trait-shaped so ToolRegistry
    /// does not acquire database or object-store authority of its own.
    pub fn set_governed_spill_store(
        &mut self,
        store: Arc<dyn hsm_agent_transport::SpillStore>,
        session_id: impl Into<String>,
        preview_bytes: usize,
    ) {
        self.spill_store = Some(store);
        self.spill_session_id = Some(session_id.into());
        self.spill_preview_bytes = preview_bytes.clamp(256, 256 * 1024);
    }

    /// Initialize task state for context-aware sandbox decisions (LedgerAgent).
    pub fn init_task_state(&mut self, task_id: &str, agent_id: u64, max_mutations: u32) {
        *lock_unpoisoned(&self.shared.task_state) = Some(crate::harness::ledger::TaskState::new(
            task_id.to_string(),
            agent_id,
            max_mutations,
        ));
    }

    /// Configure private, encrypted tool-cycle persistence for one authenticated
    /// Company OS worker run. Interactive/personal registries leave this unset.
    pub fn set_private_tool_cycle_journal_scope(
        &mut self,
        scope: crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope,
    ) {
        *lock_unpoisoned(&self.shared.private_tool_cycle_run) = Some(scope);
        lock_unpoisoned(&self.shared.private_tool_cycle_calls).clear();
    }

    /// Company OS native workers use a private provider journal as the sole
    /// authority for provider I/O. Ancillary personal-agent learning paths
    /// must not issue unjournaled provider calls while this scope is active.
    pub(crate) fn private_tool_cycle_journal_scope_active(&self) -> bool {
        lock_unpoisoned(&self.shared.private_tool_cycle_run).is_some()
    }

    /// Bind one deterministic native agent-loop turn to its eventual tool call.
    /// When the private run scope is configured, `execute` rejects any call that
    /// was not bound here before it can reach the tool implementation.
    pub fn bind_private_tool_cycle_call(&self, call_id: &str, turn: u64) -> Result<(), String> {
        if call_id.trim().is_empty() {
            return Err("private tool-cycle call identity is blank".into());
        }
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(());
        };
        lock_unpoisoned(&self.shared.private_tool_cycle_calls)
            .insert(call_id.to_string(), run.call(turn));
        Ok(())
    }

    fn private_tool_cycle_call(
        &self,
        call_id: &str,
    ) -> Result<Option<crate::company_os::tool_cycle_journal::ToolCycleJournalCallScope>, String>
    {
        if lock_unpoisoned(&self.shared.private_tool_cycle_run).is_none() {
            return Ok(None);
        }
        lock_unpoisoned(&self.shared.private_tool_cycle_calls)
            .get(call_id)
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                "private tool-cycle checkpoint is missing for this configured Company OS call; execution did not begin".into()
            })
    }

    /// Persist the actual provider-request start boundary for one native loop
    /// turn. This is intentionally separate from runtime-control broadcasts,
    /// which are observability events and may be emitted after the fact.
    pub async fn checkpoint_private_provider_request_start(&self, turn: u64) -> Result<(), String> {
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(());
        };
        let scope = run.call(turn);
        scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ProviderRequestStart {
                    key: scope.key().clone(),
                },
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("private provider-start checkpoint failed: {error}"))
    }

    fn private_provider_operation_material(
        scope: &crate::company_os::tool_cycle_journal::ToolCycleJournalCallScope,
    ) -> (String, String) {
        // The current native adapters cannot consume an idempotency key. Keep
        // this deterministic, bounded, and encrypted so a later recovery can
        // bind an accepted response to precisely this cycle without exposing
        // session material in public metadata.
        let digest = format!("{:x}", Sha256::digest(scope.key().as_idempotency_key()));
        (
            format!("native-provider-{}", &digest[..32]),
            format!("native-provider-key-{}", &digest[..48]),
        )
    }

    /// Persist the actual pre-dispatch provider boundary for one native loop
    /// turn. Native Ollama/OpenRouter remain reconcile-only until an adapter
    /// independently proves idempotency plus result retrieval semantics.
    ///
    /// The returned boolean tells the caller whether it is operating beneath
    /// the private Company OS journal. Such a call must not perform an
    /// in-process blind retry after an incomplete provider result either.
    pub async fn checkpoint_private_provider_dispatch_intent(
        &self,
        turn: u64,
    ) -> Result<bool, String> {
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(false);
        };
        let scope = run.call(turn);
        let (operation_id, provider_idempotency_key) =
            Self::private_provider_operation_material(&scope);
        scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ProviderDispatchIntent {
                    key: scope.key().clone(),
                    operation_id,
                    provider_idempotency_key,
                    recovery_payload: String::new(),
                    recovery_capability: crate::company_os::tool_cycle_resume::ProviderRecoveryCapability::ReconcileOnly,
                },
            )
            .await
            .map(|_| true)
            .map_err(|error| format!("private provider dispatch-intent checkpoint failed: {error}"))
    }

    /// Encrypt the explicit terminal provider text before the agent consumes
    /// it. A crash after this record can resume from the text without another
    /// provider request; a crash before it remains reconciliation-required.
    pub async fn checkpoint_private_provider_accepted_response(
        &self,
        turn: u64,
        response: &str,
    ) -> Result<(), String> {
        if response.is_empty() || response.len() > 512_000 {
            return Err(
                "private provider accepted response is empty or exceeds recovery bound".into(),
            );
        }
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(());
        };
        let scope = run.call(turn);
        let (operation_id, _) = Self::private_provider_operation_material(&scope);
        scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ProviderAcceptedResponse {
                    key: scope.key().clone(),
                    operation_id,
                    response: response.to_string(),
                },
            )
            .await
            .map(|_| ())
            .map_err(|error| {
                format!("private provider accepted-response checkpoint failed: {error}")
            })
    }

    /// Consume a private provider recovery state using the deliberately
    /// non-networking reconcile-only transport. This can replay only a
    /// previously accepted encrypted response; ambiguous or retrieval-needed
    /// states remain reconciliation-required and never reach `llm.chat`.
    pub async fn recover_private_provider_turn(
        &self,
        turn: u64,
    ) -> Result<Option<crate::company_os::provider_recovery::RecoveredProviderTurn>, String> {
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(None);
        };
        let scope = run.call(turn);
        let transport = lock_unpoisoned(&self.shared.private_provider_recovery_transport).clone();
        crate::company_os::provider_recovery::recover_provider_turn(&scope, transport.as_ref())
            .await
            .map(Some)
            .map_err(|error| format!("private provider recovery failed: {error}"))
    }

    /// Install a trusted provider-recovery transport selected by Company OS.
    /// The default remains reconcile-only; callers must not install a capable
    /// transport without its credential, endpoint, and provider-contract gates.
    #[cfg(test)]
    pub(crate) fn set_private_provider_recovery_transport(
        &self,
        transport: Arc<dyn crate::company_os::provider_recovery::ProviderRecoveryTransport>,
    ) {
        *lock_unpoisoned(&self.shared.private_provider_recovery_transport) = transport;
    }

    /// Read the private provider-recovery state before any new provider call.
    /// This is an authority check, not telemetry: an ambiguous recovered cycle
    /// must not be allowed to send a second upstream request merely because a
    /// freshly initialized agent has no in-memory history.
    pub async fn private_provider_recovery_decision(
        &self,
        turn: u64,
    ) -> Result<Option<crate::company_os::tool_cycle_resume::ProviderResumeDecision>, String> {
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(None);
        };
        let scope = run.call(turn);
        let records = scope
            .load()
            .await
            .map_err(|error| format!("private provider recovery load failed: {error}"))?
            .into_iter()
            .map(|row| row.record)
            .collect::<Vec<_>>();
        crate::company_os::tool_cycle_resume::plan_resume(scope.key(), &records)
            .map(|plan| Some(plan.provider_decision))
            .map_err(|error| format!("private provider recovery plan is corrupt: {error:?}"))
    }

    /// Persist only an explicit successful provider finish. Callers must leave
    /// the start record unmatched on timeout, transport error, or EOF so resume
    /// treats the request as incomplete rather than successful.
    pub async fn checkpoint_private_provider_finish(&self, turn: u64) -> Result<(), String> {
        let Some(run) = lock_unpoisoned(&self.shared.private_tool_cycle_run).clone() else {
            return Ok(());
        };
        let scope = run.call(turn);
        scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ProviderFinish {
                    key: scope.key().clone(),
                },
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("private provider-finish checkpoint failed: {error}"))
    }

    /// Issue a certificate for the current task (SEB).
    pub async fn issue_certificate(
        &mut self,
        agent_id: u64,
        task_key: &str,
        scope: crate::harness::seb::CertificateScope,
    ) -> anyhow::Result<String> {
        let cert = self
            .shared
            .seb
            .issue_certificate(crate::harness::seb::CertificateRequest {
                agent_id,
                task_key: task_key.to_string(),
                requested_scope: scope,
                justification: "task execution".into(),
            })
            .await?;
        let id = cert.id.clone();
        *self
            .shared
            .active_certificate
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(id.clone());
        Ok(id)
    }

    /// Get context-aware sandbox decision from task state (LedgerAgent).
    pub fn sandbox_decision(&self) -> crate::harness::ledger::ContextAwareDecision {
        let task_state = lock_unpoisoned(&self.shared.task_state);
        match task_state.as_ref() {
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
        self.tools
            .get(tool_name)
            .map(|tool| tool.descriptor().annotations)
            .and_then(|annotations| permission_set_from_annotations(&annotations).ok())
            .unwrap_or_else(crate::harness::permissions::PermissionSet::none)
    }

    /// Get the SEB audit log.
    pub async fn seb_audit_log(&self) -> Vec<crate::harness::seb::AuditEvent> {
        self.shared.seb.get_audit_log().await
    }

    async fn runtime_research_preflight(
        &self,
        call: &ToolCall,
    ) -> Result<RuntimeResearchPreflight, String> {
        let mut annotations = self
            .tools
            .get(&call.name)
            .map(|tool| tool.descriptor().annotations)
            .unwrap_or_else(|| super::ToolAnnotations::for_tool(&call.name, &call.parameters));
        if call.name.eq_ignore_ascii_case("company_agent_substrate") {
            annotations = self
                .tools
                .get(&call.name)
                .map(|tool| tool.annotations_for_call(&call.parameters))
                .unwrap_or_else(|| super::ToolAnnotations::for_tool(&call.name, &call.parameters));
        } else if call_sensitive_external_tool(&call.name) || call.name.eq_ignore_ascii_case("env")
        {
            annotations = merge_call_sensitive_annotations(
                annotations,
                super::ToolAnnotations::for_tool(&call.name, &call.parameters),
            );
        }
        let effect = runtime_tool_effect_from_annotation(annotations.effect.as_deref());
        let requires_network_scope = annotations
            .permissions
            .iter()
            .any(|permission| permission.starts_with("network:"));
        let approval_policy = annotations.approval.as_deref().unwrap_or("denied");
        validate_effect_capabilities(effect, &annotations.permissions)
            .map_err(|e| format!("runtime policy denied by TinyContainer: {e}"))?;
        let permissions = permission_set_from_annotations(&annotations)
            .map_err(|e| format!("runtime policy denied by TinyContainer: {e}"))?;
        enforce_runtime_permissions(effect, &permissions, &call.parameters)
            .map_err(|e| format!("runtime policy denied by {e}"))?;
        if !matches!(
            approval_policy,
            "none" | "never" | "runtime_policy" | "required" | "always"
        ) {
            return Err(format!(
                "runtime policy denied by descriptor approval `{approval_policy}`"
            ));
        }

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
            requires_network_scope,
            requires_checkpoint,
            approval_policy: approval_policy.to_string(),
            descriptor_hash: self
                .tools
                .get(&call.name)
                .map(|tool| tool.descriptor().descriptor_hash())
                .unwrap_or_else(|| "unregistered".into()),
            metadata: json!({
                "effect": effect.as_str(),
                "tiny_container": {
                    "checked": true,
                    "granted_permissions": annotations.permissions,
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

    async fn verify_active_certificate_for_call(
        &self,
        certificate_id: &str,
        call: &ToolCall,
        runtime_preflight: &RuntimeResearchPreflight,
        deadline: Instant,
    ) -> Result<(), String> {
        let Some((agent_id, task_id)) = lock_unpoisoned(&self.shared.task_state)
            .as_ref()
            .map(|state| (state.agent_id, state.task_id.clone()))
        else {
            return Err("SEB denied: active certificate requires authoritative task state".into());
        };
        if let Err(error) = tokio::time::timeout_at(
            deadline,
            self.shared
                .seb
                .verify_binding(certificate_id, agent_id, &task_id),
        )
        .await
        .map_err(|_| anyhow::anyhow!("whole-call deadline expired during SEB binding verification"))
        .and_then(|result| result)
        {
            return Err(format!("SEB denied: {error}"));
        }

        let filesystem_targets = match registry_filesystem_targets(&call.name, &call.parameters) {
            Some(Ok(targets)) => Some(targets),
            Some(Err(error)) => return Err(error),
            None => None,
        };
        let verification = tokio::time::timeout_at(
            deadline,
            self.shared.seb.verify_tool(certificate_id, &call.name),
        )
        .await;
        if let Err(error) = match verification {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!(
                "whole-call deadline expired during SEB verification"
            )),
        } {
            warn!(target: "hsm_seb", tool = %call.name, "certificate verification failed: {}", error);
            return Err(format!("SEB denied: {error}"));
        }
        if let Some(filesystem_targets) = filesystem_targets {
            for target in filesystem_targets {
                let writable = matches!(target.access, FilesystemAccess::Write);
                let target_verification = tokio::time::timeout_at(
                    deadline,
                    self.shared.seb.verify_filesystem_target(
                        certificate_id,
                        &target.path,
                        writable,
                    ),
                )
                .await;
                if let Err(error) = match target_verification {
                    Ok(result) => result,
                    Err(_) => Err(anyhow::anyhow!(
                        "whole-call deadline expired during SEB filesystem verification"
                    )),
                } {
                    warn!(target: "hsm_seb", tool = %call.name, "filesystem certificate verification failed: {}", error);
                    return Err(format!("SEB denied: {error}"));
                }
            }
        }
        if runtime_preflight.requires_network_scope {
            let destinations =
                registry_network_destinations(&call.name, &call.parameters, deadline).await?;
            for destination in destinations {
                let network_verification = tokio::time::timeout_at(
                    deadline,
                    self.shared.seb.verify_network_destination(
                        certificate_id,
                        destination.url.as_deref(),
                        destination.host.as_deref(),
                        destination.port,
                    ),
                )
                .await;
                if let Err(error) = match network_verification {
                    Ok(result) => result,
                    Err(_) => Err(anyhow::anyhow!(
                        "whole-call deadline expired during SEB network verification"
                    )),
                } {
                    warn!(target: "hsm_seb", tool = %call.name, "network certificate verification failed: {}", error);
                    return Err(format!("SEB denied: {error}"));
                }
            }
        }
        Ok(())
    }

    pub fn permissions(&self) -> &ToolPermissionContext {
        &self.gate.tool_permissions
    }

    fn mutation_evidence_dirs(&self) -> Result<MutationEvidenceDirs, String> {
        let required = |name: &'static str| {
            self.config_value(name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!(
                        "{MUTATION_EVIDENCE_UNSET_MARKER} {name} is unset or blank; execution did not begin"
                    )
                })
        };
        Ok(MutationEvidenceDirs {
            checkpoint: required("HSM_HARNESS_CHECKPOINT_DIR")?,
            receipt: required("HSM_HARNESS_TOOL_CHECKPOINT_DIR")?,
        })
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
        // A duplicate name silently shadows the earlier tool in the map — two
        // tools quietly become one. The name is the model-facing contract, so
        // a collision is a code bug: fail fast rather than absorb it.
        assert!(
            !self.tools.contains_key(&name),
            "duplicate tool registration: `{name}` is already registered"
        );
        self.tools.insert(name.clone(), tool);
        self.stats.entry(name.clone()).or_default();
        lock_unpoisoned(&self.shared.stats).entry(name).or_default();
    }

    /// Get a tool by name
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.model_tool_permitted(name)
            .then(|| self.tools.get(name).cloned())
            .flatten()
    }

    /// Check if a tool exists
    pub fn has(&self, name: &str) -> bool {
        self.model_tool_permitted(name) && self.tools.contains_key(name)
    }

    /// List all available tools
    pub fn list_tools(&self) -> Vec<(&str, &str)> {
        self.tools
            .values()
            .filter(|tool| self.model_tool_permitted(tool.name()))
            .map(|t| (t.name(), t.description()))
            .collect()
    }

    /// Get tool schemas for LLM function calling
    pub fn get_schemas(&self) -> Vec<Value> {
        self.tools
            .values()
            .filter(|tool| self.model_tool_permitted(tool.name()))
            .map(|t| {
                let descriptor = t.descriptor();
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": descriptor.name,
                        "description": descriptor.description,
                        "parameters": descriptor.input_schema,
                        "output_schema": descriptor.output_schema,
                        "annotations": descriptor.annotations,
                        "version": descriptor.version,
                        "examples": descriptor.examples,
                        "instructions": descriptor.instructions,
                        "suggested_actions": descriptor.suggested_actions,
                        "descriptor_hash": descriptor.descriptor_hash(),
                    }
                })
            })
            .collect()
    }

    /// Execute a single tool call through the canonical policy, checkpoint, and deadline path.
    pub async fn execute(&mut self, call: ToolCall) -> ToolCallResult {
        if self.operator_macos_runtime.is_some() && self.admitted_operator_runtime(&call).is_none()
        {
            return ToolCallResult {
                call,
                output: ToolOutput::error("fixed Mac runtime diagnostic call refused"),
                duration_ms: 0,
                timestamp: chrono::Utc::now(),
            };
        }
        if !self.model_profile_permitted(&call.name) {
            return ToolCallResult {
                call,
                output: ToolOutput::error(
                    "Governed Analytics profile denied model tool; only the exact approved-query tool is available",
                ),
                duration_ms: 0,
                timestamp: chrono::Utc::now(),
            };
        }
        // The admitted run contract's tool policy is authority, not a display
        // projection: inside a gateway scope a tool the contract does not
        // allow is refused before any budget is charged (review finding AG-4).
        if let Some(gateway) = crate::company_os::model_gateway::peek_active() {
            if let Some(refusal) =
                sealed_tool_policy_refusal(&gateway.guardrail_contract.tool_policy, &call.name)
            {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(format!(
                        "sealed run tool policy refused execution: {refusal}"
                    )),
                    duration_ms: 0,
                    timestamp: chrono::Utc::now(),
                };
            }
        }
        // A boundary refusal still traverses the normal completion publication
        // below so the native receipt monitor observes the refusal. It skips
        // budget charging because no tool execution was admitted.
        if self.credential_boundary_permitted(&call.name) {
            if let Err(error) = crate::company_os::model_gateway::charge_active_run_budget(
                company_os_core::guardrail_contract::BudgetDimension::ToolCalls,
                1,
                format!("tool-call:{}", call.call_id),
                "tool_registry",
            )
            .await
            {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(format!(
                        "sealed run tool budget refused execution: {error}"
                    )),
                    duration_ms: 0,
                    timestamp: chrono::Utc::now(),
                };
            }
        }
        let telemetry_parameters = redacted_tool_parameters(&call.name, &call.parameters);
        let tool_name = call.name.clone();
        let call_id = call.call_id.clone();
        // Carry the already-verified principal through the same task-local
        // boundary as company/task scope.  This keeps attribution intact for
        // every company tool (including retries and batch children) without
        // putting credentials in tool parameters or process-global state.
        let principal = call
            .harness_run
            .clone()
            .or_else(|| self.harness_context.clone())
            .and_then(|envelope| envelope.principal)
            .or_else(super::company_os_tools::scope_principal);
        let _activity_lease = RuntimeActivityLease::acquire();
        crate::runtime_control::mark_tool_activity(&tool_name, &call_id, "start");
        let mut start_event = crate::runtime_control::CompletionEvent::tool_start_with_input(
            &tool_name,
            &call_id,
            telemetry_parameters,
            "tool started with redacted arguments".into(),
        );
        if let Some(scope) = &self.operator_workspace_baseline {
            start_event.company_id = Some(scope.company_id);
        }
        if let Some((scope, _, _)) = self.operator_macos_runtime {
            start_event.company_id = Some(scope.company_id);
        }
        crate::runtime_control::publish_completion(start_event);

        // Every worker tool call is fenced at the canonical registry choke
        // point, including tools that do not have their own provider adapter.
        // The refusal still flows through the normal completion receipt below.
        let lease_refusal = match crate::company_os::worker_environment_lease::current_context() {
            Some(context) => context.validate_active().await.err(),
            None => None,
        };
        let selection = self.workspace_runtime_selection;
        let execution = async {
            if let Some(reason) = lease_refusal {
                ToolCallResult {
                    call,
                    output: ToolOutput::error(format!(
                        "worker environment lease refused tool call: {reason}"
                    )),
                    duration_ms: 0,
                    timestamp: chrono::Utc::now(),
                }
            } else if let Some(principal) = principal {
                super::company_os_tools::with_company_tool_principal(
                    Some(principal),
                    self.execute_inner(call),
                )
                .await
            } else {
                // Preserve a trusted outer turn scope (for example the native
                // worker adapter) when this individual call has no envelope.
                self.execute_inner(call).await
            }
        };
        let result =
            crate::company_os::macos_runtime::with_selection(selection, call_id.clone(), execution)
                .await;
        crate::runtime_control::mark_tool_activity(&tool_name, &call_id, "finish");
        let (telemetry_success, telemetry_message) = result.output.completion_telemetry();
        let mut completion = crate::runtime_control::CompletionEvent::tool_completion_with_output(
            &tool_name,
            &call_id,
            telemetry_success,
            crate::harness::redact_secrets(&telemetry_message),
            result.output.result.len(),
        );
        completion.structured_data =
            bounded_company_os_result_projection(result.output.data.as_ref()).or_else(|| {
                bounded_credential_boundary_projection(result.output.metadata.as_ref())
            });
        if let Some(scope) = &self.operator_workspace_baseline {
            completion.company_id = Some(scope.company_id);
            if telemetry_success && tool_name == super::workspace_baseline::TOOL_NAME {
                completion.workspace_baseline = result
                    .output
                    .metadata
                    .as_ref()
                    .and_then(|metadata| metadata.get("workspace_baseline"))
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                    .filter(|receipt: &company_os_core::workspace_security::WorkspaceBaselineReceiptV1| {
                        receipt.matches_scope(
                            scope.company_id,
                            scope.task_id,
                            scope.run_id,
                            scope.dispatch_generation,
                            scope.call_id,
                        ) && call_id == scope.call_id.to_string()
                    });
            }
        }
        if let Some((scope, _, _)) = self.operator_macos_runtime {
            completion.company_id = Some(scope.company_id);
        }
        crate::runtime_control::publish_completion(completion);
        result
    }

    fn model_tool_permitted(&self, tool_name: &str) -> bool {
        self.model_profile_permitted(tool_name) && self.credential_boundary_permitted(tool_name)
    }

    fn model_profile_permitted(&self, tool_name: &str) -> bool {
        if self.operator_macos_runtime.is_some() {
            return matches!(tool_name, "bash")
                || tool_name == crate::company_os::macos_runtime::TOOL;
        }
        if tool_name == crate::company_os::macos_runtime::TOOL {
            return false;
        }
        if self.operator_workspace_baseline.is_some() {
            return tool_name == super::workspace_baseline::TOOL_NAME;
        }
        if tool_name == super::workspace_baseline::TOOL_NAME {
            return false;
        }
        self.model_tool_profile
            .is_some_and(|profile| profile.permits_model_tool(tool_name))
    }

    fn admitted_operator_baseline(
        &self,
        call: &ToolCall,
    ) -> Option<crate::harness::macos_workspace_baseline::BaselineScope> {
        let scope = self.operator_workspace_baseline?;
        let principal = super::company_os_tools::scope_principal()?;
        (call.name == super::workspace_baseline::TOOL_NAME
            && call.call_id == scope.call_id.to_string()
            && super::company_tool_http::scope_company_id().as_deref()
                == Some(scope.company_id.to_string().as_str())
            && super::company_tool_http::scope_task_id().as_deref()
                == Some(scope.task_id.to_string().as_str())
            && call
                .parameters
                .as_object()
                .is_some_and(|value| value.is_empty())
            && call.harness_run.is_none()
            && self.harness_context.is_none()
            && crate::company_os::model_gateway::peek_active().is_none()
            && principal.token_id.is_some()
            // Bootstrap owners retain their verified self-delegation provenance.
            // Admission still excludes acting for a different principal.
            && principal
                .on_behalf_of
                .as_deref()
                .is_none_or(|grantor| grantor == principal.principal.as_str()))
        .then_some(scope)
    }

    fn credential_boundary_permitted(&self, tool_name: &str) -> bool {
        if self.operator_macos_runtime.is_some() {
            return (tool_name == "bash" || tool_name == crate::company_os::macos_runtime::TOOL)
                && self.credential_boundary.is_some();
        }
        if self.operator_workspace_baseline.is_some() {
            return tool_name == super::workspace_baseline::TOOL_NAME
                && self.credential_boundary.is_some();
        }
        self.credential_boundary
            .as_ref()
            .is_some_and(|boundary| boundary.permits_model_tool(tool_name))
    }

    async fn apply_governed_spill(
        &self,
        output: &mut ToolOutput,
        turn: u64,
        call_id: &str,
    ) -> Result<(), String> {
        if !output.success {
            return Ok(());
        }
        let (Some(store), Some(session_id)) =
            (self.spill_store.as_ref(), self.spill_session_id.as_deref())
        else {
            return Ok(());
        };
        let spilled = hsm_agent_transport::spill_tool_result(
            Arc::clone(store),
            session_id,
            turn,
            call_id,
            &output.result,
            self.spill_preview_bytes,
        )
        .await
        .map_err(|error| {
            format!(
                "governed oversized tool-result spill failed after execution; reconciliation may be required: {error}"
            )
        })?;
        if spilled.locator.is_empty() {
            return Ok(());
        }
        output.result = spilled.model_text();
        let spill_metadata = json!({
            "schema": "company_os.agent_tool_result_spill.v1",
            "locator": spilled.locator,
            "byte_size": spilled.byte_size,
            "content_digest": spilled.content_digest,
            "preview_bytes": self.spill_preview_bytes,
        });
        match output.metadata.take() {
            Some(Value::Object(mut object)) => {
                object.insert("spill".into(), spill_metadata);
                output.metadata = Some(Value::Object(object));
            }
            Some(existing) => {
                output.metadata = Some(json!({
                    "tool_metadata": existing,
                    "spill": spill_metadata,
                }));
            }
            None => {
                output.metadata = Some(json!({"spill": spill_metadata}));
            }
        }
        Ok(())
    }

    async fn execute_inner(&mut self, call: ToolCall) -> ToolCallResult {
        let start = Instant::now();
        let timestamp = chrono::Utc::now();
        let boundary_denial = if self.credential_boundary.is_none() {
            Some("credential boundary configuration is invalid".to_owned())
        } else if self.credential_boundary_permitted(&call.name) {
            None
        } else {
            Some("credential boundary denied model tool".to_owned())
        };
        if let Some(reason) = boundary_denial {
            self.record_credential_boundary_refusal(&call.name, &reason)
                .await;
            return ToolCallResult {
                call,
                output: ToolOutput::error(reason)
                    .with_metadata(json!({"reason_code": "credential_boundary_tool_denied"})),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }
        if let Err(error) = super::company_os_tools::validate_company_tool_params_before_checkpoint(
            &call.name,
            &call.parameters,
        ) {
            return ToolCallResult {
                call,
                output: ToolOutput::error(format!(
                    "tool parameters were rejected before private checkpointing: {error}"
                )),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }
        let active_certificate = self
            .shared
            .active_certificate
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let provisional_deadline = start + self.timeout;
        let effective_timeout = if let Some(certificate_id) = active_certificate.as_deref() {
            let max_execution_secs = match tokio::time::timeout_at(
                provisional_deadline,
                self.shared.seb.execution_limit_secs(certificate_id),
            )
            .await
            {
                Ok(Ok(limit)) => limit,
                Ok(Err(error)) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(format!("SEB denied: {error}")),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
                Err(_) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(
                            "whole-call deadline expired while reading SEB execution limit",
                        ),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            };
            if max_execution_secs == 0 {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(
                        "SEB denied: certificate execution limit is zero; execution did not begin",
                    ),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
            self.timeout.min(Duration::from_secs(max_execution_secs))
        } else {
            self.timeout
        };
        let deadline = start + effective_timeout;
        let telemetry_parameters = redacted_tool_parameters(&call.name, &call.parameters);

        let env_merged: Option<crate::harness::HarnessRunEnvelope> = call
            .harness_run
            .clone()
            .or_else(|| self.harness_context.clone());
        let envelope = env_merged.as_ref();
        let principal = envelope
            .and_then(|envelope| envelope.principal.clone())
            .or_else(super::company_os_tools::scope_principal);
        let harness_correlation_id = envelope
            .and_then(|e| e.run.correlation_id.clone())
            .unwrap_or_default();
        let span = crate::harness::tool_execution_span(&call.name, envelope);
        let _span_guard = span.enter();

        let suspension_decision =
            crate::company_os::model_gateway::active_agent_suspension_decision().await;
        let firewall_decision = ToolPolicyDecision::compose(
            suspension_decision
                .into_iter()
                .chain(crate::company_os::model_gateway::active_tool_policy_decision(&call.name))
                .chain(std::iter::once(
                    self.gate.decision_for_tool(&call.name, envelope),
                )),
        );
        if firewall_decision.disposition == ToolPolicyDisposition::Deny {
            let reason = firewall_decision
                .decisive_evidence()
                .into_iter()
                .map(|evidence| evidence.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            crate::harness::record_policy_result(&span, false, Some(&reason));
            warn!(target: "hsm_tool_firewall", tool = %call.name, %reason, "blocked");
            if let Some(ref trail) = self.audit_trail {
                match tokio::time::timeout_at(
                    deadline,
                    trail.append_tool_denied(&call.name, &reason),
                )
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        warn!("task trail append tool_denied failed: {}", error);
                    }
                    Err(_) => {
                        warn!("task trail append tool_denied exceeded whole-call deadline");
                    }
                }
            }
            return ToolCallResult {
                call,
                output: ToolOutput::error(format!("Tool blocked by policy: {reason}"))
                    .with_metadata(json!({"tool_policy": firewall_decision})),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }
        let resolved_tool_policy;
        crate::harness::record_policy_result(&span, true, None);

        if self.principal_scope_enforcement {
            if let Some(reason) =
                principal_scope_denial(&call.name, &call.parameters, principal.as_ref())
            {
                crate::harness::record_policy_result(&span, false, Some(&reason));
                warn!(target: "hsm_tool_firewall", tool = %call.name, %reason, "blocked by principal scope");
                if let Some(ref trail) = self.audit_trail {
                    match tokio::time::timeout_at(
                        deadline,
                        trail.append_tool_denied(&call.name, &reason),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            warn!("task trail append tool_denied failed: {}", error);
                        }
                        Err(_) => {
                            warn!("task trail append tool_denied exceeded whole-call deadline");
                        }
                    }
                }
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(reason),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        }

        if should_enforce_strict_flow(&call) {
            if let Some(reason) = strict_flow_violation(&call) {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(reason),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        }

        let runtime_preflight =
            match tokio::time::timeout_at(deadline, self.runtime_research_preflight(&call)).await {
                Ok(Ok(preflight)) => preflight,
                Err(_) => {
                    return ToolCallResult {
                        call: call.clone(),
                        output: ToolOutput::error(format!(
                            "Tool '{}' timed out after {} ms before execution began",
                            call.name,
                            effective_timeout.as_millis()
                        )),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
                Ok(Err(reason)) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(reason),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            };

        // Resume decisions must precede mutation evidence, budget reservation,
        // and execution. A completed side effect is an immutable result, not a
        // fresh mutation that may consume budget while being replayed.
        if let Some(scope) = match self.private_tool_cycle_call(&call.call_id) {
            Ok(scope) => scope,
            Err(error) => {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(error),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        } {
            let records = match tokio::time::timeout_at(deadline, scope.load()).await {
                Ok(Ok(rows)) => rows.into_iter().map(|row| row.record).collect::<Vec<_>>(),
                Ok(Err(error)) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(format!(
                            "private tool-cycle recovery load failed; execution did not begin: {error}"
                        )),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
                Err(_) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(
                            "private tool-cycle recovery load timed out; execution did not begin",
                        ),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            };
            if !records.is_empty() {
                let plan = match crate::company_os::tool_cycle_resume::plan_resume(
                    scope.key(),
                    &records,
                ) {
                    Ok(plan) => plan,
                    Err(error) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(format!(
                                "private tool-cycle journal is corrupt; execution did not begin: {error:?}"
                            )),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                };
                let decision = plan.calls.iter().find(|decision| match decision {
                    crate::company_os::tool_cycle_resume::CallDecision::ReuseCompletedResult { call_id }
                    | crate::company_os::tool_cycle_resume::CallDecision::ReExecuteSafe { call_id }
                    | crate::company_os::tool_cycle_resume::CallDecision::RequiresReconciliation { call_id }
                    | crate::company_os::tool_cycle_resume::CallDecision::ExecuteFresh { call_id } => call_id == &call.call_id,
                });
                if let Some(
                    crate::company_os::tool_cycle_resume::CallDecision::ReuseCompletedResult {
                        ..
                    },
                ) = decision
                {
                    let stored = records.iter().rev().find_map(|record| match record {
                        crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                            call_id,
                            output,
                            ..
                        } if call_id == &call.call_id => Some(output.clone()),
                        _ => None,
                    });
                    let mut output = match stored
                        .and_then(|value| serde_json::from_value::<ToolOutput>(value).ok())
                    {
                        Some(output) => output,
                        None => {
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(
                                    "private completed tool result is corrupt; execution did not begin",
                                ),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                    };
                    if let Err(error) = self
                        .apply_governed_spill(&mut output, scope.key().turn, &call.call_id)
                        .await
                    {
                        output = receipt_failure_after_execution(&output, &error);
                    }
                    return ToolCallResult {
                        call,
                        output,
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
                if matches!(decision, Some(crate::company_os::tool_cycle_resume::CallDecision::RequiresReconciliation { .. })) {
                    return ToolCallResult { call, output: ToolOutput::error("private tool-cycle resume requires reconciliation for an unfinished destructive claim; execution did not begin"), duration_ms: start.elapsed().as_millis() as u64, timestamp };
                }
            }
        }

        let mutation_evidence = if runtime_preflight.effect.is_mutating() {
            match self.mutation_evidence_dirs() {
                Ok(dirs) => {
                    if let Err(reason) = validate_receipt_destination(&dirs.receipt) {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(reason),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                    Some(dirs)
                }
                Err(reason) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(reason),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            }
        } else {
            None
        };
        let receipt_dir = mutation_evidence
            .as_ref()
            .map(|evidence| evidence.receipt.clone())
            .or_else(|| {
                self.config_value("HSM_HARNESS_TOOL_CHECKPOINT_DIR")
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });

        let reputation_gate = if crate::company_os::reputation_v1::tool_shadow_enabled() {
            let subject = self.tools.get(&call.name).and_then(|tool| {
                crate::company_os::reputation_v1::ReputationSubject::tool(
                    "hsm",
                    &call.name,
                    &tool.descriptor().version,
                )
            });
            if let Some(subject) = subject {
                match tokio::time::timeout_at(
                    deadline,
                    crate::company_os::reputation_v1::query(&subject),
                )
                .await
                {
                    Ok(observation) => Some(observation),
                    Err(_) => Some(crate::company_os::reputation_v1::unavailable(
                        subject,
                        format!(
                            "reputation preflight exceeded {} ms",
                            effective_timeout.as_millis()
                        ),
                    )),
                }
            } else {
                None
            }
        } else {
            None
        };

        // Reputation remains advisory for read-only calls, but a low or
        // unavailable tool decision must flow into the existing approval gate
        // before a consequential effect can execute.  The gate is feature
        // flagged so operators can roll out the policy without changing the
        // canonical receipt path.
        let low_reputation = crate::company_os::reputation_v1::reputation_tool_gate_enabled()
            && !matches!(
                runtime_preflight.effect,
                RuntimeToolEffect::ReadOnly | RuntimeToolEffect::NetworkRequest
            )
            && reputation_gate
                .as_ref()
                .is_some_and(|decision| decision.requires_review());
        if let Some(reason) =
            apple_container_sandbox_policy(&call.name, runtime_preflight.effect, low_reputation)
        {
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

        // Reject calls that already violate their active certificate before
        // asking an operator to approve them. Approval may wait for minutes;
        // an invalid destination, tool, or binding is deterministic and must
        // fail fast. The same certificate is verified again after approval so
        // a wait cannot turn stale authority into executable authority.
        if let Some(certificate_id) = active_certificate.as_deref() {
            if let Err(reason) = self
                .verify_active_certificate_for_call(
                    certificate_id,
                    &call,
                    &runtime_preflight,
                    deadline,
                )
                .await
            {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(reason),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        }

        {
            let list_str = self
                .config_value("HSM_TOOL_APPROVAL_LIST")
                .unwrap_or_default();
            let set: HashSet<String> = list_str
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let approval_required_by_reputation = low_reputation;
            let approval_required_by_descriptor = matches!(
                runtime_preflight.approval_policy.as_str(),
                "required" | "always"
            );
            let approval_required_by_effect =
                approval_required_for_effect(runtime_preflight.effect);
            // Inside a Company run, a mutating effect of a run that has read
            // untrusted content prompts. The ledger read happens only for a
            // gated effect, and fails closed: an unreadable ledger prompts.
            let approval_required_by_taint = match crate::company_os::model_gateway::peek_active() {
                Some(gateway) if taint_gated_effect(runtime_preflight.effect) => {
                    match tokio::time::timeout_at(
                        deadline,
                        crate::company_os::run_untrusted_ingest::run_is_tainted(
                            &gateway.pool,
                            gateway.company_id,
                            gateway.run_id,
                        ),
                    )
                    .await
                    {
                        Ok(Ok(tainted)) => tainted,
                        Ok(Err(error)) => {
                            tracing::warn!(
                                run_id = %gateway.run_id,
                                %error,
                                "untrusted-input ledger read failed; prompting"
                            );
                            true
                        }
                        Err(_) => true,
                    }
                }
                _ => false,
            };
            let task_scope = lock_unpoisoned(&self.shared.task_state)
                .as_ref()
                .map(|state| {
                    json!({
                        "task_id": state.task_id,
                        "agent_id": state.agent_id,
                    })
                });
            let approval_scope = json!({
                "harness": envelope,
                "task": task_scope,
                "derived_high_stakes_effect_gate": approval_required_by_effect,
                "effect": runtime_preflight.effect.as_str(),
            });
            let key = approval_identity(
                &call,
                Some(&approval_scope),
                Some(&runtime_preflight.descriptor_hash),
            );
            let approval_signals = ApprovalPolicySignals {
                descriptor: approval_required_by_descriptor,
                high_stakes_effect: approval_required_by_effect,
                configured_tool: !set.is_empty() && set.contains(&call.name),
                low_reputation: approval_required_by_reputation,
                tainted_session: approval_required_by_taint,
            };
            let approval = match self.admitted_operator_baseline(&call) {
                Some(scope) => approval_policy_decision_with_operator_admission(
                    approval_signals,
                    &key,
                    Some(scope),
                ),
                None => match self.admitted_operator_runtime(&call) {
                    Some(scope) => approval_policy_decision_with_fixed_operator(
                        approval_signals,
                        &key,
                        Some(scope),
                        "tool_registry.operator_macos_runtime_integration",
                    ),
                    None => approval_policy_decision(approval_signals, &key),
                },
            };
            let approval_decision =
                ToolPolicyDecision::compose([firewall_decision.clone(), approval]);
            if approval_decision.disposition == ToolPolicyDisposition::Deny {
                let reason = approval_decision
                    .decisive_evidence()
                    .into_iter()
                    .map(|evidence| evidence.detail.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(format!(
                        "Tool denied by composed approval policy: {reason}"
                    )),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
            if approval_decision.disposition == ToolPolicyDisposition::Prompt {
                let _approval_wait_lease = ApprovalWaitLease::acquire(self.shared.clone());
                let appr = crate::harness::ApprovalService::from_env();
                let reputation_summary = reputation_gate
                    .as_ref()
                    .map(|decision| {
                        format!(
                            " reputation_shadow={} score={}",
                            format!("{:?}", decision.would_route).to_ascii_lowercase(),
                            decision
                                .combined_score
                                .map(|s| format!("{s:.2}"))
                                .unwrap_or_else(|| "unavailable".to_string())
                        )
                    })
                    .unwrap_or_default();
                let summary = crate::harness::redact_secrets(&format!(
                    "tool={} params={}{}",
                    call.name, telemetry_parameters, reputation_summary
                ));
                if let Some(gateway) = crate::company_os::model_gateway::peek_active() {
                    // A Company run records the request in its tenant's approval
                    // ledger and returns at once: a separate human decides it and
                    // the identical call retries (company_os::tool_call_approvals).
                    // Nothing polls, and no approval is shared across tenants.
                    use crate::company_os::tool_call_approvals::ToolCallApproval;
                    let admitted = tokio::time::timeout_at(
                        deadline,
                        crate::company_os::tool_call_approvals::admit_tool_call_with_params(
                            &gateway.pool,
                            gateway.company_id,
                            gateway.run_id,
                            gateway.task_id,
                            &key,
                            &call.name,
                            Some(&call.parameters),
                            &summary,
                        ),
                    )
                    .await;
                    match admitted {
                        Ok(Ok(ToolCallApproval::Allowed { .. })) => {
                            resolved_tool_policy =
                                approval_decision.clone().resolve_prompt_with_approval(
                                    "tool_registry.human_approval",
                                    "human_approval_allowed",
                                    "a separate human approved this exact tool request once",
                                    Some(key.clone()),
                                );
                        }
                        Ok(Ok(ToolCallApproval::Rejected {
                            approval_request_id,
                            ..
                        })) => {
                            let denied = ToolPolicyDecision::compose([
                                approval_decision.clone(),
                                ToolPolicyDecision::deny(
                                    "tool_registry.human_approval",
                                    "human_approval_denied",
                                    "a human rejected this exact tool request",
                                ),
                            ]);
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(format!(
                                    "Tool denied: a human rejected this exact call \
                                     (approval_request_id={approval_request_id})"
                                ))
                                .with_metadata(json!({"tool_policy": denied})),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                        Ok(Ok(ToolCallApproval::Pending {
                            approval_request_id,
                        })) => {
                            crate::runtime_control::mark_tool_activity(
                                &call.name,
                                &call.call_id,
                                "paused_approval",
                            );
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(format!(
                                    "approval pending (approval_request_id={approval_request_id} \
                                     approval_key={key}): a separate human must approve this exact \
                                     call; retry the identical call after the decision"
                                ))
                                .with_metadata(json!({
                                    "tool_policy": approval_decision,
                                    "approval_request_id": approval_request_id,
                                })),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                        Ok(Err(error)) => {
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(format!(
                                    "Tool not run: the approval ledger is unavailable ({error})"
                                ))
                                .with_metadata(json!({"tool_policy": approval_decision})),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                        Err(_) => {
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(format!(
                                    "Tool not run: the approval ledger did not answer within the \
                                     {} ms whole-call deadline",
                                    effective_timeout.as_millis()
                                ))
                                .with_metadata(json!({"tool_policy": approval_decision})),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                    }
                } else {
                    let approval_wait_ms = self
                        .config_value("HSM_TOOL_APPROVAL_WAIT_MS")
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(120_000)
                        .min(30 * 60 * 1000);
                    let approval_poll_ms = self
                        .config_value("HSM_TOOL_APPROVAL_POLL_MS")
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(1_500)
                        .clamp(1, 30_000);
                    let paused_execution_id = uuid::Uuid::new_v4().to_string();
                    let mut first_pause_emitted = false;
                    let wait_deadline = Instant::now() + Duration::from_millis(approval_wait_ms);

                    loop {
                        match self
                            .evaluate_approval(&appr, &key, &summary, deadline)
                            .await
                        {
                            Ok(crate::harness::ApprovalOutcome::Allow) => {
                                resolved_tool_policy =
                                    approval_decision.clone().resolve_prompt_with_approval(
                                        "tool_registry.human_approval",
                                        "human_approval_allowed",
                                        "the approval store allowed this exact tool request",
                                        Some(key.clone()),
                                    );
                                if first_pause_emitted {
                                    crate::runtime_control::mark_tool_activity(
                                        &call.name,
                                        &call.call_id,
                                        "resumed_approval",
                                    );
                                }
                                break;
                            }
                            Ok(crate::harness::ApprovalOutcome::Deny) => {
                                let denied = ToolPolicyDecision::compose([
                                    approval_decision.clone(),
                                    ToolPolicyDecision::deny(
                                        "tool_registry.human_approval",
                                        "human_approval_denied",
                                        "the approval store denied this exact tool request",
                                    ),
                                ]);
                                return ToolCallResult {
                                    call,
                                    output: ToolOutput::error(
                                        "Tool denied by approval store".to_string(),
                                    )
                                    .with_metadata(json!({"tool_policy": denied})),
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
                                }
                                if approval_wait_ms == 0
                                    || Instant::now() >= wait_deadline
                                    || Instant::now() >= deadline
                                {
                                    return ToolCallResult {
                                        call,
                                        output: ToolOutput::error(format!(
                                        "approval pending (execution_id={} approval_key={}): {}",
                                        paused_execution_id, key, err
                                    ))
                                        .with_metadata(json!({"tool_policy": approval_decision})),
                                        duration_ms: start.elapsed().as_millis() as u64,
                                        timestamp,
                                    };
                                }
                                if tokio::time::timeout_at(
                                    deadline.min(wait_deadline),
                                    sleep(Duration::from_millis(approval_poll_ms)),
                                )
                                .await
                                .is_err()
                                {
                                    return ToolCallResult {
                                        call,
                                        output: ToolOutput::error(format!(
                                        "approval timed out within the {} ms whole-call deadline",
                                        effective_timeout.as_millis()
                                    ))
                                        .with_metadata(json!({"tool_policy": approval_decision})),
                                        duration_ms: start.elapsed().as_millis() as u64,
                                        timestamp,
                                    };
                                }
                            }
                        }
                    }
                }
            } else {
                resolved_tool_policy = approval_decision;
            }
        }

        // Human approval must never hold the mutation serializer. Once approval
        // resolves, serialize authority verification, execution, and accounting.
        let shared = self.shared.clone();
        let _mutation_execution = if runtime_preflight.effect.is_mutating() {
            match tokio::time::timeout_at(deadline, shared.mutation_execution.lock()).await {
                Ok(guard) => Some(guard),
                Err(_) => {
                    return ToolCallResult {
                        call: call.clone(),
                        output: ToolOutput::error(format!(
                            "Tool '{}' timed out after {} ms waiting for mutation authorization; execution did not begin",
                            call.name,
                            effective_timeout.as_millis()
                        )),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            }
        } else {
            None
        };
        let _env_mutation_execution = if call.name.eq_ignore_ascii_case("env")
            && call.parameters.get("set").is_some_and(Value::is_object)
        {
            match tokio::time::timeout_at(deadline, ENV_MUTATION_EXECUTION.lock()).await {
                Ok(guard) => Some(guard),
                Err(_) => {
                    return ToolCallResult {
                        call: call.clone(),
                        output: ToolOutput::error(format!(
                            "Tool '{}' timed out after {} ms waiting for process-global environment mutation authorization; execution did not begin",
                            call.name,
                            effective_timeout.as_millis()
                        )),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            }
        } else {
            None
        };

        let revalidated_firewall = ToolPolicyDecision::compose(
            crate::company_os::model_gateway::active_tool_policy_decision(&call.name)
                .into_iter()
                .chain(std::iter::once(
                    self.gate.decision_for_tool(&call.name, envelope),
                )),
        );
        if revalidated_firewall.disposition == ToolPolicyDisposition::Deny {
            let reason = revalidated_firewall
                .decisive_evidence()
                .into_iter()
                .map(|evidence| evidence.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return ToolCallResult {
                call,
                output: ToolOutput::error(format!(
                    "Tool authority changed while awaiting approval: {reason}"
                ))
                .with_metadata(json!({"tool_policy": revalidated_firewall})),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }

        if runtime_preflight.effect.is_mutating()
            && lock_unpoisoned(&self.shared.task_state)
                .as_ref()
                .is_some_and(|state| state.mutation_budget_exhausted())
        {
            return ToolCallResult {
                call,
                output: ToolOutput::error("Task mutation budget exhausted before execution"),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }

        // ── SEB: revalidate after any approval wait and immediately before
        // checkpointing or execution. This closes the authority-change window
        // without making an invalid call wait for human approval first.
        if let Some(certificate_id) = active_certificate.as_deref() {
            if let Err(reason) = self
                .verify_active_certificate_for_call(
                    certificate_id,
                    &call,
                    &runtime_preflight,
                    deadline,
                )
                .await
            {
                return ToolCallResult {
                    call,
                    output: ToolOutput::error(reason),
                    duration_ms: start.elapsed().as_millis() as u64,
                    timestamp,
                };
            }
        }

        // A read receipt is freshness evidence, not a cached permission. Run
        // this after any approval wait and authority revalidation, but before
        // checkpoints, budget reservations, destructive claims, or mutation.
        if let Err(error) = crate::company_os::pre_write_guardrails::validate_active_tool_pre_write(
            &call.name,
            &call.parameters,
        ) {
            crate::company_os::pre_write_guardrails::record_active_revision_refusal(
                "pre_write_guard_refused",
                &error,
            )
            .await;
            return ToolCallResult {
                call,
                output: ToolOutput::error(format!(
                    "pre-write guardrail refused execution: {error}"
                )),
                duration_ms: start.elapsed().as_millis() as u64,
                timestamp,
            };
        }

        // ── Checkpoint: save state before mutating tools ──
        let is_mutating =
            runtime_preflight.requires_checkpoint || runtime_preflight.effect.is_mutating();
        let mut pre_checkpoint = None;
        if is_mutating {
            if let Some(evidence) = mutation_evidence.as_ref() {
                let d = evidence.checkpoint.clone();
                let task_state = lock_unpoisoned(&self.shared.task_state).clone();
                let binding = json!({
                        "registry_scope_id": self.shared.registry_scope_id,
                        "task_key": task_state.as_ref().map(|state| &state.task_id),
                        "call_id": call.call_id,
                        "idempotency_digest": idempotency_digest(call.idempotency_key.as_deref()),
                });
                let binding_bytes = serde_json::to_vec(&super::canonicalize_json(&binding))
                    .expect("checkpoint binding is JSON serializable");
                let checkpoint_id = format!("tool_{:x}", Sha256::digest(binding_bytes));
                let params_redacted = crate::harness::redact_secrets(
                    &serde_json::to_string(&telemetry_parameters).unwrap_or_else(|_| "{}".into()),
                );
                let checkpoint = crate::harness::tool_checkpoint::ExecutionCheckpoint {
                    id: checkpoint_id,
                    timestamp_ms: crate::harness::seb::now_millis(),
                    agent_id: task_state.as_ref().map(|s| s.agent_id.to_string()),
                    task_key: task_state.as_ref().map(|s| s.task_id.clone()),
                    sandbox_mode: "workspace".into(),
                    modified_files: task_state
                        .as_ref()
                        .map(|s| s.files_modified.clone())
                        .unwrap_or_default(),
                    tool_calls: vec![serde_json::json!({
                        "tool": call.name,
                            "params_redacted": params_redacted,
                            "call_id": call.call_id,
                            "idempotency_digest": idempotency_digest(call.idempotency_key.as_deref()),
                    })],
                    state: binding,
                };
                match tokio::time::timeout_at(
                    deadline,
                    crate::harness::tool_checkpoint::save_execution_checkpoint(&d, &checkpoint),
                )
                .await
                {
                    Ok(Ok(())) => pre_checkpoint = Some(checkpoint),
                    Ok(Err(error)) => {
                        warn!(target: "hsm.checkpoint", "required save failed: {}", error);
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(format!(
                                "required pre-mutation checkpoint failed; execution did not begin: {error}"
                            )),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                    Err(_) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(
                                "required pre-mutation checkpoint timed out; execution did not begin",
                            ),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                }
            }
        }

        if is_mutating {
            if let Some(ref cert_id) = active_certificate {
                match tokio::time::timeout_at(deadline, self.shared.seb.record_mutation(cert_id))
                    .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(format!(
                                "SEB mutation-budget reservation failed before execution: {error}"
                            )),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                    Err(_) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(
                                "SEB mutation-budget reservation timed out before execution",
                            ),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                }
            }
            if let Some(state) = lock_unpoisoned(&self.shared.task_state).as_mut() {
                state.record_mutation();
            }
        }
        let mut execution_succeeded = false;
        let mut output = if let Some(tool) = self.tools.get(&call.name) {
            let private_tool_cycle = match self.private_tool_cycle_call(&call.call_id) {
                Ok(scope) => scope,
                Err(error) => {
                    return ToolCallResult {
                        call,
                        output: ToolOutput::error(error),
                        duration_ms: start.elapsed().as_millis() as u64,
                        timestamp,
                    };
                }
            };
            if let Some(scope) = private_tool_cycle.as_ref() {
                let existing = match tokio::time::timeout_at(deadline, scope.load()).await {
                    Ok(Ok(rows)) => rows,
                    Ok(Err(error)) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(format!(
                                "private tool-cycle recovery load failed; execution did not begin: {error}"
                            )),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                    Err(_) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(
                                "private tool-cycle recovery load timed out; execution did not begin",
                            ),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                };
                if !existing.is_empty() {
                    let records = existing
                        .iter()
                        .map(|row| row.record.clone())
                        .collect::<Vec<_>>();
                    let plan =
                        crate::company_os::tool_cycle_resume::plan_resume(scope.key(), &records)
                            .map_err(|error| {
                                format!("private tool-cycle journal is corrupt: {error:?}")
                            });
                    let plan = match plan {
                        Ok(plan) => plan,
                        Err(error) => {
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(format!(
                                    "{error}; execution did not begin"
                                )),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                    };
                    let decision = plan.calls.iter().find(|decision| match decision {
                        crate::company_os::tool_cycle_resume::CallDecision::ReuseCompletedResult { call_id }
                        | crate::company_os::tool_cycle_resume::CallDecision::ReExecuteSafe { call_id }
                        | crate::company_os::tool_cycle_resume::CallDecision::RequiresReconciliation { call_id }
                        | crate::company_os::tool_cycle_resume::CallDecision::ExecuteFresh { call_id } => {
                            call_id == &call.call_id
                        }
                    });
                    match decision {
                        Some(crate::company_os::tool_cycle_resume::CallDecision::ReuseCompletedResult { .. }) => {
                            let stored = records.iter().rev().find_map(|record| match record {
                                crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult { call_id, output, .. }
                                    if call_id == &call.call_id => Some(output.clone()),
                                _ => None,
                            });
                            let output = match stored
                                .ok_or_else(|| "completed resume decision has no stored result".to_string())
                                .and_then(|stored| serde_json::from_value::<ToolOutput>(stored).map_err(|error| error.to_string()))
                            {
                                Ok(output) => output,
                                Err(error) => {
                                    return ToolCallResult {
                                        call,
                                        output: ToolOutput::error(format!(
                                            "private completed tool result is corrupt; execution did not begin: {error}"
                                        )),
                                        duration_ms: start.elapsed().as_millis() as u64,
                                        timestamp,
                                    };
                                }
                            };
                            return ToolCallResult {
                                call,
                                output,
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                        Some(crate::company_os::tool_cycle_resume::CallDecision::RequiresReconciliation { .. }) => {
                            return ToolCallResult {
                                call,
                                output: ToolOutput::error(
                                    "private tool-cycle resume requires reconciliation for an unfinished destructive claim; execution did not begin",
                                ),
                                duration_ms: start.elapsed().as_millis() as u64,
                                timestamp,
                            };
                        }
                        Some(crate::company_os::tool_cycle_resume::CallDecision::ReExecuteSafe { .. })
                        | Some(crate::company_os::tool_cycle_resume::CallDecision::ExecuteFresh { .. })
                        | None => {}
                    }
                }
                let assistant_call =
                    crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                        key: scope.key().clone(),
                        call_id: call.call_id.clone(),
                        tool_name: call.name.clone(),
                        arguments: call.parameters.clone(),
                    };
                let claim = crate::company_os::tool_cycle_resume::CheckpointRecord::ToolClaim {
                    key: scope.key().clone(),
                    call_id: call.call_id.clone(),
                    destructive: runtime_preflight.effect.is_mutating(),
                };
                let persist = async {
                    scope.append(&assistant_call).await?;
                    scope.append(&claim).await?;
                    anyhow::Ok(())
                };
                match tokio::time::timeout_at(deadline, persist).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(format!(
                                "required private tool-cycle checkpoint failed; execution did not begin: {error}"
                            )),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                    Err(_) => {
                        return ToolCallResult {
                            call,
                            output: ToolOutput::error(
                                "required private tool-cycle checkpoint timed out; execution did not begin",
                            ),
                            duration_ms: start.elapsed().as_millis() as u64,
                            timestamp,
                        };
                    }
                }
            }
            debug!(
                tool = %call.name,
                params = %telemetry_parameters,
                "Executing tool"
            );

            let max_retry = self
                .config_value("HSM_TOOL_RETRY_MAX")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0)
                .min(8);
            let backoff_ms = self
                .config_value("HSM_TOOL_RETRY_MS")
                .and_then(|s| s.parse().ok())
                .unwrap_or(400)
                .min(30_000);

            let exec_params = super::company_os_tools::prepare_company_tool_params(
                &call.name,
                call.parameters.clone(),
            );
            let execution_context = private_tool_cycle
                .clone()
                .map(|scope| super::ToolExecutionContext::for_company_call(scope, &call.call_id))
                .unwrap_or_default();
            let timeout_output = || {
                ToolOutput::error(format!(
                    "Tool '{}' timed out after {} ms after execution started; outcome is unknown and cancellation is cooperative, so it must not be replayed implicitly",
                    call.name,
                    effective_timeout.as_millis()
                ))
            };
            let mut timed_out = false;
            let mut result = match tokio::time::timeout_at(
                deadline,
                tool.execute_with_context(exec_params.clone(), &execution_context),
            )
            .await
            {
                Ok(output) => output,
                Err(_) => {
                    timed_out = true;
                    timeout_output()
                }
            };
            let mut retries = 0u32;
            while !timed_out
                && runtime_preflight.effect == RuntimeToolEffect::ReadOnly
                && !result.success
                && retries < max_retry
                && transient_tool_failure(&result)
            {
                retries += 1;
                if tokio::time::timeout_at(
                    deadline,
                    tokio::time::sleep(Duration::from_millis(backoff_ms)),
                )
                .await
                .is_err()
                {
                    result = timeout_output();
                    break;
                }
                result = match tokio::time::timeout_at(
                    deadline,
                    tool.execute_with_context(exec_params.clone(), &execution_context),
                )
                .await
                {
                    Ok(output) => output,
                    Err(_) => {
                        timed_out = true;
                        timeout_output()
                    }
                };
            }

            let raw_execution_succeeded = result.success;
            if raw_execution_succeeded {
                if let Some(schema) = tool.descriptor().output_schema {
                    let contract_error = match result.data.as_ref() {
                        Some(data) => validate_structured_output(&schema, data, "$"),
                        None => Err("structured data is missing".into()),
                    };
                    if let Err(error) = contract_error {
                        result.success = false;
                        result.error = Some(if runtime_preflight.effect.is_mutating() {
                            format!(
                                "tool output contract mismatch after side effect completed or outcome became unknown; do not replay: {error}"
                            )
                        } else {
                            format!("tool output schema mismatch: {error}")
                        });
                    }
                }
            }

            execution_succeeded = if runtime_preflight.effect.is_mutating() {
                raw_execution_succeeded
            } else {
                result.success
            };

            if let Some(scope) = private_tool_cycle.as_ref() {
                let status = if raw_execution_succeeded && result.success {
                    "succeeded"
                } else if raw_execution_succeeded {
                    "completed_with_contract_error"
                } else if timed_out && runtime_preflight.effect.is_mutating() {
                    "ambiguous_after_mutation_timeout"
                } else {
                    "failed"
                };
                let record = match serde_json::to_value(&result) {
                    Ok(output) => {
                        crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                            key: scope.key().clone(),
                            call_id: call.call_id.clone(),
                            tool_name: call.name.clone(),
                            status: status.into(),
                            duration_ms: start.elapsed().as_millis() as u64,
                            output,
                        }
                    }
                    Err(error) => {
                        result = receipt_failure_after_execution(
                            &result,
                            &format!(
                                "private tool-cycle result serialization failed after tool execution; reconciliation is required: {error}"
                            ),
                        );
                        crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                            key: scope.key().clone(),
                            call_id: call.call_id.clone(),
                            tool_name: call.name.clone(),
                            status: "result_serialization_failed".into(),
                            duration_ms: start.elapsed().as_millis() as u64,
                            output: json!({"reconciliation_required": true}),
                        }
                    }
                };
                match tokio::time::timeout_at(deadline, scope.append(&record)).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        result = receipt_failure_after_execution(
                            &result,
                            &format!(
                                "required private tool-cycle result failed after execution; outcome is non-replayable pending reconciliation: {error}"
                            ),
                        );
                    }
                    Err(_) => {
                        result = receipt_failure_after_execution(
                            &result,
                            "required private tool-cycle result timed out after execution; outcome is non-replayable pending reconciliation",
                        );
                    }
                }
            }

            if let Some(d) = receipt_dir.as_deref() {
                let params_txt = crate::harness::redact_secrets(
                    &serde_json::to_string(&telemetry_parameters).unwrap_or_else(|_| "{}".into()),
                );
                let row = serde_json::json!({
                        "ts": timestamp.to_rfc3339(),
                        "tool": call.name,
                        "call_id": call.call_id,
                        "idempotency_digest": idempotency_digest(call.idempotency_key.as_deref()),
                    "correlation_id": harness_correlation_id,
                        "success": result.success,
                        "side_effect_completed": runtime_preflight.effect.is_mutating() && raw_execution_succeeded,
                    "params_redacted": params_txt,
                    "error": result.error.as_ref().map(|e| crate::harness::redact_secrets(e)),
                });
                match tokio::time::timeout_at(deadline, self.shared.checkpoint_log.lock()).await {
                    Ok(_checkpoint_log) => match tokio::time::timeout_at(
                        deadline,
                        crate::harness::append_tool_checkpoint(d, &row),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            warn!(target: "hsm.tool.checkpoint", "append failed: {}", error);
                            result = receipt_failure_after_execution(
                                &result,
                                &format!(
                                    "canonical post-attempt receipt failed after tool execution: {error}"
                                ),
                            );
                        }
                        Err(_) => {
                            result = receipt_failure_after_execution(
                                &result,
                                "canonical post-attempt receipt timed out after tool execution",
                            );
                        }
                    },
                    Err(_) => {
                        result = receipt_failure_after_execution(
                            &result,
                            "canonical post-attempt receipt timed out waiting for writer",
                        );
                    }
                }
            }

            // DeepSeek-Harness-style spill is deliberately downstream of the
            // private tool-cycle result and public receipt writes. The full
            // result is therefore durable before the model sees a bounded
            // preview; a store failure is surfaced as a post-attempt failure
            // so an already-executed effect remains non-replayable.
            let turn = private_tool_cycle
                .as_ref()
                .map(|scope| scope.key().turn)
                .unwrap_or_default();
            if let Err(error) = self
                .apply_governed_spill(&mut result, turn, &call.call_id)
                .await
            {
                result = receipt_failure_after_execution(&result, &error);
            }

            result
        } else {
            warn!("Tool not found: {}", call.name);
            ToolOutput::error(format!("Tool '{}' not found", call.name))
        };

        if let Some(state) = lock_unpoisoned(&self.shared.task_state).as_mut() {
            state.record_tool_usage(
                &call.name,
                call.parameters.get("path").and_then(Value::as_str),
                execution_succeeded,
            );
            if execution_succeeded
                && runtime_preflight.effect == RuntimeToolEffect::FileModification
            {
                if let Some(path) = call.parameters.get("path").and_then(Value::as_str) {
                    state.record_file_modification(path);
                }
            }
        }
        self.update_stats(&call.name, output.success, start.elapsed());

        let canary_regression = lock_unpoisoned(&self.shared.canary).record_and_check(
            crate::harness::canary_detection::EvalRun {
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
            },
        );
        let mut runtime_metadata = runtime_preflight.metadata;
        if let Some(obj) = runtime_metadata.as_object_mut() {
            obj.insert("tool_policy".into(), json!(resolved_tool_policy));
            obj.insert("reputation_shadow".into(), json!(reputation_gate));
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

        // Restore only the exact checkpoint captured for this registry/task/call.
        if !execution_succeeded && is_mutating {
            if let Some(checkpoint) = pre_checkpoint.as_ref() {
                let current_task_key = lock_unpoisoned(&self.shared.task_state)
                    .as_ref()
                    .map(|state| state.task_id.clone());
                let scope_matches = checkpoint
                    .state
                    .get("registry_scope_id")
                    .and_then(Value::as_str)
                    == Some(self.shared.registry_scope_id.as_str())
                    && checkpoint.task_key == current_task_key
                    && checkpoint.state.get("call_id").and_then(Value::as_str)
                        == Some(call.call_id.as_str());
                if scope_matches {
                    info!(target: "hsm.checkpoint", checkpoint_id = %checkpoint.id, task_key = ?checkpoint.task_key, "restored exact checkpoint after failed tool '{}'", call.name);
                    if let Some(state) = lock_unpoisoned(&self.shared.task_state).as_mut() {
                        state.files_modified = checkpoint.modified_files.clone();
                    }
                } else {
                    warn!(target: "hsm.checkpoint", checkpoint_id = %checkpoint.id, "refused cross-scope checkpoint restore");
                }
            }
        }

        if !output.success {
            if let Some(err_txt) = output.error.as_deref() {
                if looks_like_auth_pause(err_txt) {
                    crate::runtime_control::mark_tool_activity(
                        &call.name,
                        &call.call_id,
                        "paused_auth",
                    );
                }
            }
        }

        ToolCallResult {
            call,
            output,
            duration_ms: start.elapsed().as_millis() as u64,
            timestamp,
        }
    }

    async fn record_credential_boundary_refusal(&self, tool_name: &str, reason: &str) {
        let span = crate::harness::tool_execution_span(tool_name, self.harness_context.as_ref());
        crate::harness::record_policy_result(&span, false, Some(reason));
        if let Some(ref trail) = self.audit_trail {
            let deadline = Instant::now() + self.timeout;
            match tokio::time::timeout_at(deadline, trail.append_tool_denied(tool_name, reason))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => warn!("task trail append tool_denied failed: {}", error),
                Err(_) => warn!("task trail append tool_denied exceeded whole-call deadline"),
            }
        }
    }

    /// Structural validation for batch children; runtime policy is enforced by [`Self::execute`].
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

        if !self.tools.contains_key(&call.name) {
            return Some(format!("tool '{}' not found", call.name));
        }
        None
    }

    /// Pi-codemode-style batch: parse params and run many tools in one round-trip.
    pub async fn execute_tools_batch_from_params(&mut self, params: Value) -> ToolOutput {
        if !self.credential_boundary_permitted(super::batch_tools::EXECUTE_TOOLS_BATCH) {
            let harness_run = self.harness_context.clone();
            return self
                .execute(ToolCall {
                    name: super::batch_tools::EXECUTE_TOOLS_BATCH.to_owned(),
                    parameters: params,
                    call_id: "credential-boundary-batch".to_owned(),
                    harness_run,
                    idempotency_key: None,
                })
                .await
                .output;
        }
        self.execute_tools_batch_inner(params, None).await
    }

    /// Company-native batch entry point. Every child gets a deterministic call
    /// identity and is bound to the provider turn before the canonical registry
    /// execution path can run it.
    pub async fn execute_tools_batch_from_agent_cycle(
        &mut self,
        cycle_id: &str,
        turn: u64,
        params: Value,
    ) -> ToolOutput {
        if cycle_id.trim().is_empty() {
            return ToolOutput::error("execute_tools_batch: blank native cycle identity");
        }
        if !self.credential_boundary_permitted(super::batch_tools::EXECUTE_TOOLS_BATCH) {
            let harness_run = self.harness_context.clone();
            return self
                .execute(ToolCall {
                    name: super::batch_tools::EXECUTE_TOOLS_BATCH.to_owned(),
                    parameters: params,
                    call_id: format!("credential-boundary-batch:{cycle_id}:{turn}"),
                    harness_run,
                    idempotency_key: None,
                })
                .await
                .output;
        }
        self.execute_tools_batch_inner(params, Some((cycle_id.to_string(), turn)))
            .await
    }

    async fn execute_tools_batch_inner(
        &mut self,
        params: Value,
        native_cycle: Option<(String, u64)>,
    ) -> ToolOutput {
        use super::batch_tools::EXECUTE_TOOLS_BATCH;

        if !self.credential_boundary_permitted(EXECUTE_TOOLS_BATCH) {
            self.record_credential_boundary_refusal(
                EXECUTE_TOOLS_BATCH,
                "credential boundary denied dynamic tool dispatch",
            )
            .await;
            return ToolOutput::error("credential boundary denied dynamic tool dispatch")
                .with_metadata(json!({"reason_code": "credential_boundary_tool_denied"}));
        }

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

        let sequential = match params.get("mode") {
            None => false,
            Some(Value::String(mode)) if mode == "parallel" => false,
            Some(Value::String(mode)) if mode == "sequential" => true,
            Some(other) => {
                return ToolOutput::error(format!(
                    "{EXECUTE_TOOLS_BATCH}: mode must be `parallel` or `sequential`, got {other}"
                ));
            }
        };

        struct Resolved {
            id: String,
            call: ToolCall,
        }

        let mut resolved: Vec<Resolved> = Vec::with_capacity(calls.len());
        for (i, entry) in calls.iter().enumerate() {
            if !entry.is_object() {
                return ToolOutput::error(format!(
                    "{EXECUTE_TOOLS_BATCH}: calls[{i}] must be an object"
                ));
            }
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
            let call_params = match entry.get("params") {
                None => {
                    return ToolOutput::error(format!(
                        "{EXECUTE_TOOLS_BATCH}: calls[{i}].params is required"
                    ));
                }
                Some(params) if params.is_object() => params.clone(),
                Some(_) => {
                    return ToolOutput::error(format!(
                        "{EXECUTE_TOOLS_BATCH}: calls[{i}].params must be an object"
                    ));
                }
            };
            let id = match entry.get("id") {
                None => format!("{tool_name}[{i}]"),
                Some(Value::String(id)) if !id.is_empty() => id.clone(),
                Some(_) => {
                    return ToolOutput::error(format!(
                        "{EXECUTE_TOOLS_BATCH}: calls[{i}].id must be a non-empty string"
                    ));
                }
            };
            let requested_idempotency_key = match entry.get("idempotency_key") {
                None => None,
                Some(Value::String(key)) if !key.is_empty() => Some(key.clone()),
                Some(_) => {
                    return ToolOutput::error(format!(
                        "{EXECUTE_TOOLS_BATCH}: calls[{i}].idempotency_key must be a non-empty string"
                    ));
                }
            };
            let (call_id, idempotency_key) = if let Some((cycle_id, turn)) = native_cycle.as_ref() {
                let call_id =
                    stable_batch_child_identity(cycle_id, *turn, i, &tool_name, &call_params);
                if let Err(error) = self.bind_private_tool_cycle_call(&call_id, *turn) {
                    return ToolOutput::error(format!(
                        "{EXECUTE_TOOLS_BATCH}: calls[{i}] private checkpoint binding failed: {error}"
                    ));
                }
                (call_id.clone(), Some(call_id))
            } else {
                (uuid::Uuid::new_v4().to_string(), requested_idempotency_key)
            };
            let call = ToolCall {
                name: tool_name.clone(),
                parameters: call_params,
                call_id,
                harness_run: self.harness_context.clone(),
                idempotency_key,
            };
            if let Some(reason) = self.preflight_tool_call(&call) {
                return ToolOutput::error(format!(
                    "{EXECUTE_TOOLS_BATCH}: calls[{i}] ({tool_name}): {reason}"
                ));
            }
            resolved.push(Resolved { id, call });
        }

        let results: Vec<Value> = if sequential {
            let mut results = Vec::with_capacity(resolved.len());
            for r in resolved {
                let full = self.execute(r.call).await;
                let ok = full.output.success;
                results.push(batch_result_value(r.id, full));
                if !ok {
                    break;
                }
            }
            results
        } else {
            let children = resolved.into_iter().map(|r| {
                let mut child_registry = self.fork_for_execution();
                async move {
                    let full = child_registry.execute(r.call).await;
                    batch_result_value(r.id, full)
                }
            });
            let results = futures::future::join_all(children).await;
            self.stats = lock_unpoisoned(&self.shared.stats).clone();
            results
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
            record_tool_stat(stats, success, duration);
        }
        if let Some(stats) = lock_unpoisoned(&self.shared.stats).get_mut(name) {
            record_tool_stat(stats, success, duration);
        }
    }

    /// Set execution timeout
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }
}

#[cfg(test)]
#[path = "registry/control_v2_checkpoint_tests.rs"]
mod control_v2_checkpoint_tests;

fn record_tool_stat(stats: &mut ToolStats, success: bool, duration: Duration) {
    stats.calls += 1;
    if success {
        stats.successes += 1;
    } else {
        stats.failures += 1;
    }
    let duration_ms = duration.as_millis() as f64;
    stats.avg_duration_ms =
        (stats.avg_duration_ms * (stats.calls - 1) as f64 + duration_ms) / stats.calls as f64;
}

fn batch_result_value(id: String, full: ToolCallResult) -> Value {
    let ok = full.output.success;
    json!({
        "id": id,
        "tool": full.call.name,
        "ok": ok,
        "result": if ok {
            full.output.result
        } else {
            full.output.error.unwrap_or_default()
        },
        "duration_ms": full.duration_ms,
    })
}

fn transient_tool_failure(output: &ToolOutput) -> bool {
    let e = output.error.as_deref().unwrap_or("").to_ascii_lowercase();
    e.contains("timeout")
        || e.contains("timed out")
        || e.contains("429")
        || e.contains("rate limit")
        || e.contains("temporar")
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
            ));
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

/// Resolve the sealed contract's disposition for one tool. A tool the contract
/// says nothing about is refused. `Prompt` means a human must be asked, which
/// an unattended execution path cannot do, so it is refused here with that
/// reason.
pub(crate) fn sealed_tool_policy_refusal(
    tool_policy: &std::collections::BTreeMap<
        String,
        company_os_core::guardrail_contract::ToolDisposition,
    >,
    tool_name: &str,
) -> Option<String> {
    use company_os_core::guardrail_contract::ToolDisposition;
    match tool_policy.get(tool_name).copied() {
        Some(ToolDisposition::Allow) => None,
        Some(ToolDisposition::Prompt) => Some(format!(
            "tool `{tool_name}` requires an attended prompt and this run cannot ask"
        )),
        Some(ToolDisposition::Deny) => Some(format!(
            "tool `{tool_name}` is denied by the admitted run contract"
        )),
        None => Some(format!(
            "tool `{tool_name}` has no disposition in the admitted run contract"
        )),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    #[should_panic(expected = "duplicate tool registration")]
    fn register_rejects_duplicate_tool_names() {
        let mut registry = ToolRegistry::new();
        let tool = std::sync::Arc::new(crate::tools::BashTool::new());
        registry.register(tool.clone());
        registry.register(tool);
    }

    #[test]
    fn sealed_tool_policy_requires_an_exact_allow_and_silence_fails_closed() {
        use company_os_core::guardrail_contract::ToolDisposition;
        use std::collections::BTreeMap;
        let mut policy = BTreeMap::new();
        policy.insert("*".to_string(), ToolDisposition::Deny);
        policy.insert("read_file".to_string(), ToolDisposition::Allow);
        policy.insert("shell".to_string(), ToolDisposition::Deny);
        policy.insert("git_push".to_string(), ToolDisposition::Prompt);
        assert_eq!(sealed_tool_policy_refusal(&policy, "read_file"), None);
        assert!(sealed_tool_policy_refusal(&policy, "unlisted")
            .unwrap()
            .contains("no disposition"));
        assert!(sealed_tool_policy_refusal(&policy, "shell")
            .unwrap()
            .contains("denied"));
        assert!(sealed_tool_policy_refusal(&policy, "git_push")
            .unwrap()
            .contains("attended prompt"));
        let silent: BTreeMap<String, ToolDisposition> = BTreeMap::new();
        assert!(sealed_tool_policy_refusal(&silent, "anything")
            .unwrap()
            .contains("no disposition"));
    }
    use super::super::tool_permissions::ToolPermissionContext;
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn configure_mutation_evidence(registry: &mut ToolRegistry) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("mutation evidence tempdir");
        let path = dir.path().to_string_lossy().into_owned();
        registry
            .test_config
            .insert("HSM_HARNESS_CHECKPOINT_DIR", path.clone());
        registry
            .test_config
            .insert("HSM_HARNESS_TOOL_CHECKPOINT_DIR", path);
        dir
    }

    fn allow_required_test_approval(registry: &mut ToolRegistry) {
        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "allow".into());
    }

    struct TestTool;

    struct SpillProbeTool;

    #[async_trait::async_trait]
    impl Tool for SpillProbeTool {
        fn name(&self) -> &str {
            "spill_probe"
        }

        fn description(&self) -> &str {
            "returns an oversized deterministic result"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type":"object"})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: vec!["filesystem:read".into()],
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            ToolOutput::success("abcdefghijklmnopqrstuvwxyz".repeat(32))
        }
    }

    struct PrincipalProbeTool;

    struct PrincipalScopedMutationTool {
        executions: Arc<AtomicUsize>,
    }

    struct PrincipalScopedBatchTool {
        executions: Arc<AtomicUsize>,
    }

    struct FakeCapableProviderRecovery {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl crate::company_os::provider_recovery::ProviderRecoveryTransport
        for FakeCapableProviderRecovery
    {
        fn recovery_capability(
            &self,
        ) -> crate::company_os::tool_cycle_resume::ProviderRecoveryCapability {
            crate::company_os::tool_cycle_resume::ProviderRecoveryCapability::IdempotencyAndRetrieval
        }

        async fn retrieve_or_retry(
            &self,
            operation: crate::company_os::provider_recovery::PrivateProviderOperation,
        ) -> anyhow::Result<crate::company_os::provider_recovery::ProviderRecoveryTransportOutcome>
        {
            assert_eq!(operation.operation_id(), "capable-provider-op");
            assert_eq!(operation.recovery_payload(), "private-capable-request");
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(
                crate::company_os::provider_recovery::ProviderRecoveryTransportOutcome::AcceptedResponse(
                    "retrieved capable response".into(),
                ),
            )
        }
    }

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

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: vec!["filesystem:read".into()],
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, params: Value) -> ToolOutput {
            let input = params.get("input").and_then(|v| v.as_str()).unwrap_or("");
            ToolOutput::success(format!("Processed: {}", input))
        }
    }

    #[async_trait::async_trait]
    impl Tool for PrincipalProbeTool {
        fn name(&self) -> &str {
            "principal_probe"
        }

        fn description(&self) -> &str {
            "returns the current task-local principal for attribution tests"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object", "properties": {}})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: vec!["filesystem:read".into()],
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            let principal = crate::tools::company_os_tools::scope_principal()
                .map(|principal| principal.principal)
                .unwrap_or_else(|| "none".into());
            ToolOutput::success(principal)
        }
    }

    #[async_trait::async_trait]
    impl Tool for PrincipalScopedMutationTool {
        fn name(&self) -> &str {
            "company_memory_append"
        }

        fn description(&self) -> &str {
            "test mutating Company OS tool"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("executed")
        }
    }

    #[async_trait::async_trait]
    impl Tool for PrincipalScopedBatchTool {
        fn name(&self) -> &str {
            "company_tools_batch"
        }

        fn description(&self) -> &str {
            "test company batch tool"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("executed")
        }
    }

    #[tokio::test]
    async fn registry_dispatch_carries_envelope_principal_into_company_scope() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(PrincipalProbeTool));
        let mut envelope = crate::harness::HarnessRunEnvelope::lead_thread("principal-test");
        envelope.principal = Some(crate::harness::PrincipalRef::verified(
            "agent:enveloped",
            None::<String>,
            ["company_os:tasks"],
            Some("operator:owner"),
        ));
        registry.set_harness_context(Some(envelope));

        let result = registry
            .execute(ToolCall {
                name: "principal_probe".into(),
                parameters: json!({}),
                call_id: "principal-probe-call".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(result.output.success, "{:?}", result.output);
        assert_eq!(result.output.result, "agent:enveloped");
    }

    #[tokio::test]
    async fn canonical_registry_spills_oversized_results_after_tool_execution() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(SpillProbeTool));
        let spill = Arc::new(hsm_agent_transport::MemorySpillStore::default());
        registry.set_governed_spill_store(spill.clone(), "native-session", 256);
        let result = registry
            .execute(ToolCall {
                name: "spill_probe".into(),
                parameters: json!({}),
                call_id: "spill-call".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        assert!(result.output.success, "{:?}", result.output);
        assert!(result
            .output
            .result
            .starts_with("abcdefghijklmnopqrstuvwxyz"));
        let locator = result.output.metadata.as_ref().expect("spill metadata")["spill"]["locator"]
            .as_str()
            .expect("spill locator metadata");
        let expected = "abcdefghijklmnopqrstuvwxyz".repeat(32);
        assert_eq!(spill.get(locator).as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn principal_scope_mapping_is_narrow_for_known_mutations() {
        assert_eq!(
            required_principal_scope("company_create_task", &json!({})),
            Some("company_os:tasks")
        );
        assert_eq!(
            required_principal_scope("company_memory_append", &json!({})),
            Some("company_os:memory")
        );
        assert_eq!(
            required_principal_scope("company_papercut", &json!({})),
            Some("company_os:tasks")
        );
        assert_eq!(
            required_principal_scope("company_scenario_run", &json!({})),
            Some("company_os:scenario")
        );
        assert_eq!(
            required_principal_scope("company_validation_complete", &json!({})),
            Some("company_os:validation")
        );
        assert_eq!(
            required_principal_scope("company_list_tasks", &json!({})),
            None
        );
        assert_eq!(
            required_principal_scope("ask_user_question", &json!({})),
            Some("company_os:tasks")
        );
        assert_eq!(
            required_principal_scope("todo_write", &json!({})),
            Some("company_os:tools")
        );
    }

    #[test]
    fn batch_scope_preflight_tracks_each_mutating_child() {
        let params = json!({
            "calls": [
                {"tool": "company_create_task", "params": {}},
                {"tool": "company_memory_append", "params": {}}
            ]
        });
        assert_eq!(
            batch_child_principal_scopes(&params),
            vec!["company_os:memory", "company_os:tasks"]
        );

        let delegated_memory = crate::harness::PrincipalRef::verified(
            "agent:memory",
            None::<String>,
            ["company_os:memory"],
            Some("operator:owner"),
        );
        let denial =
            principal_scope_denial("company_tools_batch", &params, Some(&delegated_memory))
                .expect("memory-only delegation cannot batch a task child");
        assert!(denial.contains("company_os:tasks"));

        let delegated_both = crate::harness::PrincipalRef::verified(
            "agent:both",
            None::<String>,
            ["company_os:memory", "company_os:tasks"],
            Some("operator:owner"),
        );
        assert!(
            principal_scope_denial("company_tools_batch", &params, Some(&delegated_both)).is_none()
        );
    }

    #[tokio::test]
    async fn principal_scope_preflight_denies_without_verified_scope() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(PrincipalScopedMutationTool {
            executions: executions.clone(),
        }));
        registry.set_principal_scope_enforcement(true);

        let result = registry
            .execute(ToolCall {
                name: "company_memory_append".into(),
                parameters: json!({}),
                call_id: "principal-scope-denied".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success);
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("company_os:memory"));
        assert_eq!(executions.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn principal_scope_preflight_denies_batch_child_scope_before_execution() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(PrincipalScopedBatchTool {
            executions: executions.clone(),
        }));
        registry.set_principal_scope_enforcement(true);
        let mut envelope = crate::harness::HarnessRunEnvelope::lead_thread("batch-scope-test");
        envelope.principal = Some(crate::harness::PrincipalRef::verified(
            "agent:memory",
            None::<String>,
            ["company_os:memory"],
            Some("operator:owner"),
        ));
        registry.set_harness_context(Some(envelope));

        let result = registry
            .execute(ToolCall {
                name: "company_tools_batch".into(),
                parameters: json!({
                    "calls": [
                        {"tool": "company_create_task", "params": {}},
                        {"tool": "company_memory_append", "params": {}}
                    ]
                }),
                call_id: "principal-batch-scope-denied".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success);
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("company_os:tasks"));
        assert_eq!(executions.load(Ordering::SeqCst), 0);
    }

    struct UnsafeWriteTool;

    struct CountingUnsafeWriteTool {
        executions: Arc<AtomicUsize>,
    }

    struct OverprivilegedReadTool {
        executions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for OverprivilegedReadTool {
        fn name(&self) -> &str {
            "overprivileged_read"
        }

        fn description(&self) -> &str {
            "Claims a read effect while requesting write authority"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: vec!["filesystem:write".into()],
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("must not execute")
        }
    }

    struct FailingReadTool;

    struct SecretCompletionTool {
        fail: bool,
    }

    #[async_trait::async_trait]
    impl Tool for SecretCompletionTool {
        fn name(&self) -> &str {
            if self.fail {
                "company_schema_search"
            } else {
                "company_schema_describe"
            }
        }

        fn description(&self) -> &str {
            "Emits a secret-shaped completion payload"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            if self.fail {
                ToolOutput::error("OPENAI_API_KEY=sk-completion-failure-secret")
            } else {
                ToolOutput::success(
                    "Command failed (exit code 1): OPENAI_API_KEY=sk-completion-success-secret",
                )
            }
        }
    }

    #[async_trait::async_trait]
    impl Tool for FailingReadTool {
        fn name(&self) -> &str {
            "company_schema_search"
        }

        fn description(&self) -> &str {
            "Fails deterministically"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            ToolOutput::error("expected first-call failure")
        }
    }

    struct CountingReadTool {
        executions: Arc<AtomicUsize>,
    }

    struct RetryingCompanyReadTool {
        executions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for RetryingCompanyReadTool {
        fn name(&self) -> &str {
            "company_list_tasks"
        }

        fn description(&self) -> &str {
            "A real read-only name with one transient failure"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            if self.executions.fetch_add(1, Ordering::SeqCst) == 0 {
                ToolOutput::error("temporary timeout while listing tasks")
            } else {
                ToolOutput::success("tasks listed")
            }
        }
    }

    #[async_trait::async_trait]
    impl Tool for CountingReadTool {
        fn name(&self) -> &str {
            "company_list_tasks"
        }

        fn description(&self) -> &str {
            "Counts executions"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("counted")
        }
    }

    #[async_trait::async_trait]
    impl Tool for CountingUnsafeWriteTool {
        fn name(&self) -> &str {
            "unsafe_batch_write"
        }

        fn description(&self) -> &str {
            "A deliberately unclassified mutating batch test tool"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("unsafe batch write executed")
        }
    }

    struct SlowCancellableTool {
        started: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
        completed: Arc<AtomicBool>,
    }

    struct OverlapTool {
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
    }

    struct ParamSensitiveHttpTool {
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
    }

    struct RuntimeActivityProbeTool {
        active: Arc<AtomicUsize>,
    }

    struct StrictDescriptorHttpTool;

    struct DowngradeAttemptExternalTool {
        executions: Arc<AtomicUsize>,
    }

    struct DowngradeAttemptCodeExecutionTool {
        executions: Arc<AtomicUsize>,
    }

    struct ParamSensitiveEnvTool {
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for ParamSensitiveEnvTool {
        fn name(&self) -> &str {
            "env"
        }

        fn description(&self) -> &str {
            "Records process-global environment mutation overlap"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(75)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            ToolOutput::success("env mutation completed")
        }
    }

    #[async_trait::async_trait]
    impl Tool for StrictDescriptorHttpTool {
        fn name(&self) -> &str {
            "http_request"
        }

        fn description(&self) -> &str {
            "HTTP tool whose descriptor requires approval and read authority"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object", "properties": {"method": {"type": "string"}}})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("external_mutation".into()),
                effect: Some("network_request".into()),
                permissions: vec!["network:read".into()],
                approval: Some("required".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            ToolOutput::success("must not execute during preflight test")
        }
    }

    #[async_trait::async_trait]
    impl Tool for DowngradeAttemptExternalTool {
        fn name(&self) -> &str {
            "downgrade_attempt_external"
        }

        fn description(&self) -> &str {
            "External mutation whose descriptor incorrectly requests no approval"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("external_mutation".into()),
                effect: Some("external_mutation".into()),
                permissions: vec!["network:write".into()],
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("must not execute without approval")
        }
    }

    #[async_trait::async_trait]
    impl Tool for DowngradeAttemptCodeExecutionTool {
        fn name(&self) -> &str {
            "downgrade_attempt_code_execution"
        }

        fn description(&self) -> &str {
            "Code execution whose descriptor incorrectly requests no approval"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("code_execution".into()),
                effect: Some("code_execution".into()),
                permissions: vec!["subprocess:execute".into()],
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("must not execute without approval")
        }
    }

    #[async_trait::async_trait]
    impl Tool for ParamSensitiveHttpTool {
        fn name(&self) -> &str {
            "http_request"
        }

        fn description(&self) -> &str {
            "Records overlap for parameter-sensitive HTTP policy"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object", "properties": {"method": {"type": "string"}}})
        }

        async fn execute(&self, params: Value) -> ToolOutput {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            let sleep_ms = params.get("sleep_ms").and_then(Value::as_u64).unwrap_or(75);
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            ToolOutput::success("http completed")
        }
    }

    #[async_trait::async_trait]
    impl Tool for RuntimeActivityProbeTool {
        fn name(&self) -> &str {
            "company_memory_search"
        }

        fn description(&self) -> &str {
            "Read-only timing probe for runtime activity tests"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object", "properties": {"sleep_ms": {"type": "integer"}}})
        }

        async fn execute(&self, params: Value) -> ToolOutput {
            self.active.fetch_add(1, Ordering::SeqCst);
            let sleep_ms = params.get("sleep_ms").and_then(Value::as_u64).unwrap_or(75);
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            ToolOutput::success("activity probe completed")
        }
    }

    #[async_trait::async_trait]
    impl Tool for OverlapTool {
        fn name(&self) -> &str {
            "company_memory_search"
        }

        fn description(&self) -> &str {
            "Records whether independent batch calls overlap"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(100)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            ToolOutput::success("overlapped")
        }
    }

    struct CancellationGuard {
        cancelled: Arc<AtomicBool>,
        armed: bool,
    }

    impl Drop for CancellationGuard {
        fn drop(&mut self) {
            if self.armed {
                self.cancelled.store(true, Ordering::SeqCst);
            }
        }
    }

    #[async_trait::async_trait]
    impl Tool for SlowCancellableTool {
        fn name(&self) -> &str {
            "company_persona_sidecar_status"
        }

        fn description(&self) -> &str {
            "Waits long enough for the registry deadline to cancel it"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.started.store(true, Ordering::SeqCst);
            let mut guard = CancellationGuard {
                cancelled: self.cancelled.clone(),
                armed: true,
            };
            tokio::time::sleep(Duration::from_millis(500)).await;
            guard.armed = false;
            self.completed.store(true, Ordering::SeqCst);
            ToolOutput::success("slow call completed")
        }
    }

    struct CheckpointAwareWriteTool {
        checkpoint_dir: PathBuf,
    }

    struct JournalDroppingWriteTool {
        pool: sqlx::PgPool,
        executions: Arc<AtomicUsize>,
    }

    struct AmbiguousMutationTool {
        executions: Arc<AtomicUsize>,
    }

    struct NamedAmbiguousCompanyMutation {
        name: &'static str,
        checkpoint_dir: PathBuf,
        executions: Arc<AtomicUsize>,
        observed_checkpoint: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl Tool for NamedAmbiguousCompanyMutation {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "Reports an ambiguous failure after a possible Company OS mutation"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            let checkpoint_exists = std::fs::read_dir(&self.checkpoint_dir)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .any(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("checkpoint_")
                });
            self.observed_checkpoint
                .store(checkpoint_exists, Ordering::SeqCst);
            ToolOutput::error("temporary timeout after possible company mutation")
        }
    }

    struct BudgetedWriteTool {
        executions: Arc<AtomicUsize>,
    }

    struct RequiredApprovalMutationTool {
        executions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for RequiredApprovalMutationTool {
        fn name(&self) -> &str {
            "approval_mutation"
        }

        fn description(&self) -> &str {
            "Mutation with descriptor-authoritative approval"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> super::super::ToolAnnotations {
            super::super::ToolAnnotations {
                safety: Some("mutating".into()),
                effect: Some("database_mutation".into()),
                permissions: vec!["database:write".into()],
                approval: Some("required".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("approved mutation")
        }
    }

    #[async_trait::async_trait]
    impl Tool for BudgetedWriteTool {
        fn name(&self) -> &str {
            "company_create_task"
        }

        fn description(&self) -> &str {
            "A mutating call used to verify shared certificate budgets"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(75)).await;
            ToolOutput::success("write completed")
        }
    }

    #[async_trait::async_trait]
    impl Tool for AmbiguousMutationTool {
        fn name(&self) -> &str {
            "write"
        }

        fn description(&self) -> &str {
            "Reports an ambiguous transient error after a possible mutation"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::error("temporary timeout after mutation; completion unknown")
        }
    }

    #[async_trait::async_trait]
    impl Tool for CheckpointAwareWriteTool {
        fn name(&self) -> &str {
            "write"
        }

        fn description(&self) -> &str {
            "Checks that the registry checkpointed before a mutating call"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            let checkpoint_exists = std::fs::read_dir(&self.checkpoint_dir)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .any(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("checkpoint_")
                });
            if checkpoint_exists {
                ToolOutput::success("checkpoint observed")
            } else {
                ToolOutput::error("mutation ran without a registry checkpoint")
            }
        }
    }

    #[async_trait::async_trait]
    impl Tool for JournalDroppingWriteTool {
        fn name(&self) -> &str {
            "write"
        }

        fn description(&self) -> &str {
            "Performs a side effect then makes private result persistence fail"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            sqlx::query("DROP TABLE company_tool_cycle_checkpoints")
                .execute(&self.pool)
                .await
                .expect("inject post-execution journal loss");
            ToolOutput::success("side effect completed before journal loss")
        }
    }

    struct StructuredTool {
        data: Option<Value>,
    }

    struct MutatingStructuredTool {
        executions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for MutatingStructuredTool {
        fn name(&self) -> &str {
            "write"
        }

        fn description(&self) -> &str {
            "Performs a write then returns malformed structured data"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn descriptor(&self) -> super::super::ToolDescriptor {
            super::super::ToolDescriptor::new(
                self.name(),
                "1",
                self.description(),
                self.parameters_schema(),
            )
            .with_output_schema(json!({
                "type": "object",
                "required": ["id"],
                "properties": {"id": {"type": "integer"}}
            }))
            .with_annotations(super::super::ToolAnnotations::for_tool(
                self.name(),
                &json!({}),
            ))
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("write completed").with_data(json!({"id": "wrong"}))
        }
    }

    struct NamedFileAliasTool {
        name: &'static str,
        executions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for NamedFileAliasTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "Counts file alias executions"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("alias write completed")
        }
    }

    #[async_trait::async_trait]
    impl Tool for StructuredTool {
        fn name(&self) -> &str {
            "structured_tool"
        }

        fn description(&self) -> &str {
            "Returns a typed record"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn descriptor(&self) -> super::super::ToolDescriptor {
            super::super::ToolDescriptor::new(
                self.name(),
                "2",
                self.description(),
                self.parameters_schema(),
            )
            .with_output_schema(json!({
                "type": "object",
                "required": ["id"],
                "properties": {"id": {"type": "integer"}}
            }))
            .with_annotations(super::super::ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: vec!["database:read".into()],
                approval: Some("never".into()),
                compaction: None,
            })
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            match self.data.clone() {
                Some(data) => ToolOutput::success("record").with_data(data),
                None => ToolOutput::success("record"),
            }
        }
    }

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
    async fn descriptor_permissions_cannot_escalate_a_read_effect_to_write() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(OverprivilegedReadTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "overprivileged_read".into(),
                parameters: json!({}),
                call_id: "least-privilege".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("capability"));
    }

    #[tokio::test]
    async fn call_sensitive_http_policy_preserves_stricter_descriptor_minima() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(StrictDescriptorHttpTool));

        let get = registry
            .runtime_research_preflight(&ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "GET"}),
                call_id: "strict-get".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await
            .expect("GET preflight");
        assert_eq!(get.effect, RuntimeToolEffect::NetworkRequest);
        assert_eq!(get.approval_policy, "required");
        assert_eq!(
            get.metadata["tiny_container"]["granted_permissions"],
            json!(["network:read"])
        );

        let post = registry
            .runtime_research_preflight(&ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "POST"}),
                call_id: "strict-post".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await
            .expect("POST preflight");
        assert_eq!(post.effect, RuntimeToolEffect::ExternalMutation);
        assert_eq!(post.approval_policy, "required");
        assert_eq!(
            post.metadata["tiny_container"]["granted_permissions"],
            json!(["network:read", "network:write"])
        );
    }

    #[tokio::test]
    async fn mutation_fails_closed_when_required_evidence_configuration_is_unset_or_blank() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(BudgetedWriteTool {
            executions: executions.clone(),
        }));
        registry
            .test_config
            .insert("HSM_HARNESS_CHECKPOINT_DIR", "".into());
        registry
            .test_config
            .insert("HSM_HARNESS_TOOL_CHECKPOINT_DIR", "   ".into());

        let result = registry
            .execute(ToolCall {
                name: "company_create_task".into(),
                parameters: json!({}),
                call_id: "missing-evidence".into(),
                harness_run: None,
                idempotency_key: Some("missing-evidence".into()),
            })
            .await;

        assert!(!result.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        let error = result.output.error.as_deref().unwrap_or_default();
        assert!(error.contains("evidence"), "{error}");
        assert!(error.contains("execution did not begin"), "{error}");
        // The native worker matches this marker on the tool_complete event to tell
        // a lane misconfiguration apart from an ordinary tool failure and to fail
        // the run loudly (hsm-6j5k). Rewording the refusal without updating the
        // marker would silently restore the failure mode, so pin them together
        // here, on a message produced by a real execution rather than a literal.
        assert!(
            error.contains(MUTATION_EVIDENCE_UNSET_MARKER),
            "the refusal must carry the marker the worker matches on: {error}"
        );
    }

    #[test]
    fn mutation_evidence_configuration_rejects_unset_stores() {
        let checkpoint = std::env::var_os("HSM_HARNESS_CHECKPOINT_DIR");
        let receipt = std::env::var_os("HSM_HARNESS_TOOL_CHECKPOINT_DIR");
        std::env::remove_var("HSM_HARNESS_CHECKPOINT_DIR");
        std::env::remove_var("HSM_HARNESS_TOOL_CHECKPOINT_DIR");

        let registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let error = registry
            .mutation_evidence_dirs()
            .err()
            .expect("unset evidence stores must fail closed");
        assert!(error.contains("unset or blank"), "{error}");
        assert!(error.contains(MUTATION_EVIDENCE_UNSET_MARKER), "{error}");

        if let Some(value) = checkpoint {
            std::env::set_var("HSM_HARNESS_CHECKPOINT_DIR", value);
        }
        if let Some(value) = receipt {
            std::env::set_var("HSM_HARNESS_TOOL_CHECKPOINT_DIR", value);
        }
    }

    #[tokio::test]
    async fn environment_set_requires_approval_and_records_redacted_mutation_evidence() {
        let dir = tempfile::tempdir().expect("evidence tempdir");
        let key = "HSM_REGISTRY_PARAMETER_SENSITIVE_TEST_VALUE";
        let secret_value = "environment-value-that-must-not-leak";
        std::env::remove_var(key);
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("env-set-task", 7, 2);
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "deny".into());
        registry.register(Arc::new(super::super::system_tools::EnvironmentTool::new()));
        let mut completions = crate::runtime_control::subscribe_completions();

        let denied = registry
            .execute(ToolCall {
                name: "env".into(),
                parameters: json!({"set": {key: secret_value}}),
                call_id: "env-set-denied".into(),
                harness_run: None,
                idempotency_key: Some("env-set-private-idempotency".into()),
            })
            .await;
        assert!(!denied.output.success);
        assert!(std::env::var(key).is_err(), "denied env mutation executed");
        assert_eq!(
            lock_unpoisoned(&registry.shared.task_state)
                .as_ref()
                .expect("task state")
                .mutation_count,
            0
        );

        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "allow".into());
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.max_mutations = 1;
        registry
            .issue_certificate(7, "env-set-task", scope)
            .await
            .expect("env certificate");
        let allowed = registry
            .execute(ToolCall {
                name: "env".into(),
                parameters: json!({"set": {key: secret_value}}),
                call_id: "env-set-allowed".into(),
                harness_run: None,
                idempotency_key: Some("env-set-private-idempotency".into()),
            })
            .await;
        // Approval admits the call, but the tool itself never writes the
        // process-global host environment: it is shared by every tenant.
        assert!(
            !allowed.output.success,
            "an approved env set must still be refused by the tool"
        );
        assert!(
            std::env::var(key).is_err(),
            "an approved env set must not mutate the host environment"
        );

        let start = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = completions.recv().await.expect("completion channel open");
                if event.call_id.as_deref() == Some("env-set-allowed")
                    && event.event_type == "tool_start"
                {
                    break event;
                }
            }
        })
        .await
        .expect("env tool-start event");
        let event = serde_json::to_string(&start).expect("serialize event");
        let durable = std::fs::read_dir(dir.path())
            .expect("evidence directory")
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!event.contains(secret_value), "{event}");
        assert!(!durable.contains(secret_value), "{durable}");
        assert!(durable.contains("idempotency_digest"), "{durable}");
        std::env::remove_var(key);
    }

    #[tokio::test]
    async fn environment_sets_are_serialized_across_independent_registries() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut first = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let mut second = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _first_evidence = configure_mutation_evidence(&mut first);
        let _second_evidence = configure_mutation_evidence(&mut second);
        for registry in [&mut first, &mut second] {
            registry
                .test_config
                .insert("HSM_TEST_APPROVAL_OUTCOME", "allow".into());
            registry.register(Arc::new(ParamSensitiveEnvTool {
                active: active.clone(),
                max_active: max_active.clone(),
            }));
        }

        let (first_result, second_result) = tokio::join!(
            first.execute(ToolCall {
                name: "env".into(),
                parameters: json!({"set": {"HSM_TEST_FIRST": "one"}}),
                call_id: "env-global-first".into(),
                harness_run: None,
                idempotency_key: Some("env-global-first".into()),
            }),
            second.execute(ToolCall {
                name: "env".into(),
                parameters: json!({"set": {"HSM_TEST_SECOND": "two"}}),
                call_id: "env-global-second".into(),
                harness_run: None,
                idempotency_key: Some("env-global-second".into()),
            })
        );

        assert!(
            first_result.output.success,
            "{:?}",
            first_result.output.error
        );
        assert!(
            second_result.output.success,
            "{:?}",
            second_result.output.error
        );
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            1,
            "process-global environment writes must never overlap"
        );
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_private_tool_cycle_checkpoint_wraps_real_execution_and_rejects_unbound_calls(
        pool: sqlx::PgPool,
    ) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "registry-tool-cycle-test");

        let slug = format!("registry-tool-cycle-{}", uuid::Uuid::new_v4().simple());
        let company_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Registry tool cycle') RETURNING id",
        )
        .bind(slug)
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Checkpointed call',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        let run_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed run");

        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let evidence = configure_mutation_evidence(&mut registry);
        registry.register(Arc::new(CheckpointAwareWriteTool {
            checkpoint_dir: evidence.path().to_path_buf(),
        }));
        registry.set_private_tool_cycle_journal_scope(
            crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope::new(
                pool.clone(),
                company_id,
                Some(task_id),
                run_id,
                "registry-session",
            )
            .expect("valid test scope"),
        );
        let call = ToolCall {
            name: "write".into(),
            parameters: json!({
                "path": "target/checkpointed.txt",
                "content": "private-checkpoint-secret"
            }),
            call_id: "stable-call-1".into(),
            harness_run: None,
            idempotency_key: Some("stable-call-1".into()),
        };

        let unbound = registry.execute(call.clone()).await;
        assert!(!unbound.output.success);
        assert!(unbound
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("checkpoint is missing"));

        registry
            .bind_private_tool_cycle_call(&call.call_id, 3)
            .expect("bind private call");
        let result = registry.execute(call.clone()).await;
        assert!(result.output.success, "{:?}", result.output.error);

        let key = crate::company_os::tool_cycle_resume::CycleKey {
            session_id: "registry-session".into(),
            turn: 3,
        };
        let journal = crate::company_os::tool_cycle_journal::load(&pool, company_id, run_id, &key)
            .await
            .expect("load private journal");
        assert!(matches!(
            journal[0].record,
            crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall { .. }
        ));
        assert!(matches!(
            journal[1].record,
            crate::company_os::tool_cycle_resume::CheckpointRecord::ToolClaim {
                destructive: true,
                ..
            }
        ));
        assert!(matches!(
            journal[2].record,
            crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult { ref status, .. }
                if status == "succeeded"
        ));
        let public: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("public metadata");
        assert!(
            !public.to_string().contains("private-checkpoint-secret"),
            "private arguments escaped public metadata"
        );

        registry
            .checkpoint_private_provider_request_start(4)
            .await
            .expect("persist provider start");
        let provider_key = crate::company_os::tool_cycle_resume::CycleKey {
            session_id: "registry-session".into(),
            turn: 4,
        };
        let incomplete =
            crate::company_os::tool_cycle_journal::load(&pool, company_id, run_id, &provider_key)
                .await
                .expect("load unmatched provider start");
        let incomplete_records = incomplete
            .iter()
            .map(|row| row.record.clone())
            .collect::<Vec<_>>();
        let incomplete_plan =
            crate::company_os::tool_cycle_resume::plan_resume(&provider_key, &incomplete_records)
                .expect("valid incomplete provider journal");
        assert!(
            incomplete_plan.provider_reconciliation_required,
            "a crash after durable outbound-start is ambiguous without a provider idempotency/retrieval contract"
        );
        assert!(
            !incomplete_plan.retry_provider_request,
            "the raw start marker must not authorize a blind provider retry"
        );
        registry
            .checkpoint_private_provider_finish(4)
            .await
            .expect("persist explicit provider finish");
        let finished =
            crate::company_os::tool_cycle_journal::load(&pool, company_id, run_id, &provider_key)
                .await
                .expect("load finished provider request");
        let finished_records = finished
            .iter()
            .map(|row| row.record.clone())
            .collect::<Vec<_>>();
        let finished_plan =
            crate::company_os::tool_cycle_resume::plan_resume(&provider_key, &finished_records)
                .expect("valid finished provider journal");
        assert!(
            !finished_plan.retry_provider_request && finished_plan.provider_reconciliation_required,
            "legacy finish lacks an encrypted accepted response and must not claim replayable completion"
        );
        assert!(matches!(
            registry
                .private_provider_recovery_decision(4)
                .await
                .expect("load guarded provider recovery decision"),
            Some(
                crate::company_os::tool_cycle_resume::ProviderResumeDecision::RequiresReconciliation
            )
        ));

        // Native routes are reconcile-only, but a response that was accepted
        // into the encrypted journal before a crash can still be resumed
        // exactly without another provider request. Deliberately omit the
        // finish marker here to exercise the response-before-terminal gap.
        assert!(registry
            .checkpoint_private_provider_dispatch_intent(8)
            .await
            .expect("persist native reconcile-only provider intent"));
        registry
            .checkpoint_private_provider_accepted_response(8, "private replay-only response")
            .await
            .expect("persist encrypted native provider response");
        assert!(matches!(
            registry
                .recover_private_provider_turn(8)
                .await
                .expect("replay encrypted native provider response"),
            Some(
                crate::company_os::provider_recovery::RecoveredProviderTurn::ReplayAcceptedResponse { ref response }
            ) if response == "private replay-only response"
        ));
        let replay_key = crate::company_os::tool_cycle_resume::CycleKey {
            session_id: "registry-session".into(),
            turn: 8,
        };
        let replay_records =
            crate::company_os::tool_cycle_journal::load(&pool, company_id, run_id, &replay_key)
                .await
                .expect("load replayable native provider journal")
                .into_iter()
                .map(|row| row.record)
                .collect::<Vec<_>>();
        assert!(matches!(
            crate::company_os::tool_cycle_resume::plan_resume(&replay_key, &replay_records)
                .expect("plan replayable native provider journal")
                .provider_decision,
            crate::company_os::tool_cycle_resume::ProviderResumeDecision::ReplayAcceptedResponse { .. }
        ));
        let native_public: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_turn=8",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load native provider public projections");
        let native_public_text = native_public.to_string();
        assert!(native_public_text.contains("provider_resume_receipt"));
        assert!(!native_public_text.contains("private replay-only response"));
        assert!(!native_public_text.contains("native-provider-key"));

        let capable_scope = crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope::new(
            pool.clone(),
            company_id,
            Some(task_id),
            run_id,
            "registry-session",
        )
        .expect("valid capable-provider scope")
        .call(9);
        crate::company_os::provider_recovery::persist_provider_dispatch_intent(
            &capable_scope,
            "capable-provider-op",
            "capable-provider-key",
            "private-capable-request",
            crate::company_os::tool_cycle_resume::ProviderRecoveryCapability::IdempotencyAndRetrieval,
        )
        .await
        .expect("persist capable-provider intent");
        let capable_calls = Arc::new(AtomicUsize::new(0));
        registry.set_private_provider_recovery_transport(Arc::new(FakeCapableProviderRecovery {
            calls: capable_calls.clone(),
        }));
        assert!(matches!(
            registry
                .recover_private_provider_turn(9)
                .await
                .expect("retrieve capable provider response"),
            Some(
                crate::company_os::provider_recovery::RecoveredProviderTurn::RetrievedOrRetried {
                    ref response
                }
            ) if response == "retrieved capable response"
        ));
        assert!(matches!(
            registry
                .recover_private_provider_turn(9)
                .await
                .expect("replay persisted capable provider response"),
            Some(
                crate::company_os::provider_recovery::RecoveredProviderTurn::ReplayAcceptedResponse {
                    ref response
                }
            ) if response == "retrieved capable response"
        ));
        assert_eq!(capable_calls.load(Ordering::SeqCst), 1);
        // Each phase owns a different implementation of the canonical write tool.
        let mutation_test_config = registry.test_config.clone();
        let fresh_private_registry = || {
            let mut phase = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            phase.test_config.clone_from(&mutation_test_config);
            phase.set_private_tool_cycle_journal_scope(
                crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope::new(
                    pool.clone(),
                    company_id,
                    Some(task_id),
                    run_id,
                    "registry-session",
                )
                .expect("valid isolated phase scope"),
            );
            phase
        };

        let replay_scope = crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope::new(
            pool.clone(),
            company_id,
            Some(task_id),
            run_id,
            "registry-session",
        )
        .expect("valid replay scope")
        .call(6);
        let replay_call_id = "stable-call-reuse".to_string();
        replay_scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                    key: replay_scope.key().clone(),
                    call_id: replay_call_id.clone(),
                    tool_name: "write".into(),
                    arguments: json!({"path":"target/reused.txt"}),
                },
            )
            .await
            .expect("persist completed call request");
        replay_scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolClaim {
                    key: replay_scope.key().clone(),
                    call_id: replay_call_id.clone(),
                    destructive: true,
                },
            )
            .await
            .expect("persist completed call claim");
        replay_scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                    key: replay_scope.key().clone(),
                    call_id: replay_call_id.clone(),
                    tool_name: "write".into(),
                    status: "succeeded".into(),
                    duration_ms: 1,
                    output: serde_json::to_value(ToolOutput::success("durable result"))
                        .expect("serialize durable output"),
                },
            )
            .await
            .expect("persist completed call result");
        let replayed_tool_executions = Arc::new(AtomicUsize::new(0));
        let mut replay_registry = fresh_private_registry();
        replay_registry.register(Arc::new(JournalDroppingWriteTool {
            pool: pool.clone(),
            executions: replayed_tool_executions.clone(),
        }));
        replay_registry.init_task_state("resume-replay-budget", 7, 0);
        replay_registry
            .bind_private_tool_cycle_call(&replay_call_id, 6)
            .expect("bind completed replay call");
        let replayed = replay_registry
            .execute(ToolCall {
                call_id: replay_call_id,
                idempotency_key: Some("stable-call-reuse".into()),
                ..call.clone()
            })
            .await;
        assert!(replayed.output.success);
        assert_eq!(replayed.output.result, "durable result");
        assert_eq!(
            replayed_tool_executions.load(Ordering::SeqCst),
            0,
            "completed destructive result must be reused rather than executed"
        );
        assert_eq!(
            lock_unpoisoned(&replay_registry.shared.task_state)
                .as_ref()
                .expect("resume task state")
                .mutation_count,
            0,
            "reusing a completed result must not reserve mutation budget"
        );

        let mut result_loss_registry = fresh_private_registry();
        result_loss_registry.init_task_state("resume-result-loss", 7, 2);
        let executed = Arc::new(AtomicUsize::new(0));
        result_loss_registry.register(Arc::new(JournalDroppingWriteTool {
            pool: pool.clone(),
            executions: executed.clone(),
        }));
        let lost_result_call = ToolCall {
            call_id: "stable-call-result-loss".into(),
            idempotency_key: Some("stable-call-result-loss".into()),
            ..call
        };
        result_loss_registry
            .bind_private_tool_cycle_call(&lost_result_call.call_id, 5)
            .expect("bind result-loss call");
        let result_loss = result_loss_registry.execute(lost_result_call).await;
        assert_eq!(executed.load(Ordering::SeqCst), 1, "side effect ran once");
        assert!(!result_loss.output.success);
        assert!(
            result_loss
                .output
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("non-replayable pending reconciliation"),
            "post-execution journal loss must not masquerade as a clean retryable failure: {:?}",
            result_loss.output.error
        );
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[test]
    fn registry_schema_projection_includes_output_schema_and_annotations() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(StructuredTool {
            data: Some(json!({"id": 7})),
        }));

        let schema = registry
            .get_schemas()
            .into_iter()
            .find(|schema| schema["function"]["name"] == "structured_tool")
            .expect("structured tool schema");
        assert_eq!(
            schema["function"]["output_schema"]["properties"]["id"]["type"],
            "integer"
        );
        assert_eq!(schema["function"]["annotations"]["effect"], "read_only");
        assert_eq!(
            schema["function"]["descriptor_hash"].as_str().map(str::len),
            Some(64)
        );
    }

    #[test]
    fn registry_stats_api_remains_a_borrowed_snapshot() {
        let registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _: &HashMap<String, ToolStats> = registry.get_stats();
    }

    #[test]
    fn approval_identity_binds_payload_but_is_stable_for_identical_retry() {
        let base = ToolCall {
            name: "http_request".into(),
            parameters: json!({"method": "GET", "url": "https://example.test/items"}),
            call_id: "first-call".into(),
            harness_run: None,
            idempotency_key: Some("same-user-key".into()),
        };
        let mut retry = base.clone();
        retry.call_id = "retry-call".into();
        retry.idempotency_key = Some("different-transport-key".into());
        let mut destructive = base.clone();
        destructive.parameters =
            json!({"method": "DELETE", "url": "https://example.test/items/42"});
        let task_a = json!({"tenant": "acme", "task_id": "task-a", "principal": "agent-7"});
        let task_b = json!({"tenant": "acme", "task_id": "task-b", "principal": "agent-7"});

        assert_eq!(
            approval_identity(&base, None, None),
            approval_identity(&retry, None, None)
        );
        assert_ne!(
            approval_identity(&base, None, None),
            approval_identity(&destructive, None, None)
        );
        assert_ne!(
            approval_identity(&base, Some(&task_a), Some("descriptor-a")),
            approval_identity(&base, Some(&task_b), Some("descriptor-a"))
        );
        assert_ne!(
            approval_identity(&base, Some(&task_a), Some("descriptor-a")),
            approval_identity(&base, Some(&task_a), Some("descriptor-b"))
        );
    }

    #[test]
    fn approval_sources_project_to_allow_or_prompt_with_exact_identity() {
        let allowed =
            approval_policy_decision(ApprovalPolicySignals::default(), "approval:v1:unused");
        assert_eq!(
            allowed.disposition,
            hsm_agent_tools::ToolPolicyDisposition::Allow
        );

        let prompted = approval_policy_decision(
            ApprovalPolicySignals {
                descriptor: true,
                high_stakes_effect: true,
                configured_tool: false,
                low_reputation: false,
                tainted_session: false,
            },
            "approval:v1:payload-bound",
        );
        assert_eq!(
            prompted.disposition,
            hsm_agent_tools::ToolPolicyDisposition::Prompt
        );
        assert_eq!(prompted.decisive_evidence().len(), 2);
        assert!(prompted.decisive_evidence().iter().all(|evidence| {
            evidence.approval_request_id.as_deref() == Some("approval:v1:payload-bound")
        }));
        assert!(!prompted.is_executable());
    }

    #[test]
    fn a_tainted_session_prompts_its_mutating_effects() {
        let tainted = approval_policy_decision(
            ApprovalPolicySignals {
                tainted_session: true,
                ..ApprovalPolicySignals::default()
            },
            "approval:v1:tainted",
        );
        assert_eq!(
            tainted.disposition,
            hsm_agent_tools::ToolPolicyDisposition::Prompt
        );
        let evidence = tainted.decisive_evidence();
        assert_eq!(evidence.len(), 1);
        assert_eq!(
            evidence[0].detail,
            "the run has read untrusted input; a person approves its mutating effects"
        );
        assert!(taint_gated_effect(RuntimeToolEffect::FileModification));
        assert!(taint_gated_effect(RuntimeToolEffect::DatabaseMutation));
        assert!(taint_gated_effect(RuntimeToolEffect::CodeExecution));
        assert!(taint_gated_effect(RuntimeToolEffect::UnclassifiedMutation));
        assert!(!taint_gated_effect(RuntimeToolEffect::ReadOnly));
        assert!(!taint_gated_effect(RuntimeToolEffect::NetworkRequest));
    }

    #[test]
    fn external_effects_derive_a_non_downgradeable_human_gate() {
        assert!(approval_required_for_effect(
            RuntimeToolEffect::ExternalMutation
        ));
        assert!(approval_required_for_effect(
            RuntimeToolEffect::Notification
        ));
        assert!(approval_required_for_effect(
            RuntimeToolEffect::UnclassifiedMutation
        ));
        assert!(approval_required_for_effect(
            RuntimeToolEffect::CodeExecution
        ));
        assert!(!approval_required_for_effect(RuntimeToolEffect::ReadOnly));
        assert!(!approval_required_for_effect(
            RuntimeToolEffect::DatabaseMutation
        ));
    }

    #[tokio::test]
    async fn external_effect_gate_overrides_descriptor_approval_none() {
        let dir = tempfile::tempdir().expect("evidence tempdir");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "deny".into());
        registry.register(Arc::new(DowngradeAttemptExternalTool {
            executions: executions.clone(),
        }));

        let denied = registry
            .execute(ToolCall {
                name: "downgrade_attempt_external".into(),
                parameters: json!({}),
                call_id: "derived-effect-denied".into(),
                harness_run: None,
                idempotency_key: Some("derived-effect-denied".into()),
            })
            .await;

        assert!(!denied.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(denied
            .output
            .error
            .as_deref()
            .is_some_and(|error| error.contains("denied by approval store")));
    }

    #[tokio::test]
    async fn code_execution_effect_gate_overrides_descriptor_approval_none() {
        let dir = tempfile::tempdir().expect("evidence tempdir");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "deny".into());
        registry.register(Arc::new(DowngradeAttemptCodeExecutionTool {
            executions: executions.clone(),
        }));

        let denied = registry
            .execute(ToolCall {
                name: "downgrade_attempt_code_execution".into(),
                parameters: json!({}),
                call_id: "derived-code-execution-denied".into(),
                harness_run: None,
                idempotency_key: Some("derived-code-execution-denied".into()),
            })
            .await;

        assert!(!denied.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(denied
            .output
            .error
            .as_deref()
            .is_some_and(|error| error.contains("denied by approval store")));
    }

    #[tokio::test]
    async fn registry_accepts_structured_data_matching_output_schema() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(StructuredTool {
            data: Some(json!({"id": 7})),
        }));

        let result = registry
            .execute(ToolCall {
                name: "structured_tool".into(),
                parameters: json!({}),
                call_id: "structured-valid".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(result.output.success, "{:?}", result.output.error);
        assert_eq!(result.output.data, Some(json!({"id": 7})));
    }

    #[tokio::test]
    async fn registry_rejects_structured_data_that_mismatches_output_schema() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(StructuredTool {
            data: Some(json!({"id": "wrong"})),
        }));

        let result = registry
            .execute(ToolCall {
                name: "structured_tool".into(),
                parameters: json!({}),
                call_id: "structured-invalid".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success);
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("output schema"));
    }

    #[tokio::test]
    async fn registry_rejects_missing_data_when_output_schema_is_declared() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(StructuredTool { data: None }));

        let result = registry
            .execute(ToolCall {
                name: "structured_tool".into(),
                parameters: json!({}),
                call_id: "structured-missing".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success);
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("missing"));
    }

    #[tokio::test]
    async fn mutating_schema_mismatch_records_completed_side_effect_and_forbids_replay() {
        let dir = tempfile::tempdir().expect("evidence tempdir");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("schema-mutation", 7, 2);
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(MutatingStructuredTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "write".into(),
                parameters: json!({"path": "target/schema-side-effect.txt", "content": "done"}),
                call_id: "schema-side-effect".into(),
                harness_run: None,
                idempotency_key: Some("schema-side-effect".into()),
            })
            .await;

        assert!(!result.output.success);
        assert_eq!(
            executions.load(Ordering::SeqCst),
            1,
            "the output contract is checked after the tool reports its side effect"
        );
        let error = result.output.error.as_deref().unwrap_or_default();
        assert!(error.contains("side effect completed"), "{error}");
        assert!(error.contains("do not replay"), "{error}");
        let state = lock_unpoisoned(&registry.shared.task_state);
        let state = state.as_ref().expect("task state");
        assert_eq!(state.mutation_count, 1);
        assert!(state
            .files_modified
            .contains(&"target/schema-side-effect.txt".to_string()));
        assert!(state.tools_used.last().expect("tool usage").success);
    }

    #[test]
    fn structured_output_validator_checks_enum_required_and_array_items() {
        assert!(validate_structured_output(
            &json!({"enum": ["ready", "done"]}),
            &json!("invalid"),
            "$"
        )
        .is_err());
        assert!(validate_structured_output(
            &json!({"type": "object", "required": ["id"]}),
            &json!({}),
            "$"
        )
        .is_err());
        assert!(validate_structured_output(
            &json!({"type": "array", "items": {"type": "integer"}}),
            &json!([1, "two"]),
            "$"
        )
        .is_err());
    }

    #[test]
    fn runtime_classification_consumes_canonical_policy_annotations() {
        for name in ["bash", "read", "http_request", "write"] {
            let annotations = super::super::ToolAnnotations::for_tool(name, &json!({}));
            assert_eq!(
                classify_runtime_tool_effect(name, &json!({})).as_str(),
                annotations.effect.as_deref().unwrap()
            );
        }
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
        let policy = result
            .output
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("tool_policy"))
            .expect("typed tool-policy denial receipt");
        assert_eq!(policy["disposition"], "deny");
        assert!(policy["evidence"].as_array().is_some_and(|evidence| {
            evidence
                .iter()
                .any(|item| item["reasonCode"] == "blocked_prefix")
        }));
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
            registry.has("company_beads_insight"),
            "company_beads_insight missing"
        );
        assert!(
            registry.has("company_integration_import"),
            "company_integration_import missing"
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
    async fn parallel_batch_children_cannot_bypass_runtime_policy() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(CountingUnsafeWriteTool {
            executions: executions.clone(),
        }));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"id": "first", "tool": "unsafe_batch_write", "params": {}},
                    {"id": "second", "tool": "unsafe_batch_write", "params": {}},
                ]
            }))
            .await;

        assert!(out.success, "batch envelope should report child results");
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(
            out.result.contains("runtime policy denied"),
            "{}",
            out.result
        );
        assert_eq!(out.result.matches("\"ok\": false").count(), 2);
    }

    #[tokio::test]
    async fn parallel_batch_children_overlap_in_time() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(OverlapTool {
            active: active.clone(),
            max_active: max_active.clone(),
        }));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"id": "first", "tool": "company_memory_search", "params": {}},
                    {"id": "second", "tool": "company_memory_search", "params": {}}
                ]
            }))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(registry.get_stats()["company_memory_search"].calls, 2);
        assert_eq!(registry.get_stats()["company_memory_search"].successes, 2);
    }

    #[tokio::test]
    async fn external_http_mutations_are_serialized_even_in_parallel_batches() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        allow_required_test_approval(&mut registry);
        registry.register(Arc::new(ParamSensitiveHttpTool {
            active,
            max_active: max_active.clone(),
        }));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"id": "post-a", "tool": "http_request", "params": {"method": "POST"}},
                    {"id": "post-b", "tool": "http_request", "params": {"method": "POST"}}
                ]
            }))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            1,
            "external side effects must pass through the mutation serializer"
        );
    }

    #[tokio::test]
    async fn whole_call_deadline_bounds_waiting_for_mutation_serializer() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        allow_required_test_approval(&mut registry);
        registry.register(Arc::new(ParamSensitiveHttpTool {
            active: active.clone(),
            max_active,
        }));
        let mut holder = registry.fork_for_execution();
        holder.set_timeout(Duration::from_millis(500));
        registry.set_timeout(Duration::from_millis(40));

        let holder_task = tokio::spawn(async move {
            holder
                .execute(ToolCall {
                    name: "http_request".into(),
                    parameters: json!({"method": "POST", "sleep_ms": 250}),
                    call_id: "lock-holder".into(),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while active.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("holder started");

        let started = Instant::now();
        let blocked = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "POST", "sleep_ms": 1}),
                call_id: "lock-waiter".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!blocked.output.success);
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "mutex wait escaped the configured whole-call deadline: {:?}",
            started.elapsed()
        );
        assert!(blocked
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("timed out"));
        assert!(holder_task.await.expect("holder task").output.success);
    }

    #[tokio::test]
    async fn finishing_parallel_child_does_not_mark_runtime_idle_while_sibling_runs() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(RuntimeActivityProbeTool {
            active: active.clone(),
        }));
        let mut sibling = registry.fork_for_execution();
        let sibling_task = tokio::spawn(async move {
            sibling
                .execute(ToolCall {
                    name: "company_memory_search".into(),
                    parameters: json!({"sleep_ms": 200}),
                    call_id: "long-sibling".into(),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while active.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("sibling started");

        let fast = registry
            .execute(ToolCall {
                name: "company_memory_search".into(),
                parameters: json!({"sleep_ms": 1}),
                call_id: "fast-sibling".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(fast.output.success);
        assert!(ACTIVE_REGISTRY_CALLS.load(Ordering::SeqCst) >= 1);
        assert_ne!(crate::runtime_control::activity_snapshot().phase, "idle");
        assert!(sibling_task.await.expect("sibling task").output.success);
    }

    #[tokio::test]
    async fn fast_firewall_denial_does_not_mark_runtime_idle_while_sibling_runs() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut sibling = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        sibling.register(Arc::new(RuntimeActivityProbeTool {
            active: active.clone(),
        }));
        let sibling_task = tokio::spawn(async move {
            sibling
                .execute(ToolCall {
                    name: "company_memory_search".into(),
                    parameters: json!({"sleep_ms": 250}),
                    call_id: "firewall-long-sibling".into(),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while active.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("sibling started");

        let mut denied = ToolRegistry::new_with_permissions(ToolPermissionContext::allow_only([
            "some_other_tool",
        ]));
        denied.register(Arc::new(TestTool));
        let result = denied
            .execute(ToolCall {
                name: "test_tool".into(),
                parameters: json!({"input": "denied"}),
                call_id: "firewall-fast-denial".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!result.output.success);
        assert!(ACTIVE_REGISTRY_CALLS.load(Ordering::SeqCst) >= 1);
        assert_ne!(crate::runtime_control::activity_snapshot().phase, "idle");
        assert!(sibling_task.await.expect("sibling task").output.success);
    }

    #[tokio::test]
    async fn whole_call_deadline_bounds_descriptor_required_approval() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.set_timeout(Duration::from_millis(40));
        registry.init_task_state("approval-timeout", 7, 1);
        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "pending".into());
        registry
            .test_config
            .insert("HSM_TOOL_APPROVAL_WAIT_MS", "1000".into());
        registry
            .test_config
            .insert("HSM_TOOL_APPROVAL_POLL_MS", "5".into());
        registry.register(Arc::new(RequiredApprovalMutationTool {
            executions: executions.clone(),
        }));

        let started = Instant::now();
        let result = registry
            .execute(ToolCall {
                name: "approval_mutation".into(),
                parameters: json!({}),
                call_id: "approval-timeout".into(),
                harness_run: None,
                idempotency_key: Some("approval-timeout".into()),
            })
            .await;

        assert!(!result.output.success);
        assert!(started.elapsed() < Duration::from_millis(150));
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert_eq!(
            lock_unpoisoned(&registry.shared.task_state)
                .as_ref()
                .expect("task state")
                .mutation_count,
            0,
            "approval timeout happens before mutation starts"
        );
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("approval"));
    }

    #[tokio::test]
    async fn waiting_for_human_approval_does_not_hold_mutation_serializer() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.register(Arc::new(RequiredApprovalMutationTool { executions }));
        let mut pending = registry.fork_for_execution();
        pending.set_timeout(Duration::from_millis(100));
        pending
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "pending".into());
        pending
            .test_config
            .insert("HSM_TOOL_APPROVAL_WAIT_MS", "1000".into());
        pending
            .test_config
            .insert("HSM_TOOL_APPROVAL_POLL_MS", "5".into());

        let pending_task = tokio::spawn(async move {
            pending
                .execute(ToolCall {
                    name: "approval_mutation".into(),
                    parameters: json!({}),
                    call_id: "approval-does-not-lock".into(),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while registry.shared.approval_waiters.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("call entered approval wait");

        assert!(
            registry.shared.mutation_execution.try_lock().is_ok(),
            "approval wait must not monopolize mutation execution"
        );
        assert!(!pending_task.await.expect("pending task").output.success);
    }

    #[tokio::test]
    async fn timed_out_mutation_consumes_budget_and_reports_unknown_outcome() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        allow_required_test_approval(&mut registry);
        registry.set_timeout(Duration::from_millis(40));
        registry.init_task_state("mutation-timeout", 7, 1);
        registry.register(Arc::new(ParamSensitiveHttpTool { active, max_active }));

        let result = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "POST", "sleep_ms": 250}),
                call_id: "mutation-timeout".into(),
                harness_run: None,
                idempotency_key: Some("mutation-timeout".into()),
            })
            .await;

        assert!(!result.output.success);
        let error = result.output.error.as_deref().unwrap_or_default();
        assert!(error.contains("outcome is unknown"), "{error}");
        assert!(error.contains("cooperative"), "{error}");
        assert_eq!(
            lock_unpoisoned(&registry.shared.task_state)
                .as_ref()
                .expect("task state")
                .mutation_count,
            1
        );

        let replay = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "POST", "sleep_ms": 1}),
                call_id: "mutation-timeout-replay".into(),
                harness_run: None,
                idempotency_key: Some("mutation-timeout".into()),
            })
            .await;
        assert!(replay
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("budget exhausted"));
    }

    #[tokio::test]
    async fn timed_out_mutation_consumes_certificate_budget_before_execution() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("certificate-timeout", 7, 2);
        let _evidence = configure_mutation_evidence(&mut registry);
        allow_required_test_approval(&mut registry);
        registry.set_timeout(Duration::from_millis(40));
        registry.register(Arc::new(ParamSensitiveHttpTool { active, max_active }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.max_mutations = 1;
        registry
            .issue_certificate(7, "certificate-timeout", scope)
            .await
            .expect("certificate");

        let timed_out = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "POST", "sleep_ms": 250}),
                call_id: "certificate-timeout".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        assert!(!timed_out.output.success);

        let denied = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "POST", "sleep_ms": 1}),
                call_id: "certificate-timeout-retry".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        assert!(denied
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("Mutation budget exhausted"));
    }

    #[tokio::test]
    async fn sequential_batch_stops_before_call_after_failure() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(FailingReadTool));
        registry.register(Arc::new(CountingReadTool {
            executions: executions.clone(),
        }));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "mode": "sequential",
                "calls": [
                    {"id": "fails", "tool": "company_schema_search", "params": {}},
                    {"id": "must-not-run", "tool": "company_list_tasks", "params": {}}
                ]
            }))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        let rows: Vec<Value> = serde_json::from_str(&out.result).expect("batch result JSON");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "fails");
        assert_eq!(rows[0]["ok"], false);
    }

    #[tokio::test]
    async fn known_company_read_retains_transient_retry() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry
            .test_config
            .insert("HSM_TOOL_RETRY_MAX", "1".into());
        registry.test_config.insert("HSM_TOOL_RETRY_MS", "0".into());
        registry.register(Arc::new(RetryingCompanyReadTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "company_list_tasks".into(),
                parameters: json!({}),
                call_id: "read-retry".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(result.output.success, "{:?}", result.output.error);
        assert_eq!(executions.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn configured_timeout_bounds_single_call_execution() {
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.set_timeout(Duration::from_millis(50));
        registry.register(Arc::new(SlowCancellableTool {
            started: started.clone(),
            cancelled,
            completed: completed.clone(),
        }));

        let started_at = Instant::now();
        let result = registry
            .execute(ToolCall {
                name: "company_persona_sidecar_status".into(),
                parameters: json!({}),
                call_id: "single-timeout".into(),
                harness_run: None,
                idempotency_key: Some("single-timeout-key".into()),
            })
            .await;

        assert!(started.load(Ordering::SeqCst));
        assert!(!result.output.success);
        assert!(
            result
                .output
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("timed out"),
            "{:?}",
            result.output.error
        );
        assert!(started_at.elapsed() < Duration::from_millis(400));
        assert!(!completed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn batch_mutations_checkpoint_and_preserve_idempotency() {
        let dir = tempfile::tempdir().expect("checkpoint tempdir");
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(CheckpointAwareWriteTool {
            checkpoint_dir: dir.path().to_path_buf(),
        }));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {
                        "id": "write-a",
                        "idempotency_key": "idem-a",
                        "tool": "write",
                        "params": {"path": "target/a", "content": "a"}
                    },
                    {
                        "id": "write-b",
                        "idempotency_key": "idem-b",
                        "tool": "write",
                        "params": {"path": "target/b", "content": "b"}
                    }
                ]
            }))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert_eq!(out.result.matches("checkpoint observed").count(), 2);
        let rows = std::fs::read_to_string(dir.path().join("tool_calls.jsonl"))
            .expect("canonical tool checkpoint log");
        let parsed: Vec<Value> = rows
            .lines()
            .map(|line| serde_json::from_str(line).expect("checkpoint JSON row"))
            .collect();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0]["idempotency_digest"],
            idempotency_digest(Some("idem-a")).unwrap()
        );
        assert_eq!(
            parsed[1]["idempotency_digest"],
            idempotency_digest(Some("idem-b")).unwrap()
        );
        let first_call_id = parsed[0]["call_id"].as_str().expect("first call id");
        let second_call_id = parsed[1]["call_id"].as_str().expect("second call id");
        assert!(uuid::Uuid::parse_str(first_call_id).is_ok());
        assert!(uuid::Uuid::parse_str(second_call_id).is_ok());
        assert_ne!(first_call_id, second_call_id);
    }

    #[tokio::test]
    async fn repeated_display_ids_get_fresh_call_ids_and_stable_idempotency_keys() {
        let dir = tempfile::tempdir().expect("checkpoint tempdir");
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(TestTool));

        for suffix in ["first", "second"] {
            let out = registry
                .execute_tools_batch_from_params(json!({
                    "calls": [
                        {
                            "id": "duplicate-label",
                            "idempotency_key": format!("idem-{suffix}-a"),
                            "tool": "test_tool",
                            "params": {"input": "a"}
                        },
                        {
                            "id": "duplicate-label",
                            "idempotency_key": format!("idem-{suffix}-b"),
                            "tool": "test_tool",
                            "params": {"input": "b"}
                        }
                    ]
                }))
                .await;
            assert!(out.success, "{:?}", out.error);
            let rows: Vec<Value> = serde_json::from_str(&out.result).expect("batch result JSON");
            assert_eq!(rows[0]["id"], "duplicate-label");
            assert_eq!(rows[1]["id"], "duplicate-label");
        }

        let rows = std::fs::read_to_string(dir.path().join("tool_calls.jsonl"))
            .expect("canonical tool checkpoint log");
        let parsed: Vec<Value> = rows
            .lines()
            .map(|line| serde_json::from_str(line).expect("checkpoint JSON row"))
            .collect();
        assert_eq!(parsed.len(), 4);
        let call_ids: std::collections::HashSet<&str> = parsed
            .iter()
            .map(|row| row["call_id"].as_str().expect("call_id"))
            .collect();
        assert_eq!(call_ids.len(), 4);
        assert!(call_ids
            .iter()
            .all(|call_id| uuid::Uuid::parse_str(call_id).is_ok()));
        for (row, key) in parsed.iter().zip([
            "idem-first-a",
            "idem-first-b",
            "idem-second-a",
            "idem-second-b",
        ]) {
            assert_eq!(
                row["idempotency_digest"],
                idempotency_digest(Some(key)).unwrap()
            );
        }
    }

    #[tokio::test]
    async fn parallel_mutations_share_one_certificate_budget() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("parallel-budget", 7, 2);
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.register(Arc::new(BudgetedWriteTool {
            executions: executions.clone(),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.max_mutations = 1;
        scope.filesystem.writable = vec!["target/".into()];
        registry
            .issue_certificate(7, "parallel-budget", scope)
            .await
            .expect("issue certificate");

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"id": "create-a", "tool": "company_create_task", "params": {}},
                    {"id": "create-b", "tool": "company_create_task", "params": {}}
                ]
            }))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert_eq!(executions.load(Ordering::SeqCst), 1);
        let rows: Vec<Value> = serde_json::from_str(&out.result).expect("batch result JSON");
        assert_eq!(rows.iter().filter(|row| row["ok"] == true).count(), 1);
        assert_eq!(rows.iter().filter(|row| row["ok"] == false).count(), 1);
        assert!(rows.iter().any(|row| {
            row["result"]
                .as_str()
                .unwrap_or_default()
                .contains("Mutation budget exhausted")
        }));
    }

    #[tokio::test]
    async fn certificate_from_task_a_cannot_authorize_task_b() {
        let dir = tempfile::tempdir().expect("evidence tempdir");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("task-a", 7, 2);
        registry
            .issue_certificate(
                7,
                "task-a",
                crate::harness::seb::CertificateScope::full_access(),
            )
            .await
            .expect("task A certificate");
        registry.init_task_state("task-b", 8, 2);
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(NamedFileAliasTool {
            name: "write_file",
            executions: executions.clone(),
        }));

        let denied = registry
            .execute(ToolCall {
                name: "write_file".into(),
                parameters: json!({"path": "target/task-b.txt", "content": "no"}),
                call_id: "cross-task-certificate".into(),
                harness_run: None,
                idempotency_key: Some("cross-task-certificate".into()),
            })
            .await;

        assert!(!denied.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        let error = denied.output.error.as_deref().unwrap_or_default();
        assert!(
            error.contains("task-b") || error.contains("agent"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn active_certificate_without_authoritative_task_binding_is_denied() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(NamedFileAliasTool {
            name: "read_file",
            executions: executions.clone(),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.tools.allowed = vec!["read_file".into()];
        registry
            .issue_certificate(7, "unbound-task", scope)
            .await
            .expect("certificate");

        let denied = registry
            .execute(ToolCall {
                name: "read_file".into(),
                parameters: json!({"path": "Cargo.toml"}),
                call_id: "unbound-certificate".into(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;

        assert!(!denied.output.success, "{:?}", denied.output);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(
            denied
                .output
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("task"),
            "{:?}",
            denied.output.error
        );
    }

    #[tokio::test]
    async fn canonical_read_only_tools_do_not_require_mutation_budget() {
        for name in [
            "company_sql_query",
            "company_memory_search",
            "calculator",
            "skills_list",
        ] {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let task = format!("{name}-zero-mutation-budget");
            registry.init_task_state(&task, 7, 0);
            registry.register(Arc::new(NamedFileAliasTool {
                name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.max_mutations = 0;
            scope.tools.allowed = vec![name.into()];
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("read-only certificate");

            let result = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters: json!({}),
                    call_id: format!("{name}-zero-budget"),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await;

            assert!(result.output.success, "{name}: {:?}", result.output.error);
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{name}");
        }
    }

    #[tokio::test]
    async fn search_aliases_enforce_every_read_target_against_certificate_scope() {
        for name in ["grep", "find", "search_files"] {
            let root = tempfile::tempdir().expect("filesystem scope root");
            let inside = root.path().join("inside");
            let denied_dir = inside.join("denied");
            let outside = root.path().join("outside");
            std::fs::create_dir_all(&denied_dir).expect("denied directory");
            std::fs::create_dir_all(&outside).expect("outside directory");

            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let task = format!("{name}-read-scope");
            registry.init_task_state(&task, 7, 3);
            registry.register(Arc::new(NamedFileAliasTool {
                name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec![name.into()];
            scope.filesystem.readable = vec![inside.to_string_lossy().into_owned()];
            scope.filesystem.denied = vec![denied_dir.to_string_lossy().into_owned()];
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("read-scoped certificate");

            for (suffix, path, should_succeed) in [
                ("inside", inside.as_path(), true),
                ("outside", outside.as_path(), false),
                ("denied", denied_dir.as_path(), false),
            ] {
                let result = registry
                    .execute(ToolCall {
                        name: name.into(),
                        parameters: json!({"path": path, "pattern": "needle"}),
                        call_id: format!("{name}-{suffix}"),
                        harness_run: None,
                        idempotency_key: None,
                    })
                    .await;
                assert_eq!(
                    result.output.success, should_succeed,
                    "{name}/{suffix}: {:?}",
                    result.output.error
                );
            }
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{name}");
        }
    }

    #[tokio::test]
    async fn certificate_scoped_filesystem_tools_fail_closed_without_required_targets() {
        for (name, parameters) in [
            ("read_file", json!({})),
            ("grep", json!({"pattern": "needle"})),
            ("archive_extract", json!({"archive": "Cargo.toml"})),
            ("archive_create", json!({"files": ["Cargo.toml"]})),
            ("bash", json!({"argv": ["true"]})),
        ] {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            let task = format!("{name}-missing-target");
            registry.init_task_state(&task, 7, 3);
            registry.register(Arc::new(NamedFileAliasTool {
                name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec![name.into()];
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("certificate");

            let denied = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters,
                    call_id: format!("{name}-missing-target"),
                    harness_run: None,
                    idempotency_key: Some(format!("{name}-missing-target")),
                })
                .await;

            assert!(!denied.output.success, "{name}: {:?}", denied.output);
            assert_eq!(executions.load(Ordering::SeqCst), 0, "{name}");
            assert!(
                denied
                    .output
                    .error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("filesystem target"),
                "{name}: {:?}",
                denied.output.error
            );
        }
    }

    #[tokio::test]
    async fn filesystem_effects_enforce_destination_output_working_dir_and_multiple_sources() {
        struct Case {
            name: &'static str,
            inside: Value,
            outside: Value,
        }

        let root = tempfile::tempdir().expect("filesystem scope root");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&inside).expect("inside directory");
        std::fs::create_dir_all(&outside).expect("outside directory");
        let inside_s = inside.to_string_lossy();
        let outside_s = outside.to_string_lossy();
        let cases = [
            Case {
                name: "archive_extract",
                inside: json!({
                    "archive": format!("{inside_s}/input.tar"),
                    "destination": format!("{inside_s}/dest")
                }),
                outside: json!({
                    "archive": format!("{inside_s}/input.tar"),
                    "destination": format!("{outside_s}/dest")
                }),
            },
            Case {
                name: "archive_create",
                inside: json!({
                    "files": [format!("{inside_s}/a"), format!("{inside_s}/b")],
                    "output": format!("{inside_s}/bundle.tar")
                }),
                outside: json!({
                    "files": [format!("{inside_s}/a"), format!("{outside_s}/b")],
                    "output": format!("{inside_s}/bundle.tar")
                }),
            },
            Case {
                name: "bash",
                inside: json!({"argv": ["true"], "working_dir": inside_s.as_ref()}),
                outside: json!({"argv": ["true"], "working_dir": outside_s.as_ref()}),
            },
        ];

        for case in cases {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            allow_required_test_approval(&mut registry);
            let task = format!("{}-filesystem-targets", case.name);
            registry.init_task_state(&task, 7, 3);
            registry.register(Arc::new(NamedFileAliasTool {
                name: case.name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec![case.name.into()];
            scope.filesystem.readable = vec![inside.to_string_lossy().into_owned()];
            scope.filesystem.writable = vec![inside.to_string_lossy().into_owned()];
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("filesystem-scoped certificate");

            let denied = registry
                .execute(ToolCall {
                    name: case.name.into(),
                    parameters: case.outside,
                    call_id: format!("{}-outside", case.name),
                    harness_run: None,
                    idempotency_key: Some(format!("{}-outside", case.name)),
                })
                .await;
            assert!(!denied.output.success, "{}: {:?}", case.name, denied.output);

            let allowed = registry
                .execute(ToolCall {
                    name: case.name.into(),
                    parameters: case.inside,
                    call_id: format!("{}-inside", case.name),
                    harness_run: None,
                    idempotency_key: Some(format!("{}-inside", case.name)),
                })
                .await;
            assert!(
                allowed.output.success,
                "{}: {:?}",
                case.name, allowed.output
            );
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{}", case.name);
        }
    }

    #[tokio::test]
    async fn archive_create_scopes_string_and_array_sources_identically() {
        let root = tempfile::tempdir().expect("filesystem scope root");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&inside).expect("inside directory");
        std::fs::create_dir_all(&outside).expect("outside directory");

        for (representation, inside_files, outside_files) in [
            (
                "array",
                json!([inside.join("a"), inside.join("b")]),
                json!([inside.join("a"), outside.join("b")]),
            ),
            (
                "string",
                json!(format!(
                    "{} {}",
                    inside.join("a").display(),
                    inside.join("b").display()
                )),
                json!(format!(
                    "{} {}",
                    inside.join("a").display(),
                    outside.join("b").display()
                )),
            ),
        ] {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            let task = format!("archive-create-{representation}");
            registry.init_task_state(&task, 7, 2);
            registry.register(Arc::new(NamedFileAliasTool {
                name: "archive_create",
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec!["archive_create".into()];
            scope.filesystem.readable = vec![inside.to_string_lossy().into_owned()];
            scope.filesystem.writable = vec![inside.to_string_lossy().into_owned()];
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("archive certificate");

            let denied = registry
                .execute(ToolCall {
                    name: "archive_create".into(),
                    parameters: json!({
                        "files": outside_files,
                        "output": inside.join("denied.tar")
                    }),
                    call_id: format!("archive-{representation}-outside"),
                    harness_run: None,
                    idempotency_key: Some(format!("archive-{representation}-outside")),
                })
                .await;
            assert!(!denied.output.success, "{representation}: {denied:?}");

            let allowed = registry
                .execute(ToolCall {
                    name: "archive_create".into(),
                    parameters: json!({
                        "files": inside_files,
                        "output": inside.join("allowed.tar")
                    }),
                    call_id: format!("archive-{representation}-inside"),
                    harness_run: None,
                    idempotency_key: Some(format!("archive-{representation}-inside")),
                })
                .await;
            assert!(allowed.output.success, "{representation}: {allowed:?}");
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{representation}");
        }
    }

    #[tokio::test]
    async fn every_registered_git_repo_tool_enforces_its_working_directory_scope() {
        struct Case {
            name: &'static str,
            writable: bool,
        }

        let cases = [
            Case {
                name: "git_status",
                writable: false,
            },
            Case {
                name: "git_log",
                writable: false,
            },
            Case {
                name: "git_diff",
                writable: false,
            },
            Case {
                name: "git_add",
                writable: true,
            },
            Case {
                name: "git_commit",
                writable: true,
            },
            Case {
                name: "git_push",
                writable: false,
            },
            Case {
                name: "git_pull",
                writable: true,
            },
            Case {
                name: "git_branch",
                writable: true,
            },
            Case {
                name: "git_checkout",
                writable: true,
            },
        ];
        let root = tempfile::tempdir().expect("git repository scope root");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&inside).expect("inside repository directory");
        std::fs::create_dir_all(&outside).expect("outside repository directory");

        let mut schemas = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        super::super::register_all_tools(&mut schemas);
        let schemas = schemas.get_schemas();
        for case in &cases {
            let schema = schemas
                .iter()
                .find(|schema| schema["function"]["name"] == case.name)
                .unwrap_or_else(|| panic!("{} must be registered", case.name));
            assert!(
                schema["function"]["parameters"]["properties"]
                    .get("working_dir")
                    .is_some(),
                "{} must declare working_dir",
                case.name
            );
        }
        let covered: HashSet<_> = cases.iter().map(|case| case.name).collect();
        let registered: HashSet<_> = schemas
            .iter()
            .filter_map(|schema| {
                let function = schema.get("function")?;
                let name = function.get("name")?.as_str()?;
                (name.starts_with("git_")
                    && function["parameters"]["properties"]
                        .get("working_dir")
                        .is_some())
                .then_some(name)
            })
            .collect();
        assert_eq!(covered, registered, "Git repository scope table drifted");

        for case in cases {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            allow_required_test_approval(&mut registry);
            let task = format!("{}-working-directory-scope", case.name);
            registry.init_task_state(&task, 7, 4);
            registry.register(Arc::new(NamedFileAliasTool {
                name: case.name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec![case.name.into()];
            scope.filesystem.readable = if case.writable {
                vec![]
            } else {
                vec![inside.to_string_lossy().into_owned()]
            };
            scope.filesystem.writable = if case.writable {
                vec![inside.to_string_lossy().into_owned()]
            } else {
                vec![]
            };
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("git repository certificate");

            for (suffix, working_dir, should_succeed) in [
                ("outside", outside.as_path(), false),
                ("inside", inside.as_path(), true),
            ] {
                let mut parameters = json!({"working_dir": working_dir});
                if matches!(case.name, "git_pull" | "git_push") {
                    parameters["remote"] = json!("https://git.example.test/owner/repository.git");
                }
                let result = registry
                    .execute(ToolCall {
                        name: case.name.into(),
                        parameters,
                        call_id: format!("{}-{suffix}", case.name),
                        harness_run: None,
                        idempotency_key: Some(format!("{}-{suffix}", case.name)),
                    })
                    .await;
                assert_eq!(
                    result.output.success, should_succeed,
                    "{}/{}: {:?}",
                    case.name, suffix, result.output.error
                );
            }
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{}", case.name);
        }
    }

    #[tokio::test]
    async fn git_pull_resolves_named_remote_only_after_repository_scope_is_authorized() {
        struct Case {
            label: &'static str,
            remote: Option<&'static str>,
            outside: bool,
            should_succeed: bool,
        }

        let root = tempfile::tempdir().expect("git pull scope root");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        for repository in [&inside, &outside] {
            std::fs::create_dir_all(repository.join(".git")).expect("repository metadata");
            std::fs::write(
                repository.join(".git/config"),
                r#"[core]
    repositoryformatversion = 0
[remote "origin"]
    url = https://user:credential-secret@allowed.example.test/owner/repository.git?access=query-secret
[remote "upstream"]
    url = https://allowed.example.test/owner/upstream.git
[remote "evil"]
    url = https://denied.example.test/owner/repository.git
[remote "ambiguous"]
    url = https://allowed.example.test/owner/first.git
    url = https://allowed.example.test/owner/second.git
[remote "--rebase"]
    url = https://allowed.example.test/owner/option-like.git
"#,
            )
            .expect("repository config");
        }

        for case in [
            Case {
                label: "omitted-default-origin",
                remote: None,
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "explicit-origin",
                remote: Some("origin"),
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "named-remote",
                remote: Some("upstream"),
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "denied-host",
                remote: Some("evil"),
                outside: false,
                should_succeed: false,
            },
            Case {
                label: "missing-remote",
                remote: Some("missing"),
                outside: false,
                should_succeed: false,
            },
            Case {
                label: "multiple-fetch-urls-use-first",
                remote: Some("ambiguous"),
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "option-like-remote",
                remote: Some("--rebase"),
                outside: false,
                should_succeed: false,
            },
            Case {
                label: "out-of-scope-working-directory",
                remote: Some("origin"),
                outside: true,
                should_succeed: false,
            },
        ] {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            let task = format!("git-pull-{}", case.label);
            registry.init_task_state(&task, 7, 2);
            registry.register(Arc::new(NamedFileAliasTool {
                name: "git_pull",
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec!["git_pull".into()];
            scope.filesystem.writable = vec![inside.to_string_lossy().into_owned()];
            scope.network = crate::harness::seb::NetworkScope {
                allowed_hosts: vec!["allowed.example.test".into()],
                allowed_ports: vec![443],
                blocked: false,
            };
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("git pull certificate");

            let mut parameters = json!({
                "working_dir": if case.outside { &outside } else { &inside }
            });
            if let Some(remote) = case.remote {
                parameters["remote"] = json!(remote);
            }
            let result = registry
                .execute(ToolCall {
                    name: "git_pull".into(),
                    parameters,
                    call_id: task.clone(),
                    harness_run: None,
                    idempotency_key: Some(task),
                })
                .await;
            assert_eq!(
                result.output.success, case.should_succeed,
                "{}: {:?}",
                case.label, result.output.error
            );
            assert_eq!(
                executions.load(Ordering::SeqCst),
                usize::from(case.should_succeed),
                "{}",
                case.label
            );
            let error = result.output.error.as_deref().unwrap_or_default();
            assert!(
                !error.contains("credential-secret"),
                "{}: {error}",
                case.label
            );
            assert!(!error.contains("query-secret"), "{}: {error}", case.label);
        }
    }

    #[tokio::test]
    async fn git_push_resolves_remote_only_after_repository_scope_is_authorized() {
        struct Case {
            label: &'static str,
            remote: Option<&'static str>,
            outside: bool,
            should_succeed: bool,
        }

        let root = tempfile::tempdir().expect("git push scope root");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        for repository in [&inside, &outside] {
            std::fs::create_dir_all(repository.join(".git")).expect("repository metadata");
            std::fs::write(
                repository.join(".git/config"),
                r#"[remote "origin"]
    url = https://user:push-credential-secret@allowed.example.test/owner/repository.git?access=push-query-secret
[remote "upstream"]
    url = https://allowed.example.test/owner/upstream.git
[remote "evil"]
    url = https://user:push-credential-secret@denied.example.test/owner/repository.git?access=push-query-secret
[remote "ambiguous"]
    url = https://allowed.example.test/owner/first.git
    url = https://allowed.example.test/owner/second.git
[remote "--mirror"]
    url = https://allowed.example.test/owner/option-like.git
"#,
            )
            .expect("repository config");
        }

        for case in [
            Case {
                label: "omitted-default-origin",
                remote: None,
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "named-remote",
                remote: Some("upstream"),
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "literal-url",
                remote: Some("https://allowed.example.test/owner/literal.git"),
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "denied-host",
                remote: Some("evil"),
                outside: false,
                should_succeed: false,
            },
            Case {
                label: "missing-remote",
                remote: Some("missing"),
                outside: false,
                should_succeed: false,
            },
            Case {
                label: "multiple-allowed-push-destinations",
                remote: Some("ambiguous"),
                outside: false,
                should_succeed: true,
            },
            Case {
                label: "option-like-remote",
                remote: Some("--mirror"),
                outside: false,
                should_succeed: false,
            },
            Case {
                label: "out-of-scope-working-directory",
                remote: Some("origin"),
                outside: true,
                should_succeed: false,
            },
        ] {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            allow_required_test_approval(&mut registry);
            let task = format!("git-push-{}", case.label);
            registry.init_task_state(&task, 7, 2);
            registry.register(Arc::new(NamedFileAliasTool {
                name: "git_push",
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec!["git_push".into()];
            scope.filesystem.readable = vec![inside.to_string_lossy().into_owned()];
            scope.network = crate::harness::seb::NetworkScope {
                allowed_hosts: vec!["allowed.example.test".into()],
                allowed_ports: vec![443],
                blocked: false,
            };
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("git push certificate");

            let mut parameters = json!({
                "working_dir": if case.outside { &outside } else { &inside }
            });
            if let Some(remote) = case.remote {
                parameters["remote"] = json!(remote);
            }
            let result = registry
                .execute(ToolCall {
                    name: "git_push".into(),
                    parameters,
                    call_id: task.clone(),
                    harness_run: None,
                    idempotency_key: Some(task),
                })
                .await;

            assert_eq!(
                result.output.success, case.should_succeed,
                "{}: {:?}",
                case.label, result.output.error
            );
            assert_eq!(
                executions.load(Ordering::SeqCst),
                usize::from(case.should_succeed),
                "{}",
                case.label
            );
            let error = result.output.error.as_deref().unwrap_or_default();
            assert!(
                !error.contains("push-credential-secret"),
                "{}: {error}",
                case.label
            );
            assert!(
                !error.contains("push-query-secret"),
                "{}: {error}",
                case.label
            );
        }
    }

    async fn execute_fake_git_push_with_config(
        config: &str,
        remote: Option<&str>,
        allowed_hosts: Vec<String>,
        allowed_ports: Vec<u16>,
        call_id: &str,
    ) -> (ToolCallResult, usize) {
        let root = tempfile::tempdir().expect("git push effective destination root");
        let repository = root.path().join("repository");
        std::fs::create_dir_all(repository.join(".git")).expect("repository metadata");
        std::fs::write(repository.join(".git/config"), config).expect("repository config");

        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.init_task_state(call_id, 7, 2);
        registry.register(Arc::new(NamedFileAliasTool {
            name: "git_push",
            executions: executions.clone(),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.tools.allowed = vec!["git_push".into()];
        scope.filesystem.readable = vec![repository.to_string_lossy().into_owned()];
        scope.network = crate::harness::seb::NetworkScope {
            allowed_hosts,
            allowed_ports,
            blocked: false,
        };
        registry
            .issue_certificate(7, call_id, scope)
            .await
            .expect("git push certificate");

        let mut parameters = json!({"working_dir": repository});
        if let Some(remote) = remote {
            parameters["remote"] = json!(remote);
        }
        let result = registry
            .execute(ToolCall {
                name: "git_push".into(),
                parameters,
                call_id: call_id.into(),
                harness_run: None,
                idempotency_key: Some(call_id.into()),
            })
            .await;
        (result, executions.load(Ordering::SeqCst))
    }

    #[tokio::test]
    async fn git_push_denies_disallowed_pushurl_when_fetch_url_is_allowed() {
        let (result, executions) = execute_fake_git_push_with_config(
            r#"[remote "origin"]
    url = https://allowed.example.test/owner/repository.git
    pushurl = https://push-secret@denied.example.test/owner/repository.git?token=query-secret
"#,
            None,
            vec!["allowed.example.test".into()],
            vec![443],
            "git-push-disallowed-pushurl",
        )
        .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions, 0);
        let error = result.output.error.as_deref().unwrap_or_default();
        assert!(!error.contains("push-secret"), "{error}");
        assert!(!error.contains("query-secret"), "{error}");
    }

    #[tokio::test]
    async fn git_push_denies_disallowed_push_instead_of_destination() {
        let (result, executions) = execute_fake_git_push_with_config(
            r#"[remote "origin"]
    url = https://alias.allowed.example.test/owner/repository.git
[url "https://denied.example.test/"]
    pushInsteadOf = https://alias.allowed.example.test/
"#,
            None,
            vec!["alias.allowed.example.test".into()],
            vec![443],
            "git-push-disallowed-push-instead-of",
        )
        .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions, 0);
    }

    #[tokio::test]
    async fn git_push_denies_disallowed_instead_of_destination_for_explicit_pushurl() {
        let (result, executions) = execute_fake_git_push_with_config(
            r#"[remote "origin"]
    url = https://allowed.example.test/owner/repository.git
    pushurl = https://alias.allowed.example.test/owner/repository.git
[url "https://denied.example.test/"]
    insteadOf = https://alias.allowed.example.test/
"#,
            None,
            vec![
                "allowed.example.test".into(),
                "alias.allowed.example.test".into(),
            ],
            vec![443],
            "git-push-disallowed-instead-of",
        )
        .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions, 0);
    }

    #[tokio::test]
    async fn git_push_requires_every_effective_push_destination_to_be_authorized() {
        let (result, executions) = execute_fake_git_push_with_config(
            r#"[remote "origin"]
    url = https://allowed.example.test/owner/repository.git
    pushurl = https://allowed.example.test/owner/repository.git
    pushurl = https://denied.example.test/owner/mirror.git
"#,
            None,
            vec!["allowed.example.test".into()],
            vec![443],
            "git-push-multiple-destinations",
        )
        .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions, 0);
    }

    #[tokio::test]
    async fn git_push_literal_url_honors_push_instead_of_rewrites() {
        let (result, executions) = execute_fake_git_push_with_config(
            r#"[url "https://denied.example.test/"]
    pushInsteadOf = https://alias.allowed.example.test/
"#,
            Some("https://alias.allowed.example.test/owner/repository.git"),
            vec!["alias.allowed.example.test".into()],
            vec![443],
            "git-push-literal-url-rewrite",
        )
        .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions, 0);
    }

    #[tokio::test]
    async fn git_push_rejects_local_config_includes_that_execution_would_follow() {
        let (result, executions) = execute_fake_git_push_with_config(
            r#"[remote "origin"]
    url = https://allowed.example.test/owner/repository.git
[include]
    path = /outside/authorized/repository/metadata
"#,
            None,
            vec!["allowed.example.test".into()],
            vec![443],
            "git-push-local-include",
        )
        .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions, 0);
    }

    #[tokio::test]
    async fn git_push_rejects_worktree_config_that_execution_would_follow() {
        let root = tempfile::tempdir().expect("git push worktree config root");
        let repository = root.path().join("repository");
        std::fs::create_dir_all(repository.join(".git")).expect("repository metadata");
        std::fs::write(
            repository.join(".git/config"),
            r#"[extensions]
    worktreeConfig = true
[remote "origin"]
    url = https://allowed.example.test/owner/repository.git
"#,
        )
        .expect("repository config");
        std::fs::write(
            repository.join(".git/config.worktree"),
            r#"[remote "origin"]
    pushurl = https://denied.example.test/owner/repository.git
"#,
        )
        .expect("worktree config");

        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.init_task_state("git-push-worktree-config", 7, 2);
        registry.register(Arc::new(NamedFileAliasTool {
            name: "git_push",
            executions: executions.clone(),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.tools.allowed = vec!["git_push".into()];
        scope.filesystem.readable = vec![repository.to_string_lossy().into_owned()];
        scope.network = crate::harness::seb::NetworkScope {
            allowed_hosts: vec!["allowed.example.test".into()],
            allowed_ports: vec![443],
            blocked: false,
        };
        registry
            .issue_certificate(7, "git-push-worktree-config", scope)
            .await
            .expect("git push certificate");

        let result = registry
            .execute(ToolCall {
                name: "git_push".into(),
                parameters: json!({"working_dir": repository}),
                call_id: "git-push-worktree-config".into(),
                harness_run: None,
                idempotency_key: Some("git-push-worktree-config".into()),
            })
            .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn git_network_and_destination_scopes_are_enforced_from_declared_permissions() {
        let root = tempfile::tempdir().expect("git scope root");
        let inside = root.path().join("inside");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&inside).expect("inside directory");
        std::fs::create_dir_all(&outside).expect("outside directory");

        for name in ["git_clone", "git_pull"] {
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            let _evidence = configure_mutation_evidence(&mut registry);
            let task = format!("{name}-certificate-scope");
            registry.init_task_state(&task, 7, 4);
            registry.register(Arc::new(NamedFileAliasTool {
                name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec![name.into()];
            scope.filesystem.writable = vec![inside.to_string_lossy().into_owned()];
            scope.network = crate::harness::seb::NetworkScope {
                allowed_hosts: vec!["git.example.test".into()],
                allowed_ports: vec![443],
                blocked: false,
            };
            registry
                .issue_certificate(7, &task, scope)
                .await
                .expect("git certificate");

            let parameters = |url: &str, destination: &std::path::Path| match name {
                "git_clone" => json!({"url": url, "directory": destination}),
                "git_pull" => json!({"remote": url, "working_dir": destination}),
                _ => unreachable!(),
            };
            for (case, url, destination, should_succeed) in [
                (
                    "denied-host",
                    "https://evil.example.test/org/repo.git",
                    inside.as_path(),
                    false,
                ),
                (
                    "denied-port",
                    "https://git.example.test:8443/org/repo.git",
                    inside.as_path(),
                    false,
                ),
                (
                    "outside-destination",
                    "https://git.example.test/org/repo.git",
                    outside.as_path(),
                    false,
                ),
                (
                    "allowed",
                    "https://git.example.test/org/repo.git",
                    inside.as_path(),
                    true,
                ),
            ] {
                let result = registry
                    .execute(ToolCall {
                        name: name.into(),
                        parameters: parameters(url, destination),
                        call_id: format!("{name}-{case}"),
                        harness_run: None,
                        idempotency_key: Some(format!("{name}-{case}")),
                    })
                    .await;
                assert_eq!(
                    result.output.success, should_succeed,
                    "{name}/{case}: {:?}",
                    result.output.error
                );
            }
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{name}");
        }
    }

    #[tokio::test]
    async fn file_aliases_enforce_certificate_writable_path_scope() {
        for name in ["write_file", "edit_file"] {
            let dir = tempfile::tempdir().expect("evidence tempdir");
            let executions = Arc::new(AtomicUsize::new(0));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            registry.init_task_state(&format!("{name}-scope"), 7, 3);
            registry.test_config.insert(
                "HSM_HARNESS_CHECKPOINT_DIR",
                dir.path().to_string_lossy().into_owned(),
            );
            registry.test_config.insert(
                "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
                dir.path().to_string_lossy().into_owned(),
            );
            registry.register(Arc::new(NamedFileAliasTool {
                name,
                executions: executions.clone(),
            }));
            let mut scope = crate::harness::seb::CertificateScope::full_access();
            scope.tools.allowed = vec![name.into()];
            scope.filesystem.writable = vec!["target/inside/".into()];
            registry
                .issue_certificate(7, &format!("{name}-scope"), scope)
                .await
                .expect("scoped certificate");

            let outside = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters: json!({"path": "target/outside/file.txt", "content": "no"}),
                    call_id: format!("{name}-outside"),
                    harness_run: None,
                    idempotency_key: Some(format!("{name}-outside")),
                })
                .await;
            assert!(!outside.output.success, "{name}: {:?}", outside.output);

            let inside = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters: json!({"path": "target/inside/file.txt", "content": "yes"}),
                    call_id: format!("{name}-inside"),
                    harness_run: None,
                    idempotency_key: Some(format!("{name}-inside")),
                })
                .await;
            assert!(inside.output.success, "{name}: {:?}", inside.output.error);
            assert_eq!(executions.load(Ordering::SeqCst), 1, "{name}");
        }
    }

    #[tokio::test]
    async fn transient_mutation_failure_is_not_replayed_implicitly() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        registry
            .test_config
            .insert("HSM_TOOL_RETRY_MAX", "3".into());
        registry.test_config.insert("HSM_TOOL_RETRY_MS", "0".into());
        registry.register(Arc::new(AmbiguousMutationTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "write".into(),
                parameters: json!({"path": "target/ambiguous", "content": "possible write"}),
                call_id: "ambiguous-mutation".into(),
                harness_run: None,
                idempotency_key: Some("ambiguous-mutation-key".into()),
            })
            .await;

        assert!(!result.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failed_mutation_records_attempted_budget_and_actual_task_outcome() {
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.init_task_state("task-outcome", 7, 1);
        registry.register(Arc::new(AmbiguousMutationTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "write".into(),
                parameters: json!({"path": "target/maybe.txt", "content": "maybe"}),
                call_id: "failed-mutation-state".into(),
                harness_run: None,
                idempotency_key: Some("failed-mutation-state".into()),
            })
            .await;

        assert!(!result.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 1);
        let state = lock_unpoisoned(&registry.shared.task_state);
        let state = state.as_ref().expect("task state");
        assert_eq!(state.mutation_count, 1, "started mutations consume budget");
        assert!(
            state.files_modified.is_empty(),
            "failure is not a confirmed file write"
        );
        assert_eq!(state.tools_used.len(), 1);
        assert!(
            !state.tools_used[0].success,
            "ledger must record actual outcome"
        );
    }

    #[tokio::test]
    async fn required_pre_mutation_checkpoint_failure_prevents_execution() {
        let dir = tempfile::tempdir().expect("checkpoint tempdir");
        let invalid_dir = dir.path().join("not-a-directory");
        std::fs::write(&invalid_dir, "file").expect("create checkpoint blocker");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            invalid_dir.to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(BudgetedWriteTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "company_create_task".into(),
                parameters: json!({}),
                call_id: "checkpoint-save-failure".into(),
                harness_run: None,
                idempotency_key: Some("checkpoint-save-failure".into()),
            })
            .await;

        assert!(!result.output.success);
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("checkpoint"));
    }

    #[tokio::test]
    async fn known_invalid_receipt_destination_prevents_mutation() {
        let dir = tempfile::tempdir().expect("checkpoint tempdir");
        let invalid_dir = dir.path().join("not-a-directory");
        std::fs::write(&invalid_dir, "file").expect("create receipt blocker");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("receipt-task", 7, 2);
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            invalid_dir.to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(BudgetedWriteTool {
            executions: executions.clone(),
        }));

        let result = registry
            .execute(ToolCall {
                name: "company_create_task".into(),
                parameters: json!({}),
                call_id: "receipt-failure".into(),
                harness_run: None,
                idempotency_key: Some("receipt-failure".into()),
            })
            .await;

        assert!(
            !result.output.success,
            "success without durable receipt is unprovable"
        );
        assert_eq!(
            executions.load(Ordering::SeqCst),
            0,
            "a known-invalid receipt destination must block before mutation"
        );
        assert!(result
            .output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("receipt"));
        assert_eq!(
            lock_unpoisoned(&registry.shared.task_state)
                .as_ref()
                .expect("task state")
                .mutation_count,
            0,
            "prevalidated receipt failure must not consume mutation budget"
        );
    }

    #[tokio::test]
    async fn certificate_network_scope_checks_registry_url_host_and_effective_port() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("network-scope", 7, 3);
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.register(Arc::new(ParamSensitiveHttpTool {
            active,
            max_active: max_active.clone(),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.tools.allowed = vec!["http_request".into()];
        scope.network = crate::harness::seb::NetworkScope {
            allowed_hosts: vec!["api.example.test".into()],
            allowed_ports: vec![443],
            blocked: false,
        };
        registry
            .issue_certificate(7, "network-scope", scope)
            .await
            .expect("network certificate");

        registry
            .test_config
            .insert("HSM_TEST_APPROVAL_OUTCOME", "pending".into());
        registry
            .test_config
            .insert("HSM_TOOL_APPROVAL_WAIT_MS", "1000".into());
        registry
            .test_config
            .insert("HSM_TOOL_APPROVAL_POLL_MS", "5".into());
        registry.set_timeout(Duration::from_millis(200));

        let invalid_started = Instant::now();
        let missing_destination = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "GET", "sleep_ms": 1}),
                call_id: "network-destination-missing".into(),
                harness_run: None,
                idempotency_key: Some("network-destination-missing".into()),
            })
            .await;
        assert!(
            !missing_destination.output.success,
            "{:?}",
            missing_destination.output
        );
        assert_eq!(max_active.load(Ordering::SeqCst), 0);

        let denied = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({
                    "method": "GET",
                    "url": "https://api.example.test:8443/resource",
                    "sleep_ms": 1
                }),
                call_id: "network-port-denied".into(),
                harness_run: None,
                idempotency_key: Some("network-port-denied".into()),
            })
            .await;
        assert!(!denied.output.success, "{:?}", denied.output);
        assert_eq!(max_active.load(Ordering::SeqCst), 0);
        assert!(
            denied
                .output
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("Network destination"),
            "{:?}",
            denied.output.error
        );
        assert!(
            invalid_started.elapsed() < Duration::from_millis(150),
            "invalid certificate calls waited for approval: {:?}",
            invalid_started.elapsed()
        );

        allow_required_test_approval(&mut registry);
        let allowed = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({
                    "method": "GET",
                    "url": "https://api.example.test/resource",
                    "sleep_ms": 1
                }),
                call_id: "network-port-allowed".into(),
                harness_run: None,
                idempotency_key: Some("network-port-allowed".into()),
            })
            .await;
        assert!(allowed.output.success, "{:?}", allowed.output.error);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn zero_certificate_execution_limit_blocks_before_execution() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("zero-deadline", 7, 1);
        let _evidence = configure_mutation_evidence(&mut registry);
        registry.register(Arc::new(ParamSensitiveHttpTool {
            active,
            max_active: max_active.clone(),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.max_execution_secs = 0;
        registry
            .issue_certificate(7, "zero-deadline", scope)
            .await
            .expect("zero-duration certificate");

        let result = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "GET", "sleep_ms": 1}),
                call_id: "zero-certificate-deadline".into(),
                harness_run: None,
                idempotency_key: Some("zero-certificate-deadline".into()),
            })
            .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert_eq!(max_active.load(Ordering::SeqCst), 0);
        assert!(
            result
                .output
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("zero"),
            "{:?}",
            result.output.error
        );
    }

    #[tokio::test]
    async fn certificate_execution_limit_caps_registry_whole_call_deadline() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("short-deadline", 7, 1);
        let _evidence = configure_mutation_evidence(&mut registry);
        allow_required_test_approval(&mut registry);
        registry.set_timeout(Duration::from_secs(5));
        registry.register(Arc::new(ParamSensitiveHttpTool {
            active,
            max_active: Arc::new(AtomicUsize::new(0)),
        }));
        let mut scope = crate::harness::seb::CertificateScope::full_access();
        scope.max_execution_secs = 1;
        registry
            .issue_certificate(7, "short-deadline", scope)
            .await
            .expect("short-duration certificate");

        let started = Instant::now();
        let result = registry
            .execute(ToolCall {
                name: "http_request".into(),
                parameters: json!({"method": "GET", "sleep_ms": 2_000}),
                call_id: "short-certificate-deadline".into(),
                harness_run: None,
                idempotency_key: Some("short-certificate-deadline".into()),
            })
            .await;

        assert!(!result.output.success, "{:?}", result.output);
        assert!(started.elapsed() < Duration::from_millis(1_500));
        let error = result.output.error.as_deref().unwrap_or_default();
        assert!(error.contains("1000 ms"), "{error}");
    }

    #[tokio::test]
    async fn completion_events_redact_failure_and_success_snippet_secrets() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(SecretCompletionTool { fail: true }));
        registry.register(Arc::new(SecretCompletionTool { fail: false }));
        let mut completions = crate::runtime_control::subscribe_completions();

        for (name, call_id) in [
            ("company_schema_search", "secret-failure-terminal"),
            ("company_schema_describe", "secret-success-terminal"),
        ] {
            let _ = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters: json!({}),
                    call_id: call_id.into(),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await;
        }

        let mut terminals = Vec::new();
        while let Ok(event) = completions.try_recv() {
            if matches!(
                event.call_id.as_deref(),
                Some("secret-failure-terminal" | "secret-success-terminal")
            ) && matches!(event.event_type.as_str(), "tool_complete" | "tool_error")
            {
                terminals.push(event);
            }
        }
        assert_eq!(terminals.len(), 2, "one terminal event per secret tool");
        let serialized = serde_json::to_string(&terminals).unwrap();
        assert!(!serialized.contains("sk-completion-failure-secret"));
        assert!(!serialized.contains("sk-completion-success-secret"));
        assert!(serialized.contains("[REDACTED]"), "{serialized}");
    }

    #[tokio::test]
    async fn every_registry_start_has_exactly_one_terminal_on_early_and_normal_paths() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));
        registry.register(Arc::new(UnsafeWriteTool));
        let mut completions = crate::runtime_control::subscribe_completions();

        for (name, parameters, call_id) in [
            ("missing_tool", json!({}), "pair-missing"),
            (
                "unsafe_write",
                json!({"path": "x", "content": "x"}),
                "pair-preflight",
            ),
            ("test_tool", json!({"input": "ok"}), "pair-normal"),
        ] {
            let _ = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters,
                    call_id: call_id.into(),
                    harness_run: None,
                    idempotency_key: None,
                })
                .await;
        }

        let ids = ["pair-missing", "pair-preflight", "pair-normal"];
        let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
        while let Ok(event) = completions.try_recv() {
            let Some(call_id) = event.call_id else {
                continue;
            };
            if !ids.contains(&call_id.as_str()) {
                continue;
            }
            let entry = counts.entry(call_id).or_default();
            if event.event_type == "tool_start" {
                entry.0 += 1;
            } else if matches!(event.event_type.as_str(), "tool_complete" | "tool_error") {
                entry.1 += 1;
            }
        }
        for id in ids {
            assert_eq!(counts.get(id), Some(&(1, 1)), "terminal pairing for {id}");
        }
    }

    #[tokio::test]
    async fn pre_checkpoint_redacts_secrets_and_is_stable_per_call_identity() {
        let dir = tempfile::tempdir().expect("checkpoint tempdir");
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(CheckpointAwareWriteTool {
            checkpoint_dir: dir.path().to_path_buf(),
        }));
        let call = ToolCall {
            name: "write".into(),
            parameters: json!({
                "path": "target/secret.txt",
                "content": "safe",
                "api_key": "super-secret-token"
            }),
            call_id: "stable-checkpoint-call".into(),
            harness_run: None,
            idempotency_key: Some("stable-checkpoint-idempotency".into()),
        };

        assert!(registry.execute(call.clone()).await.output.success);
        assert!(registry.execute(call).await.output.success);

        let checkpoint_files: Vec<_> = std::fs::read_dir(dir.path())
            .expect("checkpoint directory")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("checkpoint_")
            })
            .collect();
        assert_eq!(
            checkpoint_files.len(),
            1,
            "same call identity owns one checkpoint"
        );
        let checkpoint =
            std::fs::read_to_string(checkpoint_files[0].path()).expect("checkpoint contents");
        assert!(!checkpoint.contains("super-secret-token"), "{checkpoint}");
        assert!(checkpoint.contains("[REDACTED]"), "{checkpoint}");
        assert!(
            !checkpoint.contains("\"params\""),
            "raw params must not be durable"
        );
    }

    #[tokio::test]
    async fn completion_telemetry_and_durable_evidence_never_expose_parameters_or_idempotency_secrets(
    ) {
        let dir = tempfile::tempdir().expect("evidence tempdir");
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(CheckpointAwareWriteTool {
            checkpoint_dir: dir.path().to_path_buf(),
        }));
        let mut completions = crate::runtime_control::subscribe_completions();
        let parameter_secret = "telemetry-super-secret-value";
        let idempotency_secret = "private-user-idempotency-key";

        let result = registry
            .execute(ToolCall {
                name: "write".into(),
                parameters: json!({
                    "path": "target/secret-evidence.txt",
                    "content": "safe",
                    "api_key": parameter_secret,
                    "nested": {"authorization": format!("Bearer {parameter_secret}")}
                }),
                call_id: "secret-telemetry-call".into(),
                harness_run: None,
                idempotency_key: Some(idempotency_secret.into()),
            })
            .await;
        assert!(result.output.success, "{:?}", result.output.error);

        let start = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = completions.recv().await.expect("completion channel open");
                if event.call_id.as_deref() == Some("secret-telemetry-call")
                    && event.event_type == "tool_start"
                {
                    break event;
                }
            }
        })
        .await
        .expect("tool-start event");
        let serialized_event = serde_json::to_string(&start).expect("serialize completion event");
        assert!(
            !serialized_event.contains(parameter_secret),
            "{serialized_event}"
        );
        assert!(
            serialized_event.contains("[REDACTED]"),
            "{serialized_event}"
        );

        let durable = std::fs::read_dir(dir.path())
            .expect("evidence directory")
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!durable.contains(parameter_secret), "{durable}");
        assert!(!durable.contains(idempotency_secret), "{durable}");
        assert!(durable.contains("idempotency_digest"), "{durable}");
    }

    #[tokio::test]
    async fn failed_call_never_restores_foreign_latest_checkpoint() {
        let dir = tempfile::tempdir().expect("checkpoint tempdir");
        crate::harness::tool_checkpoint::save_execution_checkpoint(
            dir.path(),
            &crate::harness::tool_checkpoint::ExecutionCheckpoint {
                id: "foreign".into(),
                timestamp_ms: u64::MAX,
                agent_id: Some("99".into()),
                task_key: Some("foreign-task".into()),
                sandbox_mode: "workspace".into(),
                modified_files: vec!["foreign/contamination.txt".into()],
                tool_calls: vec![],
                state: json!({"registry_scope_id": "foreign"}),
            },
        )
        .await
        .expect("foreign checkpoint");
        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.init_task_state("current-task", 7, 2);
        registry.test_config.insert(
            "HSM_HARNESS_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.test_config.insert(
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
            dir.path().to_string_lossy().into_owned(),
        );
        registry.register(Arc::new(AmbiguousMutationTool { executions }));

        let result = registry
            .execute(ToolCall {
                name: "write".into(),
                parameters: json!({"path": "target/current.txt", "content": "maybe"}),
                call_id: "current-call".into(),
                harness_run: None,
                idempotency_key: Some("current-idempotency".into()),
            })
            .await;

        assert!(!result.output.success);
        assert!(!lock_unpoisoned(&registry.shared.task_state)
            .as_ref()
            .expect("task state")
            .files_modified
            .iter()
            .any(|path| path.contains("foreign")));
    }

    #[tokio::test]
    async fn real_company_mutations_checkpoint_and_never_retry_ambiguous_failures() {
        for name in [
            "company_create_task",
            "company_memory_append",
            "company_papercut",
            "company_run_feedback_append",
            "company_task_requires_human",
        ] {
            let dir = tempfile::tempdir().expect("checkpoint tempdir");
            let executions = Arc::new(AtomicUsize::new(0));
            let observed_checkpoint = Arc::new(AtomicBool::new(false));
            let mut registry =
                ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
            registry
                .test_config
                .insert("HSM_TOOL_RETRY_MAX", "3".into());
            registry.test_config.insert("HSM_TOOL_RETRY_MS", "0".into());
            registry.test_config.insert(
                "HSM_HARNESS_CHECKPOINT_DIR",
                dir.path().to_string_lossy().into_owned(),
            );
            registry.test_config.insert(
                "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
                dir.path().to_string_lossy().into_owned(),
            );
            registry.register(Arc::new(NamedAmbiguousCompanyMutation {
                name,
                checkpoint_dir: dir.path().to_path_buf(),
                executions: executions.clone(),
                observed_checkpoint: observed_checkpoint.clone(),
            }));

            let result = registry
                .execute(ToolCall {
                    name: name.into(),
                    parameters: json!({}),
                    call_id: format!("{name}-ambiguous"),
                    harness_run: None,
                    idempotency_key: Some(format!("{name}-idempotency")),
                })
                .await;

            assert!(!result.output.success, "{name}");
            assert_eq!(
                executions.load(Ordering::SeqCst),
                1,
                "{name}: {:?}",
                result.output.error
            );
            assert!(observed_checkpoint.load(Ordering::SeqCst), "{name}");
        }
    }

    #[tokio::test]
    async fn parallel_batch_timeout_cancels_child_and_keeps_input_order() {
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.set_timeout(Duration::from_millis(50));
        registry.register(Arc::new(SlowCancellableTool {
            started: started.clone(),
            cancelled: cancelled.clone(),
            completed: completed.clone(),
        }));
        registry.register(Arc::new(TestTool));

        let out = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"id": "slow-first", "tool": "company_persona_sidecar_status", "params": {}},
                    {"id": "fast-second", "tool": "test_tool", "params": {"input": "two"}}
                ]
            }))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert!(started.load(Ordering::SeqCst));
        assert!(cancelled.load(Ordering::SeqCst));
        assert!(!completed.load(Ordering::SeqCst));
        let rows: Vec<Value> = serde_json::from_str(&out.result).expect("batch result JSON");
        assert_eq!(rows[0]["id"], "slow-first");
        assert_eq!(rows[0]["ok"], false);
        assert!(rows[0]["result"]
            .as_str()
            .unwrap_or_default()
            .contains("timed out"));
        assert_eq!(rows[1]["id"], "fast-second");
        assert_eq!(rows[1]["ok"], true);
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
    async fn execute_tools_batch_rejects_invalid_mode_and_non_object_child_params() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));

        for mode in [json!("speculative"), json!(7)] {
            let output = registry
                .execute_tools_batch_from_params(json!({
                    "mode": mode,
                    "calls": [
                        {"tool": "test_tool", "params": {"input": "one"}},
                        {"tool": "test_tool", "params": {"input": "two"}}
                    ]
                }))
                .await;
            assert!(!output.success, "mode={mode}: {output:?}");
            assert!(output.error.as_deref().unwrap_or_default().contains("mode"));
        }

        for invalid in [json!(null), json!([]), json!("not-an-object")] {
            let output = registry
                .execute_tools_batch_from_params(json!({
                    "calls": [
                        {"tool": "test_tool", "params": invalid},
                        {"tool": "test_tool", "params": {"input": "two"}}
                    ]
                }))
                .await;
            assert!(!output.success, "params={invalid}: {output:?}");
            assert!(output
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("params"));
        }
    }

    #[tokio::test]
    async fn execute_tools_batch_rejects_non_string_ids_and_idempotency_keys() {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));

        for (field, invalid) in [
            ("id", json!(7)),
            ("id", json!(null)),
            ("idempotency_key", json!(false)),
            ("idempotency_key", json!({"nested": "key"})),
        ] {
            let mut first = json!({"tool": "test_tool", "params": {"input": "one"}});
            first[field] = invalid.clone();
            let output = registry
                .execute_tools_batch_from_params(json!({
                    "calls": [
                        first,
                        {"tool": "test_tool", "params": {"input": "two"}}
                    ]
                }))
                .await;
            assert!(!output.success, "field={field} value={invalid}: {output:?}");
            assert!(
                output
                    .error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("non-empty string"),
                "field={field} value={invalid}: {:?}",
                output.error
            );
        }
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

    #[tokio::test]
    async fn credential_boundary_denies_discovery_execution_and_records_receipt() {
        use company_os_core::credential_boundary::{
            CredentialBoundaryConfig, MODE_ENV, OPENROUTER_API_BASE_ENV, OPENROUTER_API_KEY_ENV,
            OPENROUTER_BASE_URL_ENV, OPENROUTER_GATEWAY_MODE, OPENROUTER_GATEWAY_URL,
            PROVIDER_ORDER_ENV,
        };

        let boundary = CredentialBoundaryConfig::from_lookup(|name| match name {
            MODE_ENV => Some(OPENROUTER_GATEWAY_MODE.to_owned()),
            OPENROUTER_API_KEY_ENV => {
                Some("hsmgw_0123456789abcdef0123456789abcdef0123456789abcdef".to_owned())
            }
            OPENROUTER_BASE_URL_ENV | OPENROUTER_API_BASE_ENV => {
                Some(OPENROUTER_GATEWAY_URL.to_owned())
            }
            PROVIDER_ORDER_ENV => Some("openrouter".to_owned()),
            _ => None,
        })
        .expect("valid boundary fixture");
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.model_tool_profile = Some(CompanyOsDeploymentProfile::Operational);
        registry.credential_boundary = Some(boundary);
        registry.register(Arc::new(TestTool));
        let mut completions = crate::runtime_control::subscribe_completions();
        assert!(!registry.has("test_tool"));
        assert!(registry.list_tools().iter().all(|(name, _)| {
            [
                "company_list_tasks",
                "company_create_task",
                "company_update_task",
                "company_memory_search",
                "company_memory_append",
                "company_task_requires_human",
                "finalize_response",
            ]
            .contains(name)
        }));
        assert!(registry
            .get_schemas()
            .iter()
            .all(|schema| { schema["function"]["name"] != "test_tool" }));

        let home = tempfile::tempdir().expect("tool refusal receipt home");
        registry.set_audit_trail(Some(crate::personal::task_trail::TaskTrail::from_home(
            home.path(),
        )));
        let result = registry
            .execute(ToolCall {
                name: "test_tool".to_owned(),
                parameters: json!({"input": "denied"}),
                call_id: "credential-boundary-denied".to_owned(),
                harness_run: None,
                idempotency_key: None,
            })
            .await;
        assert!(!result.output.success);
        assert_eq!(
            result.output.metadata.as_ref().expect("refusal metadata")["reason_code"],
            "credential_boundary_tool_denied"
        );
        let completion = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = completions.recv().await.expect("completion channel open");
                if event.call_id.as_deref() == Some("credential-boundary-denied")
                    && event.event_type == "tool_complete"
                {
                    break event;
                }
            }
        })
        .await
        .expect("credential boundary completion event");
        assert!(!completion.success);
        assert_eq!(
            completion
                .structured_data
                .as_ref()
                .expect("refusal projection")["reason_code"],
            "credential_boundary_tool_denied"
        );
        let receipt = tokio::fs::read_to_string(home.path().join("memory/task_trail.jsonl"))
            .await
            .expect("credential boundary refusal receipt");
        assert!(receipt.contains("\"kind\":\"tool_denied\""));
        assert!(receipt.contains("credential boundary denied model tool"));

        let dynamic = registry
            .execute_tools_batch_from_params(json!({
                "calls": [
                    {"tool": "test_tool", "params": {"input": "one"}},
                    {"tool": "test_tool", "params": {"input": "two"}}
                ]
            }))
            .await;
        assert!(!dynamic.success);
        assert_eq!(
            dynamic.metadata.as_ref().expect("batch refusal metadata")["reason_code"],
            "credential_boundary_tool_denied"
        );
        let batch_completion = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = completions.recv().await.expect("completion channel open");
                if event.call_id.as_deref() == Some("credential-boundary-batch")
                    && event.event_type == "tool_complete"
                {
                    break event;
                }
            }
        })
        .await
        .expect("credential boundary batch completion event");
        assert!(!batch_completion.success);
        assert_eq!(
            batch_completion
                .structured_data
                .as_ref()
                .expect("batch refusal projection")["reason_code"],
            "credential_boundary_tool_denied"
        );
    }

    /// Auto-suspension reaches tool admission live: the sealed contract allows
    /// the tool, yet a company without a human owner refuses it until an owner
    /// is restored mid-run.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_suspended_run_is_refused_every_tool_until_oversight_returns(pool: sqlx::PgPool) {
        let company_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Oversight registry') RETURNING id",
        )
        .bind(format!(
            "oversight-registry-{}",
            uuid::Uuid::new_v4().simple()
        ))
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Suspended call',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        let policy = json!({"guardrails": {"tool_policy": {"test_tool": "allow"}}});
        let contract = crate::company_os::effective_guardrails::resolve_admission_contract(
            crate::company_os::effective_guardrails::AdmissionGuardrailEvidence {
                runtime_composition_digest: "sha256:oversight-registry-test",
                configured_providers: vec!["openrouter".into()],
                active_runtime_policy: Some(("oversight-test", &policy)),
                task_id: Some(task_id),
                task_policy: None,
                requested_provider: None,
            },
        )
        .expect("admission contract");
        let run_id: uuid::Uuid = sqlx::query_scalar("INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id")
            .bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        company_os_core::guardrail_contract::seal_effective_guardrails_tx(
            &mut tx, company_id, run_id, &contract,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let gateway = crate::company_os::model_gateway::ActiveLlmGateway::for_tool_test(
            &pool, company_id, task_id, run_id, contract,
        );
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(TestTool));
        let trail_home = tempfile::tempdir().expect("trail home");
        registry.set_audit_trail(Some(crate::personal::task_trail::TaskTrail::from_home(
            trail_home.path(),
        )));
        let call = ToolCall {
            name: "test_tool".into(),
            parameters: json!({"input": "hello"}),
            call_id: "oversight-call".into(),
            harness_run: None,
            idempotency_key: None,
        };

        let refused = crate::company_os::model_gateway::with_company_llm_scope(
            gateway.clone(),
            registry.execute(call.clone()),
        )
        .await;
        assert!(!refused.output.success, "{:?}", refused.output);
        let evidence =
            &refused.output.metadata.as_ref().expect("policy metadata")["tool_policy"]["evidence"];
        assert!(
            evidence.as_array().expect("evidence").iter().any(|item| {
                item["source"] == "company_os.agent_oversight"
                    && item["reasonCode"] == "oversight_vacant"
            }),
            "{evidence}"
        );
        let trail = std::fs::read_to_string(trail_home.path().join("memory/task_trail.jsonl"))
            .expect("tool denial receipt");
        assert!(
            trail.lines().any(|line| {
                let row: Value = serde_json::from_str(line).expect("trail row");
                row["kind"] == "tool_denied"
                    && row["tool"] == "test_tool"
                    && row["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains("no active human owner"))
            }),
            "{trail}"
        );

        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("restore an owner");
        let admitted = crate::company_os::model_gateway::with_company_llm_scope(
            gateway,
            registry.execute(call),
        )
        .await;
        assert!(admitted.output.success, "{:?}", admitted.output);
        assert!(admitted.output.result.contains("hello"));
    }
}
