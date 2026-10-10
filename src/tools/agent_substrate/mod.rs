//! Governed Agent Substrate workspace operations.
//!
//! Company OS remains the task, policy, receipt, and reconciliation authority.
//! This module only speaks the optional Agent Substrate Environment API after a
//! call has crossed the normal [`crate::tools::ToolRegistry`] admission path.
//! Environment identities are deterministic hashes of the Company OS
//! company/task/run scope, so a caller cannot attach an arbitrary remote
//! environment by supplying an identifier.

mod protocol;

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use url::Url;
use uuid::Uuid;

use super::{Tool, ToolAnnotations, ToolExecutionContext, ToolOutput};
use crate::company_os::agent_substrate_state::{self, AgentSubstrateScope};
use protocol::GrpcAgentSubstrateTransport;

const TOOL_NAME: &str = "company_agent_substrate";
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 120;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_PATH_BYTES: usize = 4096;
const MAX_COMMAND_BYTES: usize = 16 * 1024;
const MAX_PROCESS_ID_BYTES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteEnvironment {
    id: String,
    atespace: String,
    status: EnvironmentStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnvironmentStatus {
    Unspecified,
    Resuming,
    Running,
    Suspending,
    Suspended,
    Pausing,
    Paused,
    Crashed,
    Deleting,
}

impl EnvironmentStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Resuming => "resuming",
            Self::Running => "running",
            Self::Suspending => "suspending",
            Self::Suspended => "suspended",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Crashed => "crashed",
            Self::Deleting => "deleting",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnvironmentTemplate {
    name: String,
    atespace: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteProcess {
    process_id: String,
    status: ProcessStatus,
    exit_code: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProcessStatus {
    Unspecified,
    Running,
    Completed,
    Failed,
    Terminated,
}

impl ProcessStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Terminated => "terminated",
        }
    }

    fn is_active(self) -> bool {
        self == Self::Running
    }

    fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Terminated)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessOutput {
    stdout: String,
    stderr: String,
    stdout_offset: u64,
    stderr_offset: u64,
    truncated: bool,
}

/// Internal transport seam. The real gRPC client and focused fakes share this
/// interface; callers only see the Company OS tool contract.
#[async_trait]
pub(crate) trait AgentSubstrateTransport: Send + Sync {
    async fn create(
        &self,
        environment_id: &str,
        template: EnvironmentTemplate,
    ) -> Result<RemoteEnvironment, String>;
    async fn status(&self, environment_id: &str) -> Result<RemoteEnvironment, String>;
    async fn suspend(&self, environment_id: &str) -> Result<(), String>;
    async fn delete(&self, environment_id: &str) -> Result<(), String>;
    async fn read(
        &self,
        environment_id: &str,
        path: &str,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>, String>;
    async fn write(
        &self,
        environment_id: &str,
        path: &str,
        content: Vec<u8>,
        timeout: Duration,
    ) -> Result<u64, String>;
    async fn start(
        &self,
        environment_id: &str,
        command: Vec<String>,
        cwd: Option<String>,
    ) -> Result<String, String>;
    async fn process(
        &self,
        environment_id: &str,
        process_id: &str,
    ) -> Result<RemoteProcess, String>;
    async fn outputs(
        &self,
        environment_id: &str,
        process_id: &str,
        follow: bool,
        stdout_offset: u64,
        stderr_offset: u64,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<ProcessOutput, String>;
    async fn kill(&self, environment_id: &str, process_id: &str) -> Result<i32, String>;
}

#[derive(Clone, Debug)]
pub(crate) struct AgentSubstrateConfig {
    endpoint: String,
    atespace: String,
    token: Option<String>,
    timeout: Duration,
}

impl AgentSubstrateConfig {
    fn from_environment() -> Result<Self, String> {
        let endpoint = std::env::var("HSM_AGENT_SUBSTRATE_ENDPOINT")
            .map_err(|_| "HSM_AGENT_SUBSTRATE_ENDPOINT is required".to_string())?;
        let atespace =
            std::env::var("HSM_AGENT_SUBSTRATE_ATESPACE").unwrap_or_else(|_| "ate-env".to_string());
        let token = std::env::var("HSM_AGENT_SUBSTRATE_TOKEN")
            .ok()
            .filter(|value| !value.is_empty());
        let timeout_secs = std::env::var("HSM_AGENT_SUBSTRATE_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS);
        Self::new(endpoint, atespace, token, Duration::from_secs(timeout_secs))
    }

    fn new(
        endpoint: String,
        atespace: String,
        token: Option<String>,
        timeout: Duration,
    ) -> Result<Self, String> {
        validate_endpoint(&endpoint)?;
        validate_dns_label(&atespace, "Agent Substrate atespace")?;
        if token.as_deref().is_some_and(|value| {
            value.is_empty() || !value.is_ascii() || value.contains('\r') || value.contains('\n')
        }) {
            return Err(
                "HSM_AGENT_SUBSTRATE_TOKEN contains invalid metadata characters".to_string(),
            );
        }
        if timeout.is_zero() || timeout > Duration::from_secs(MAX_TIMEOUT_SECS) {
            return Err("Agent Substrate timeout must be between 1 and 120 seconds".to_string());
        }
        Ok(Self {
            endpoint,
            atespace,
            token,
            timeout,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EnvironmentBinding {
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
}

impl EnvironmentBinding {
    fn from_scope(scope: &AgentSubstrateScope) -> Self {
        Self {
            company_id: scope.company_id,
            task_id: scope.task_id,
            run_id: scope.run_id,
        }
    }

    fn environment_id(&self) -> String {
        format!("hsm-{}", &self.scope_digest()[..48])
    }

    fn scope_digest(&self) -> String {
        let material = format!(
            "company-agent-substrate-v1\x1f{}\x1f{}\x1f{}",
            self.company_id, self.task_id, self.run_id
        );
        let digest = Sha256::digest(material.as_bytes());
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn metadata(&self) -> Value {
        json!({
            "company_id": self.company_id,
            "task_id": self.task_id,
            "run_id": self.run_id,
            "environment_id": self.environment_id(),
            "scope_digest": format!("sha256:{}", self.scope_digest()),
        })
    }
}

/// Company OS entrypoint for an operator-configured Agent Substrate cluster.
pub struct CompanyAgentSubstrateTool {
    transport: Option<Arc<dyn AgentSubstrateTransport>>,
}

impl CompanyAgentSubstrateTool {
    pub fn new() -> Self {
        Self { transport: None }
    }

    #[cfg(test)]
    fn with_transport(transport: Arc<dyn AgentSubstrateTransport>) -> Self {
        Self {
            transport: Some(transport),
        }
    }

    fn transport(&self) -> Result<Arc<dyn AgentSubstrateTransport>, String> {
        if let Some(transport) = &self.transport {
            return Ok(Arc::clone(transport));
        }
        Ok(Arc::new(GrpcAgentSubstrateTransport::from_environment()?))
    }
}

impl Default for CompanyAgentSubstrateTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for CompanyAgentSubstrateTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn description(&self) -> &str {
        "Use the operator-configured Agent Substrate environment for the authenticated Company OS task/run. Company/task/run ownership comes only from the host execution context; callers cannot select an environment. Supports create/status/reconcile/suspend/delete, bounded file reads/writes, shell processes, and process status/log/kill. Requires the optional agent-substrate build feature and HSM_AGENT_SUBSTRATE_ENDPOINT. Company OS retains policy, durable intent, process tracking, receipts, replay blocking, and reconciliation authority."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create", "status", "reconcile", "suspend", "delete", "read", "write", "shell", "process"],
                    "description": "Environment lifecycle, file, shell, or process operation."
                },
                "template_name": { "type": "string", "description": "Create-only Agent Substrate actor-template name. Defaults to default-template." },
                "template_atespace": { "type": "string", "description": "Create-only template atespace. Defaults to HSM_AGENT_SUBSTRATE_ATESPACE." },
                "path": { "type": "string", "description": "Remote path for read or write." },
                "content": { "type": "string", "description": "Complete remote file content for write." },
                "encoding": { "type": "string", "enum": ["utf8", "base64"], "description": "File-content encoding. Defaults to utf8." },
                "command": { "type": "string", "description": "Shell command for action=shell; it runs as sh -lc in the remote environment." },
                "cwd": { "type": "string", "description": "Optional remote working directory for action=shell." },
                "background": { "type": "boolean", "description": "For action=shell, return the tracked process ID without waiting." },
                "process_id": { "type": "string", "description": "Remote process ID for action=process." },
                "process_action": { "type": "string", "enum": ["status", "logs", "kill"], "description": "Action for action=process." },
                "stdout_offset": { "type": "integer", "minimum": 0, "description": "Log byte offset for action=process/process_action=logs." },
                "stderr_offset": { "type": "integer", "minimum": 0, "description": "Log byte offset for action=process/process_action=logs." },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120, "description": "Bound for streaming read/write/log/foreground-shell operations." },
                "max_output_bytes": { "type": "integer", "minimum": 1024, "maximum": 1048576, "description": "Maximum file or process bytes returned to the model." },
                "confirm_environment_id": { "type": "string", "description": "Required exact derived environment ID for action=delete." }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    fn annotations_for_call(&self, params: &Value) -> ToolAnnotations {
        let mut annotations = ToolAnnotations::for_tool(self.name(), params);
        if params
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|action| action.eq_ignore_ascii_case("shell"))
        {
            annotations.permissions = vec!["subprocess:execute".into(), "network:write".into()];
        }
        annotations
    }

    async fn execute(&self, _params: Value) -> ToolOutput {
        ToolOutput::error(
            "company_agent_substrate requires ToolRegistry authenticated Company OS context",
        )
    }

    async fn execute_with_context(
        &self,
        params: Value,
        context: &ToolExecutionContext,
    ) -> ToolOutput {
        let scope = match context
            .company_scope()
            .ok_or_else(|| "Agent Substrate requires authenticated Company OS context".to_string())
            .and_then(AgentSubstrateScope::from_tool_context)
        {
            Ok(scope) => scope,
            Err(error) => return ToolOutput::error(error),
        };
        let call_id = match context.call_id() {
            Some(call_id) => call_id,
            None => {
                return ToolOutput::error("Agent Substrate requires a host-issued call identity")
            }
        };
        let binding = EnvironmentBinding::from_scope(&scope);
        let action = match required_string(&params, "action", 32) {
            Ok(action) => action.to_ascii_lowercase(),
            Err(error) => return ToolOutput::error(error),
        };
        if [
            "company_id",
            "task_id",
            "run_id",
            "environment_id",
            "process_ids",
        ]
        .iter()
        .any(|field| params.get(*field).is_some())
        {
            agent_substrate_state::record_refusal(
                &scope,
                call_id,
                &action,
                "agent_substrate_caller_authority_forbidden",
                json!({"forbidden_fields_present": true}),
            )
            .await;
            return ToolOutput::error(format!(
                "{TOOL_NAME}: company/task/run/environment authority is supplied only by Company OS"
            ));
        }
        let transport = match self.transport() {
            Ok(transport) => transport,
            Err(error) => return ToolOutput::error(format!("{TOOL_NAME}: {error}")),
        };
        let environment_id = binding.environment_id();

        match action.as_str() {
            "create" => create_environment(&*transport, &scope, call_id, &binding, &params).await,
            "status" => match transport.status(&environment_id).await {
                Ok(environment) => environment_output("status", &binding, environment),
                Err(error) => ordinary_error("status", &binding, error),
            },
            "reconcile" => reconcile_environment(&*transport, &scope, &binding, &params).await,
            "suspend" => suspend_environment(&*transport, &scope, call_id, &binding, &params).await,
            "delete" => delete_environment(&*transport, &scope, call_id, &binding, &params).await,
            "read" => read_file(&*transport, &binding, &params).await,
            "write" => write_file(&*transport, &scope, call_id, &binding, &params).await,
            "shell" => shell(&*transport, &scope, call_id, &binding, &params).await,
            "process" => process(&*transport, &scope, call_id, &binding, &params).await,
            _ => ToolOutput::error(format!(
                "{TOOL_NAME}: action must be create|status|reconcile|suspend|delete|read|write|shell|process"
            )),
        }
    }
}

async fn create_environment(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    call_id: &str,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let template = match template_from_params(params) {
        Ok(template) => template,
        Err(error) => return ToolOutput::error(error),
    };
    let operation_id = match prepare_mutation(
        scope,
        call_id,
        "create",
        binding,
        params,
        json!({"template_name": template.name, "template_atespace": template.atespace}),
    )
    .await
    {
        Ok(operation_id) => operation_id,
        Err(output) => return output,
    };
    match transport.create(&binding.environment_id(), template).await {
        Ok(environment) => {
            if let Err(error) = agent_substrate_state::append_operation_state(
                scope,
                operation_id,
                "applied",
                json!({"environment": environment_data(&environment)}),
                Some(environment.status.as_str()),
            )
            .await
            {
                return mutation_unknown(
                    scope,
                    operation_id,
                    "create",
                    binding,
                    format!("remote create succeeded but Company OS settlement failed: {error}"),
                    json!({}),
                )
                .await;
            }
            environment_output("create", binding, environment).with_metadata(metadata(
                "create",
                binding,
                json!({"operation_id": operation_id, "operation_state": "applied"}),
            ))
        }
        Err(error) => {
            mutation_unknown(scope, operation_id, "create", binding, error, json!({})).await
        }
    }
}

async fn suspend_environment(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    call_id: &str,
    binding: &EnvironmentBinding,
    _params: &Value,
) -> ToolOutput {
    let process_ids = match agent_substrate_state::tracked_processes(scope).await {
        Ok(processes) => processes,
        Err(error) => return ToolOutput::error(error),
    };
    let environment_id = binding.environment_id();
    let mut checked = Vec::with_capacity(process_ids.len());
    for tracked in process_ids {
        let process_id = tracked.process_id;
        match transport.process(&environment_id, &process_id).await {
            Ok(process) if process.status.is_active() => {
                let _ = agent_substrate_state::update_process(
                    scope,
                    &process.process_id,
                    process.status.as_str(),
                    Some(process.exit_code),
                )
                .await;
                agent_substrate_state::record_refusal(
                    scope,
                    call_id,
                    "suspend",
                    "agent_substrate_active_process",
                    json!({"blocking_process": process_data(&process)}),
                )
                .await;
                return ToolOutput::error(format!(
                    "{TOOL_NAME}: refusing suspension while tracked process `{process_id}` is running"
                ))
                .with_metadata(metadata(
                    "suspend",
                    binding,
                    json!({
                        "processes_checked": checked,
                        "blocking_process": process_data(&process),
                        "reconciliation_required": false,
                    }),
                ));
            }
            Ok(process) => {
                let _ = agent_substrate_state::update_process(
                    scope,
                    &process.process_id,
                    process.status.as_str(),
                    Some(process.exit_code),
                )
                .await;
                checked.push(process_data(&process));
            }
            Err(error) => {
                agent_substrate_state::record_refusal(
                    scope,
                    call_id,
                    "suspend",
                    "agent_substrate_process_status_unknown",
                    json!({"process_id": process_id, "error": crate::harness::redact_secrets(&error)}),
                )
                .await;
                return ToolOutput::error(format!(
                    "{TOOL_NAME}: cannot prove tracked process `{process_id}` is inactive: {error}"
                ))
                .with_metadata(metadata(
                    "suspend",
                    binding,
                    json!({
                        "processes_checked": checked,
                        "reconciliation_required": true,
                        "reason": "process_status_unknown",
                    }),
                ));
            }
        }
    }
    let operation_id = match prepare_mutation(
        scope,
        call_id,
        "suspend",
        binding,
        &json!({"action": "suspend"}),
        json!({"processes_checked": checked}),
    )
    .await
    {
        Ok(operation_id) => operation_id,
        Err(output) => return output,
    };
    match transport.suspend(&environment_id).await {
        Ok(()) => match agent_substrate_state::append_operation_state(
            scope,
            operation_id,
            "applied",
            json!({"processes_checked": checked}),
            Some("suspending"),
        )
        .await
        {
            Ok(()) => ToolOutput::success("Agent Substrate environment suspension requested")
                .with_data(json!({ "environment_id": environment_id }))
                .with_metadata(metadata(
                    "suspend",
                    binding,
                    json!({ "processes_checked": checked, "operation_id": operation_id, "operation_state": "applied" }),
                )),
            Err(error) => {
                mutation_unknown(
                    scope,
                    operation_id,
                    "suspend",
                    binding,
                    format!("remote suspend succeeded but Company OS settlement failed: {error}"),
                    json!({"processes_checked": checked}),
                )
                .await
            }
        },
        Err(error) => mutation_unknown(
            scope,
            operation_id,
            "suspend",
            binding,
            error,
            json!({ "processes_checked": checked }),
        )
        .await,
    }
}

async fn delete_environment(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    call_id: &str,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let environment_id = binding.environment_id();
    if optional_string(params, "confirm_environment_id", MAX_PROCESS_ID_BYTES).as_deref()
        != Some(environment_id.as_str())
    {
        agent_substrate_state::record_refusal(
            scope,
            call_id,
            "delete",
            "agent_substrate_delete_confirmation_mismatch",
            json!({"environment_id": environment_id}),
        )
        .await;
        return ToolOutput::error(format!(
            "{TOOL_NAME}: delete requires confirm_environment_id equal to `{environment_id}`"
        ));
    }
    let operation_id = match prepare_mutation(
        scope,
        call_id,
        "delete",
        binding,
        params,
        json!({"environment_id": environment_id}),
    )
    .await
    {
        Ok(operation_id) => operation_id,
        Err(output) => return output,
    };
    match transport.delete(&environment_id).await {
        Ok(()) => match agent_substrate_state::append_operation_state(
            scope,
            operation_id,
            "applied",
            json!({}),
            Some("deleting"),
        )
        .await
        {
            Ok(()) => ToolOutput::success("Agent Substrate environment deletion requested")
                .with_data(json!({ "environment_id": environment_id }))
                .with_metadata(metadata(
                    "delete",
                    binding,
                    json!({"operation_id": operation_id, "operation_state": "applied"}),
                )),
            Err(error) => {
                mutation_unknown(
                    scope,
                    operation_id,
                    "delete",
                    binding,
                    format!("remote delete succeeded but Company OS settlement failed: {error}"),
                    json!({}),
                )
                .await
            }
        },
        Err(error) => {
            mutation_unknown(scope, operation_id, "delete", binding, error, json!({})).await
        }
    }
}

async fn read_file(
    transport: &dyn AgentSubstrateTransport,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let path = match required_string(params, "path", MAX_PATH_BYTES) {
        Ok(path) => path,
        Err(error) => return ToolOutput::error(error),
    };
    let encoding = match encoding(params) {
        Ok(encoding) => encoding,
        Err(error) => return ToolOutput::error(error),
    };
    let max_bytes = max_output_bytes(params);
    let timeout = operation_timeout(params);
    match transport
        .read(&binding.environment_id(), &path, max_bytes, timeout)
        .await
    {
        Ok(content) => match encode_content(&content, encoding) {
            Ok(rendered) => ToolOutput::success(rendered).with_metadata(metadata(
                "read",
                binding,
                json!({ "path": path, "encoding": encoding, "bytes": content.len() }),
            )),
            Err(error) => ToolOutput::error(error),
        },
        Err(error) => ordinary_error("read", binding, error),
    }
}

async fn write_file(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    call_id: &str,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let path = match required_string(params, "path", MAX_PATH_BYTES) {
        Ok(path) => path,
        Err(error) => return ToolOutput::error(error),
    };
    let content = match required_raw_string(params, "content", MAX_OUTPUT_BYTES.saturating_mul(2)) {
        Ok(content) => content,
        Err(error) => return ToolOutput::error(error),
    };
    let encoding = match encoding(params) {
        Ok(encoding) => encoding,
        Err(error) => return ToolOutput::error(error),
    };
    let raw = match decode_content(&content, encoding) {
        Ok(raw) => raw,
        Err(error) => return ToolOutput::error(error),
    };
    let max_bytes = max_output_bytes(params);
    if raw.len() > max_bytes {
        return ToolOutput::error(format!(
            "{TOOL_NAME}: write content exceeds the {max_bytes}-byte limit"
        ));
    }
    let content_digest = format!("sha256:{:x}", Sha256::digest(&raw));
    let operation_id = match prepare_mutation(
        scope,
        call_id,
        "write",
        binding,
        params,
        json!({"path": path, "content_digest": content_digest, "bytes": raw.len()}),
    )
    .await
    {
        Ok(operation_id) => operation_id,
        Err(output) => return output,
    };
    match transport
        .write(
            &binding.environment_id(),
            &path,
            raw.clone(),
            operation_timeout(params),
        )
        .await
    {
        Ok(bytes_written) if bytes_written == raw.len() as u64 => {
            match agent_substrate_state::append_operation_state(
                scope,
                operation_id,
                "applied",
                json!({"path": path, "content_digest": content_digest, "bytes_written": bytes_written}),
                None,
            )
            .await
            {
                Ok(()) => ToolOutput::success("Agent Substrate file written")
                    .with_data(json!({ "path": path, "bytes_written": bytes_written }))
                    .with_metadata(metadata(
                        "write",
                        binding,
                        json!({ "path": path, "encoding": encoding, "bytes_written": bytes_written, "operation_id": operation_id, "operation_state": "applied" }),
                    )),
                Err(error) => {
                    mutation_unknown(
                        scope,
                        operation_id,
                        "write",
                        binding,
                        format!(
                            "remote write succeeded but Company OS settlement failed: {error}"
                        ),
                        json!({"path": path}),
                    )
                    .await
                }
            }
        }
        Ok(bytes_written) => mutation_unknown(
            scope,
            operation_id,
            "write",
            binding,
            "remote write returned an unexpected byte count".to_string(),
            json!({ "path": path, "expected_bytes": raw.len(), "bytes_written": bytes_written }),
        )
        .await,
        Err(error) => mutation_unknown(
            scope,
            operation_id,
            "write",
            binding,
            error,
            json!({ "path": path }),
        )
        .await,
    }
}

async fn shell(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    call_id: &str,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let command = match required_string(params, "command", MAX_COMMAND_BYTES) {
        Ok(command) => command,
        Err(error) => return ToolOutput::error(error),
    };
    let cwd = optional_string(params, "cwd", MAX_PATH_BYTES);
    let environment_id = binding.environment_id();
    let operation_id = match prepare_mutation(
        scope,
        call_id,
        "shell",
        binding,
        params,
        json!({
            "command_digest": format!("sha256:{:x}", Sha256::digest(command.as_bytes())),
            "cwd": cwd,
        }),
    )
    .await
    {
        Ok(operation_id) => operation_id,
        Err(output) => return output,
    };
    let process_id = match transport
        .start(
            &environment_id,
            vec!["sh".to_string(), "-lc".to_string(), command],
            cwd,
        )
        .await
    {
        Ok(process_id) => process_id,
        Err(error) => {
            return mutation_unknown(scope, operation_id, "shell", binding, error, json!({})).await
        }
    };
    if let Err(error) =
        agent_substrate_state::track_process(scope, operation_id, &process_id, "running", None)
            .await
    {
        return mutation_unknown(
            scope,
            operation_id,
            "shell",
            binding,
            format!("remote process started but Company OS tracking failed: {error}"),
            json!({"process_id": process_id}),
        )
        .await;
    }
    if params
        .get("background")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        if let Err(error) = agent_substrate_state::append_operation_state(
            scope,
            operation_id,
            "applied",
            json!({"process_id": process_id, "background": true}),
            Some("running"),
        )
        .await
        {
            return mutation_unknown(
                scope,
                operation_id,
                "shell",
                binding,
                format!("remote process started but Company OS settlement failed: {error}"),
                json!({"process_id": process_id}),
            )
            .await;
        }
        return ToolOutput::success("Agent Substrate background process started")
            .with_data(json!({ "process_id": process_id }))
            .with_metadata(metadata(
                "shell",
                binding,
                json!({ "process_id": process_id, "background": true, "operation_id": operation_id, "operation_state": "applied" }),
            ));
    }

    let timeout = operation_timeout(params);
    let output = transport
        .outputs(
            &environment_id,
            &process_id,
            true,
            0,
            0,
            max_output_bytes(params),
            timeout,
        )
        .await;
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            let cleanup = transport.kill(&environment_id, &process_id).await;
            return mutation_unknown(
                scope,
                operation_id,
                "shell",
                binding,
                error,
                json!({
                    "process_id": process_id,
                    "cleanup_confirmed": cleanup.is_ok(),
                    "cleanup_exit_code": cleanup.ok(),
                }),
            )
            .await;
        }
    };
    let process = match transport.process(&environment_id, &process_id).await {
        Ok(process) => process,
        Err(error) => {
            return mutation_unknown(
                scope,
                operation_id,
                "shell",
                binding,
                error,
                json!({ "process_id": process_id, "output_received": true }),
            )
            .await;
        }
    };
    let _ = agent_substrate_state::update_process(
        scope,
        &process.process_id,
        process.status.as_str(),
        Some(process.exit_code),
    )
    .await;
    if !process.status.is_terminal() {
        return mutation_unknown(
            scope,
            operation_id,
            "shell",
            binding,
            "remote output stream ended before the process reached a terminal state".to_string(),
            json!({
                "process": process_data(&process),
                "stdout_offset": output.stdout_offset,
                "stderr_offset": output.stderr_offset,
                "output_truncated": output.truncated,
                "reason": "process_not_terminal",
            }),
        )
        .await;
    }
    if let Err(error) = agent_substrate_state::append_operation_state(
        scope,
        operation_id,
        "applied",
        json!({"process": process_data(&process)}),
        Some("running"),
    )
    .await
    {
        return mutation_unknown(
            scope,
            operation_id,
            "shell",
            binding,
            format!("remote process completed but Company OS settlement failed: {error}"),
            json!({"process_id": process_id}),
        )
        .await;
    }
    ToolOutput::success(render_output(&output))
        .with_data(json!({
            "process": process_data(&process),
            "stdout_offset": output.stdout_offset,
            "stderr_offset": output.stderr_offset,
            "truncated": output.truncated,
        }))
        .with_metadata(metadata(
            "shell",
            binding,
            json!({
                "process": process_data(&process),
                "stdout_offset": output.stdout_offset,
                "stderr_offset": output.stderr_offset,
                "output_truncated": output.truncated,
                "exit_code": process.exit_code,
                "operation_id": operation_id,
                "operation_state": "applied",
            }),
        ))
}

async fn process(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    call_id: &str,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let process_id = match required_string(params, "process_id", MAX_PROCESS_ID_BYTES) {
        Ok(process_id) => process_id,
        Err(error) => return ToolOutput::error(error),
    };
    let process_action = optional_string(params, "process_action", 32)
        .unwrap_or_else(|| "status".to_string())
        .to_ascii_lowercase();
    let environment_id = binding.environment_id();
    let tracked = match agent_substrate_state::tracked_processes(scope).await {
        Ok(processes) => processes
            .into_iter()
            .any(|process| process.process_id == process_id),
        Err(error) => return ToolOutput::error(error),
    };
    if !tracked {
        agent_substrate_state::record_refusal(
            scope,
            call_id,
            &format!("process.{process_action}"),
            "agent_substrate_process_not_tracked",
            json!({"process_id": process_id}),
        )
        .await;
        return ToolOutput::error(format!(
            "{TOOL_NAME}: refusing access to untracked process `{process_id}`"
        ));
    }
    match process_action.as_str() {
        "status" => match transport.process(&environment_id, &process_id).await {
            Ok(process) => {
                let _ = agent_substrate_state::update_process(
                    scope,
                    &process.process_id,
                    process.status.as_str(),
                    Some(process.exit_code),
                )
                .await;
                ToolOutput::success("Agent Substrate process status loaded")
                    .with_data(process_data(&process))
                    .with_metadata(metadata(
                        "process.status",
                        binding,
                        json!({ "process": process_data(&process) }),
                    ))
            }
            Err(error) => ordinary_error("process.status", binding, error),
        },
        "logs" => match transport
            .outputs(
                &environment_id,
                &process_id,
                false,
                offset(params, "stdout_offset"),
                offset(params, "stderr_offset"),
                max_output_bytes(params),
                operation_timeout(params),
            )
            .await
        {
            Ok(output) => ToolOutput::success(render_output(&output))
                .with_data(json!({
                    "process_id": process_id,
                    "stdout_offset": output.stdout_offset,
                    "stderr_offset": output.stderr_offset,
                    "truncated": output.truncated,
                }))
                .with_metadata(metadata(
                    "process.logs",
                    binding,
                    json!({
                        "process_id": process_id,
                        "stdout_offset": output.stdout_offset,
                        "stderr_offset": output.stderr_offset,
                        "output_truncated": output.truncated,
                    }),
                )),
            Err(error) => ordinary_error("process.logs", binding, error),
        },
        "kill" => {
            let operation_id = match prepare_mutation(
                scope,
                call_id,
                "process.kill",
                binding,
                params,
                json!({"process_id": process_id}),
            )
            .await
            {
                Ok(operation_id) => operation_id,
                Err(output) => return output,
            };
            match transport.kill(&environment_id, &process_id).await {
                Ok(exit_code) => {
                    let _ = agent_substrate_state::update_process(
                        scope,
                        &process_id,
                        "terminated",
                        Some(exit_code),
                    )
                    .await;
                    match agent_substrate_state::append_operation_state(
                        scope,
                        operation_id,
                        "applied",
                        json!({"process_id": process_id, "exit_code": exit_code}),
                        None,
                    )
                    .await
                    {
                        Ok(()) => ToolOutput::success("Agent Substrate process termination requested")
                            .with_data(json!({ "process_id": process_id, "exit_code": exit_code }))
                            .with_metadata(metadata(
                                "process.kill",
                                binding,
                                json!({ "process_id": process_id, "exit_code": exit_code, "operation_id": operation_id, "operation_state": "applied" }),
                            )),
                        Err(error) => {
                            mutation_unknown(
                                scope,
                                operation_id,
                                "process.kill",
                                binding,
                                format!(
                                    "remote kill succeeded but Company OS settlement failed: {error}"
                                ),
                                json!({"process_id": process_id}),
                            )
                            .await
                        }
                    }
                }
                Err(error) => {
                    mutation_unknown(
                        scope,
                        operation_id,
                        "process.kill",
                        binding,
                        error,
                        json!({ "process_id": process_id }),
                    )
                    .await
                }
            }
        }
        _ => ToolOutput::error(format!(
            "{TOOL_NAME}: process_action must be status|logs|kill"
        )),
    }
}

async fn prepare_mutation(
    scope: &AgentSubstrateScope,
    call_id: &str,
    action: &str,
    binding: &EnvironmentBinding,
    params: &Value,
    target: Value,
) -> Result<Uuid, ToolOutput> {
    match agent_substrate_state::prepare_operation(
        scope,
        &binding.environment_id(),
        call_id,
        action,
        params,
        target,
    )
    .await
    {
        Ok(operation_id) => Ok(operation_id),
        Err(error) => {
            let reason = if error.contains("replay blocked") || error.contains("already recorded") {
                "agent_substrate_replay_blocked"
            } else {
                "agent_substrate_intent_not_persisted"
            };
            agent_substrate_state::record_refusal(
                scope,
                call_id,
                action,
                reason,
                json!({"error": crate::harness::redact_secrets(&error)}),
            )
            .await;
            Err(ToolOutput::error(format!("{TOOL_NAME}: {error}")))
        }
    }
}

async fn mutation_unknown(
    scope: &AgentSubstrateScope,
    operation_id: Uuid,
    action: &str,
    binding: &EnvironmentBinding,
    error: String,
    extra: Value,
) -> ToolOutput {
    let mut detail = extra.as_object().cloned().unwrap_or_default();
    detail.insert("operation_id".into(), json!(operation_id));
    detail.insert(
        "error".into(),
        json!(crate::harness::redact_secrets(&error)),
    );
    if let Err(settlement_error) = agent_substrate_state::append_operation_state(
        scope,
        operation_id,
        "reconciliation_required",
        Value::Object(detail.clone()),
        None,
    )
    .await
    {
        detail.insert(
            "settlement_error".into(),
            json!(crate::harness::redact_secrets(&settlement_error)),
        );
    }
    unknown_effect_error(action, binding, error, Value::Object(detail))
}

async fn reconcile_environment(
    transport: &dyn AgentSubstrateTransport,
    scope: &AgentSubstrateScope,
    binding: &EnvironmentBinding,
    params: &Value,
) -> ToolOutput {
    let unresolved = match agent_substrate_state::unresolved_operation(scope).await {
        Ok(Some(operation)) => operation,
        Ok(None) => {
            return ToolOutput::success("Agent Substrate has no unresolved operation")
                .with_data(json!({"environment_id": binding.environment_id(), "reconciliation_required": false}))
                .with_metadata(metadata(
                    "reconcile",
                    binding,
                    json!({"reconciliation_required": false}),
                ))
        }
        Err(error) => return ToolOutput::error(error),
    };
    let environment_id = binding.environment_id();
    let mut observation = json!({});
    let resolution = match unresolved.action.as_str() {
        "create" | "suspend" | "delete" => match transport.status(&environment_id).await {
            Ok(environment) => {
                observation = json!({"environment": environment_data(&environment)});
                match unresolved.action.as_str() {
                    "create" => Some((true, environment.status.as_str().to_string())),
                    "suspend" => match environment.status {
                        EnvironmentStatus::Suspended | EnvironmentStatus::Paused => {
                            Some((true, environment.status.as_str().to_string()))
                        }
                        EnvironmentStatus::Running | EnvironmentStatus::Crashed => {
                            Some((false, environment.status.as_str().to_string()))
                        }
                        _ => None,
                    },
                    "delete" => match environment.status {
                        EnvironmentStatus::Deleting => Some((true, "deleting".into())),
                        EnvironmentStatus::Running
                        | EnvironmentStatus::Suspended
                        | EnvironmentStatus::Paused
                        | EnvironmentStatus::Crashed => {
                            Some((false, environment.status.as_str().to_string()))
                        }
                        _ => None,
                    },
                    _ => unreachable!(),
                }
            }
            Err(error) => {
                observation = json!({"status_error": crate::harness::redact_secrets(&error)});
                if rpc_not_found(&error) {
                    Some((unresolved.action == "delete", "deleted".into()))
                } else {
                    None
                }
            }
        },
        "write" => {
            let path = unresolved.target.0.get("path").and_then(Value::as_str);
            let expected = unresolved
                .target
                .0
                .get("content_digest")
                .and_then(Value::as_str);
            let expected_bytes = unresolved
                .target
                .0
                .get("bytes")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES as u64)
                .min(MAX_OUTPUT_BYTES as u64) as usize;
            match (path, expected) {
                (Some(path), Some(expected)) => match transport
                    .read(
                        &environment_id,
                        path,
                        expected_bytes.saturating_add(1),
                        operation_timeout(params),
                    )
                    .await
                {
                    Ok(content) => {
                        let observed = format!("sha256:{:x}", Sha256::digest(&content));
                        observation = json!({"path": path, "content_digest": observed, "bytes": content.len()});
                        Some((observed == expected, "running".into()))
                    }
                    Err(error) => {
                        observation = json!({"read_error": crate::harness::redact_secrets(&error)});
                        rpc_not_found(&error).then_some((false, "running".into()))
                    }
                },
                _ => None,
            }
        }
        "shell" | "process.kill" => {
            let process_id = unresolved
                .detail
                .0
                .get("process_id")
                .or_else(|| unresolved.target.0.get("process_id"))
                .and_then(Value::as_str);
            match process_id {
                Some(process_id) => match transport.process(&environment_id, process_id).await {
                    Ok(process) => {
                        let _ = agent_substrate_state::update_process(
                            scope,
                            process_id,
                            process.status.as_str(),
                            Some(process.exit_code),
                        )
                        .await;
                        observation = json!({"process": process_data(&process)});
                        if process.status.is_terminal() {
                            Some((true, "running".into()))
                        } else if unresolved.action == "process.kill" && process.status.is_active()
                        {
                            Some((false, "running".into()))
                        } else {
                            None
                        }
                    }
                    Err(error) => {
                        observation =
                            json!({"process_error": crate::harness::redact_secrets(&error)});
                        (unresolved.action == "process.kill" && rpc_not_found(&error))
                            .then_some((true, "running".into()))
                    }
                },
                None => None,
            }
        }
        _ => None,
    };
    let Some((applied, remote_status)) = resolution else {
        return unknown_effect_error(
            "reconcile",
            binding,
            "authoritative remote state is still inconclusive".into(),
            json!({
                "operation_id": unresolved.id,
                "operation_action": unresolved.action,
                "observation": observation,
            }),
        );
    };
    let detail = json!({
        "operation_action": unresolved.action,
        "resolution": if applied { "applied" } else { "failed" },
        "observation": observation,
    });
    if let Err(error) = agent_substrate_state::append_operation_state(
        scope,
        unresolved.id,
        "reconciled",
        detail.clone(),
        Some(&remote_status),
    )
    .await
    {
        return ToolOutput::error(format!(
            "{TOOL_NAME}: reconciliation observation succeeded but settlement failed: {error}"
        ));
    }
    ToolOutput::success("Agent Substrate operation reconciled")
        .with_data(json!({
            "operation_id": unresolved.id,
            "operation_action": unresolved.action,
            "resolution": if applied { "applied" } else { "failed" },
        }))
        .with_metadata(metadata(
            "reconcile",
            binding,
            json!({
                "operation_id": unresolved.id,
                "operation_state": "reconciled",
                "resolution": if applied { "applied" } else { "failed" },
                "reconciliation_required": false,
            }),
        ))
}

fn rpc_not_found(error: &str) -> bool {
    error.contains("code=NotFound")
}

fn environment_output(
    action: &str,
    binding: &EnvironmentBinding,
    environment: RemoteEnvironment,
) -> ToolOutput {
    let environment = environment_data(&environment);
    ToolOutput::success("Agent Substrate environment loaded")
        .with_data(environment.clone())
        .with_metadata(metadata(
            action,
            binding,
            json!({ "environment": environment }),
        ))
}

fn ordinary_error(action: &str, binding: &EnvironmentBinding, error: String) -> ToolOutput {
    ToolOutput::error(format!("{TOOL_NAME}: {action} failed: {error}")).with_metadata(metadata(
        action,
        binding,
        json!({ "reconciliation_required": false }),
    ))
}

fn unknown_effect_error(
    action: &str,
    binding: &EnvironmentBinding,
    error: String,
    extra: Value,
) -> ToolOutput {
    let mut detail = extra.as_object().cloned().unwrap_or_default();
    detail.insert("reconciliation_required".to_string(), Value::Bool(true));
    detail.insert(
        "effect_outcome".to_string(),
        Value::String("unknown".to_string()),
    );
    ToolOutput::error(format!(
        "{TOOL_NAME}: {action} outcome is unknown; do not retry blindly: {error}"
    ))
    .with_metadata(metadata(action, binding, Value::Object(detail)))
}

fn metadata(action: &str, binding: &EnvironmentBinding, detail: Value) -> Value {
    json!({
        "schema": "company_os.agent_substrate.v1",
        "backend": "agent_substrate",
        "action": action,
        "binding": binding.metadata(),
        "detail": detail,
    })
}

fn environment_data(environment: &RemoteEnvironment) -> Value {
    json!({
        "id": environment.id,
        "atespace": environment.atespace,
        "status": environment.status.as_str(),
    })
}

fn process_data(process: &RemoteProcess) -> Value {
    json!({
        "process_id": process.process_id,
        "status": process.status.as_str(),
        "exit_code": process.exit_code,
    })
}

fn render_output(output: &ProcessOutput) -> String {
    match (output.stdout.is_empty(), output.stderr.is_empty()) {
        (false, false) => format!("{}\n\nstderr:\n{}", output.stdout, output.stderr),
        (false, true) => output.stdout.clone(),
        (true, false) => format!("stderr:\n{}", output.stderr),
        (true, true) => String::new(),
    }
}

fn template_from_params(params: &Value) -> Result<EnvironmentTemplate, String> {
    let name = optional_string(params, "template_name", 63)
        .unwrap_or_else(|| "default-template".to_string());
    let atespace = optional_string(params, "template_atespace", 63).unwrap_or_else(|| {
        std::env::var("HSM_AGENT_SUBSTRATE_ATESPACE").unwrap_or_else(|_| "ate-env".to_string())
    });
    validate_dns_label(&name, "Agent Substrate template name")?;
    validate_dns_label(&atespace, "Agent Substrate template atespace")?;
    Ok(EnvironmentTemplate { name, atespace })
}

fn required_string(params: &Value, key: &str, max_bytes: usize) -> Result<String, String> {
    let value = optional_string(params, key, max_bytes)
        .ok_or_else(|| format!("{TOOL_NAME}: {key} is required"))?;
    Ok(value)
}

/// Read a required payload string without normalizing it. File contents are
/// data, rather than an identifier or command-line field: leading/trailing
/// whitespace and an empty file are both meaningful and must survive the tool
/// boundary intact.
fn required_raw_string(params: &Value, key: &str, max_bytes: usize) -> Result<String, String> {
    let value = params
        .get(key)
        .ok_or_else(|| format!("{TOOL_NAME}: {key} is required"))?
        .as_str()
        .ok_or_else(|| format!("{TOOL_NAME}: {key} must be a string"))?;
    if value.len() > max_bytes {
        return Err(format!(
            "{TOOL_NAME}: {key} exceeds the {max_bytes}-byte limit"
        ));
    }
    if value.contains('\0') {
        return Err(format!("{TOOL_NAME}: {key} cannot contain NUL bytes"));
    }
    Ok(value.to_string())
}

fn optional_string(params: &Value, key: &str, max_bytes: usize) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= max_bytes && !value.contains('\0'))
        .map(str::to_string)
}

fn encoding(params: &Value) -> Result<&'static str, String> {
    match params
        .get("encoding")
        .and_then(Value::as_str)
        .unwrap_or("utf8")
    {
        "utf8" => Ok("utf8"),
        "base64" => Ok("base64"),
        _ => Err(format!("{TOOL_NAME}: encoding must be utf8 or base64")),
    }
}

fn decode_content(content: &str, encoding: &str) -> Result<Vec<u8>, String> {
    match encoding {
        "utf8" => Ok(content.as_bytes().to_vec()),
        "base64" => BASE64
            .decode(content)
            .map_err(|_| format!("{TOOL_NAME}: base64 content is invalid")),
        _ => unreachable!("encoding is validated before decode"),
    }
}

fn encode_content(content: &[u8], encoding: &str) -> Result<String, String> {
    match encoding {
        "utf8" => String::from_utf8(content.to_vec())
            .map_err(|_| format!("{TOOL_NAME}: remote file is not UTF-8; request encoding=base64")),
        "base64" => Ok(BASE64.encode(content)),
        _ => unreachable!("encoding is validated before encode"),
    }
}

fn operation_timeout(params: &Value) -> Duration {
    let seconds = params
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TIMEOUT_SECS)
        .clamp(1, MAX_TIMEOUT_SECS);
    Duration::from_secs(seconds)
}

fn max_output_bytes(params: &Value) -> usize {
    params
        .get("max_output_bytes")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)
        .clamp(1024, MAX_OUTPUT_BYTES)
}

fn offset(params: &Value, key: &str) -> u64 {
    params.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    if endpoint != endpoint.trim() {
        return Err("Agent Substrate endpoint cannot contain surrounding whitespace".to_string());
    }
    let url = Url::parse(endpoint)
        .map_err(|_| "Agent Substrate endpoint must be an absolute http(s) URL".to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.username() != ""
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "Agent Substrate endpoint must be an http(s) root URL without credentials, path, query, or fragment"
                .to_string(),
        );
    }
    let host = url
        .host_str()
        .ok_or_else(|| "Agent Substrate endpoint must include a host".to_string())?;
    if url.scheme() == "http" && !is_loopback(host) {
        return Err(
            "insecure Agent Substrate HTTP is permitted only for loopback hosts".to_string(),
        );
    }
    Ok(())
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn validate_dns_label(value: &str, field: &str) -> Result<(), String> {
    let valid = !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !value.starts_with('-')
        && !value.ends_with('-');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "{field} must be a lowercase DNS label up to 63 characters"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingTransport {
        calls: Mutex<Vec<String>>,
        written_contents: Mutex<Vec<Vec<u8>>>,
        process_status: ProcessStatus,
        output_error: bool,
    }

    impl RecordingTransport {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn record(&self, call: impl Into<String>) {
            self.calls.lock().unwrap().push(call.into());
        }

        fn written_contents(&self) -> Vec<Vec<u8>> {
            self.written_contents.lock().unwrap().clone()
        }
    }

    impl Default for RecordingTransport {
        fn default() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                written_contents: Mutex::new(Vec::new()),
                process_status: ProcessStatus::Completed,
                output_error: false,
            }
        }
    }

    #[async_trait]
    impl AgentSubstrateTransport for RecordingTransport {
        async fn create(
            &self,
            environment_id: &str,
            template: EnvironmentTemplate,
        ) -> Result<RemoteEnvironment, String> {
            self.record(format!("create:{environment_id}:{}", template.name));
            Ok(RemoteEnvironment {
                id: environment_id.to_string(),
                atespace: template.atespace,
                status: EnvironmentStatus::Running,
            })
        }

        async fn status(&self, environment_id: &str) -> Result<RemoteEnvironment, String> {
            self.record(format!("status:{environment_id}"));
            Ok(RemoteEnvironment {
                id: environment_id.to_string(),
                atespace: "ate-env".to_string(),
                status: EnvironmentStatus::Running,
            })
        }

        async fn suspend(&self, environment_id: &str) -> Result<(), String> {
            self.record(format!("suspend:{environment_id}"));
            Ok(())
        }

        async fn delete(&self, environment_id: &str) -> Result<(), String> {
            self.record(format!("delete:{environment_id}"));
            Ok(())
        }

        async fn read(
            &self,
            environment_id: &str,
            path: &str,
            _max_bytes: usize,
            _timeout: Duration,
        ) -> Result<Vec<u8>, String> {
            self.record(format!("read:{environment_id}:{path}"));
            Ok(b"read fixture".to_vec())
        }

        async fn write(
            &self,
            environment_id: &str,
            path: &str,
            content: Vec<u8>,
            _timeout: Duration,
        ) -> Result<u64, String> {
            self.record(format!("write:{environment_id}:{path}"));
            self.written_contents.lock().unwrap().push(content.clone());
            Ok(content.len() as u64)
        }

        async fn start(
            &self,
            environment_id: &str,
            _command: Vec<String>,
            _cwd: Option<String>,
        ) -> Result<String, String> {
            self.record(format!("start:{environment_id}"));
            Ok("process-1".to_string())
        }

        async fn process(
            &self,
            environment_id: &str,
            process_id: &str,
        ) -> Result<RemoteProcess, String> {
            self.record(format!("process:{environment_id}:{process_id}"));
            Ok(RemoteProcess {
                process_id: process_id.to_string(),
                status: self.process_status,
                exit_code: 0,
            })
        }

        async fn outputs(
            &self,
            environment_id: &str,
            process_id: &str,
            _follow: bool,
            stdout_offset: u64,
            stderr_offset: u64,
            _max_bytes: usize,
            _timeout: Duration,
        ) -> Result<ProcessOutput, String> {
            self.record(format!("outputs:{environment_id}:{process_id}"));
            if self.output_error {
                return Err("stream timed out".to_string());
            }
            Ok(ProcessOutput {
                stdout: "fixture output".to_string(),
                stderr: String::new(),
                stdout_offset: stdout_offset + 14,
                stderr_offset,
                truncated: false,
            })
        }

        async fn kill(&self, environment_id: &str, process_id: &str) -> Result<i32, String> {
            self.record(format!("kill:{environment_id}:{process_id}"));
            Ok(137)
        }
    }

    fn scope_params(action: &str) -> Value {
        json!({"action": action})
    }

    async fn seed_scope(
        pool: &sqlx::PgPool,
        label: &str,
    ) -> (
        crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope,
        EnvironmentBinding,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!(
            "agent-substrate-{label}-{}",
            Uuid::new_v4().simple()
        ))
        .bind(format!("Agent Substrate {label}"))
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,$2,1) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("Agent Substrate {label}"))
        .fetch_one(pool)
        .await
        .expect("seed task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("seed run");
        let run_scope = crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope::new(
            pool.clone(),
            company_id,
            Some(task_id),
            run_id,
            format!("agent-substrate-{label}"),
        )
        .expect("valid Company OS scope");
        (
            run_scope,
            EnvironmentBinding {
                company_id,
                task_id,
                run_id,
            },
        )
    }

    fn execution_context(
        run_scope: &crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope,
        turn: u64,
        call_id: &str,
    ) -> ToolExecutionContext {
        ToolExecutionContext::for_company_call(run_scope.call(turn), call_id)
    }

    #[test]
    fn binding_is_deterministic_dns_safe_and_scope_specific() {
        let binding = EnvironmentBinding {
            company_id: Uuid::parse_str("b024e29a-76e6-40e1-927d-2d8313952c93").unwrap(),
            task_id: Uuid::parse_str("9f9e1ca1-16c6-476e-a8f5-0f51b746c047").unwrap(),
            run_id: Uuid::parse_str("3d776aeb-5aa9-4467-ac02-1fdd9cb13a75").unwrap(),
        };
        let environment_id = binding.environment_id();
        assert!(environment_id.starts_with("hsm-"));
        assert!(environment_id.len() <= 63);
        assert!(environment_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'));

        let mut other = binding.clone();
        other.run_id = Uuid::parse_str("0d7b2d0e-a50b-4792-bdcc-f14a460ce209").unwrap();
        assert_ne!(environment_id, other.environment_id());
    }

    #[test]
    fn endpoint_validation_rejects_unsafe_or_ambiguous_addresses() {
        assert!(AgentSubstrateConfig::new(
            "http://127.0.0.1:17777".to_string(),
            "ate-env".to_string(),
            None,
            Duration::from_secs(30),
        )
        .is_ok());
        assert!(AgentSubstrateConfig::new(
            "http://example.test".to_string(),
            "ate-env".to_string(),
            None,
            Duration::from_secs(30),
        )
        .is_err());
        assert!(AgentSubstrateConfig::new(
            "https://example.test/not-root".to_string(),
            "ate-env".to_string(),
            None,
            Duration::from_secs(30),
        )
        .is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn create_is_scope_bound_and_receipt_ready(pool: sqlx::PgPool) {
        let transport = Arc::new(RecordingTransport::default());
        let tool = CompanyAgentSubstrateTool::with_transport(transport.clone());
        let (run_scope, binding) = seed_scope(&pool, "create").await;

        let output = tool
            .execute_with_context(
                scope_params("create"),
                &execution_context(&run_scope, 1, "create-call"),
            )
            .await;

        assert!(output.success, "{:?}", output.error);
        let environment_id = output
            .metadata
            .as_ref()
            .and_then(|value| value.pointer("/binding/environment_id"))
            .and_then(Value::as_str)
            .unwrap();
        assert!(transport
            .calls()
            .iter()
            .any(|call| call == &format!("create:{environment_id}:default-template")));
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.get("schema")),
            Some(&json!("company_os.agent_substrate.v1"))
        );
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.pointer("/binding/company_id")),
            Some(&json!(binding.company_id))
        );
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_agent_substrate_operation_events
             WHERE company_id=$1 ORDER BY sequence DESC LIMIT 1",
        )
        .bind(binding.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "applied");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn suspend_refuses_when_a_tracked_process_is_running(pool: sqlx::PgPool) {
        let transport = Arc::new(RecordingTransport {
            process_status: ProcessStatus::Running,
            ..Default::default()
        });
        let tool = CompanyAgentSubstrateTool::with_transport(transport.clone());
        let (run_scope, binding) = seed_scope(&pool, "suspend").await;
        let mut launch = scope_params("shell");
        launch["command"] = json!("sleep 60");
        launch["background"] = json!(true);
        let launched = tool
            .execute_with_context(launch, &execution_context(&run_scope, 1, "launch-call"))
            .await;
        assert!(launched.success, "{:?}", launched.error);

        let output = tool
            .execute_with_context(
                scope_params("suspend"),
                &execution_context(&run_scope, 2, "suspend-call"),
            )
            .await;

        assert!(!output.success);
        assert!(output.error.unwrap().contains("refusing suspension"));
        assert!(transport
            .calls()
            .iter()
            .any(|call| call.contains("process:")));
        assert!(!transport
            .calls()
            .iter()
            .any(|call| call.starts_with("suspend:")));
        let refusal: Value = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
            "SELECT payload FROM task_events
             WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(binding.company_id)
        .bind(binding.task_id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .0;
        assert_eq!(refusal["reason"], "agent_substrate_active_process");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn foreground_shell_marks_an_unknown_remote_outcome_for_reconciliation(
        pool: sqlx::PgPool,
    ) {
        let transport = Arc::new(RecordingTransport {
            output_error: true,
            ..Default::default()
        });
        let tool = CompanyAgentSubstrateTool::with_transport(transport.clone());
        let (run_scope, binding) = seed_scope(&pool, "unknown-shell").await;
        let mut params = scope_params("shell");
        params["command"] = json!("echo example");

        let output = tool
            .execute_with_context(
                params,
                &execution_context(&run_scope, 1, "unknown-shell-call"),
            )
            .await;

        assert!(!output.success);
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.pointer("/detail/reconciliation_required")),
            Some(&json!(true))
        );
        assert!(transport
            .calls()
            .iter()
            .any(|call| call.starts_with("kill:")));
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_agent_substrate_operation_events event
             JOIN company_agent_substrate_operations operation
               ON operation.company_id=event.company_id AND operation.id=event.operation_id
             WHERE operation.company_id=$1 ORDER BY event.sequence DESC LIMIT 1",
        )
        .bind(binding.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciliation_required");

        let mut blocked_write = scope_params("write");
        blocked_write["path"] = json!("/workspace/blocked.txt");
        blocked_write["content"] = json!("must not replay");
        let blocked = tool
            .execute_with_context(
                blocked_write,
                &execution_context(&run_scope, 2, "blocked-after-unknown"),
            )
            .await;
        assert!(!blocked.success);
        assert!(blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("replay blocked")));

        let reconciled = tool
            .execute_with_context(
                scope_params("reconcile"),
                &execution_context(&run_scope, 3, "reconcile-shell"),
            )
            .await;
        assert!(reconciled.success, "{:?}", reconciled.error);
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_agent_substrate_operation_events event
             JOIN company_agent_substrate_operations operation
               ON operation.company_id=event.company_id AND operation.id=event.operation_id
             WHERE operation.company_id=$1 ORDER BY event.sequence DESC LIMIT 1",
        )
        .bind(binding.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciled");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn foreground_shell_requires_a_terminal_remote_process(pool: sqlx::PgPool) {
        let transport = Arc::new(RecordingTransport {
            process_status: ProcessStatus::Running,
            ..Default::default()
        });
        let tool = CompanyAgentSubstrateTool::with_transport(transport.clone());
        let (run_scope, _) = seed_scope(&pool, "nonterminal-shell").await;
        let mut params = scope_params("shell");
        params["command"] = json!("echo example");

        let output = tool
            .execute_with_context(
                params,
                &execution_context(&run_scope, 1, "nonterminal-shell-call"),
            )
            .await;

        assert!(!output.success);
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.pointer("/detail/reconciliation_required")),
            Some(&json!(true))
        );
        assert_eq!(
            output
                .metadata
                .as_ref()
                .and_then(|value| value.pointer("/detail/reason")),
            Some(&json!("process_not_terminal"))
        );
        assert!(transport
            .calls()
            .iter()
            .any(|call| call.starts_with("process:")));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn write_preserves_empty_and_whitespace_content(pool: sqlx::PgPool) {
        let transport = Arc::new(RecordingTransport::default());
        let tool = CompanyAgentSubstrateTool::with_transport(transport.clone());
        let (run_scope, _) = seed_scope(&pool, "write-content").await;

        let mut whitespace = scope_params("write");
        whitespace["path"] = json!("/workspace/example.txt");
        whitespace["content"] = json!("  keep this newline\n");
        assert!(
            tool.execute_with_context(
                whitespace,
                &execution_context(&run_scope, 1, "whitespace-write")
            )
            .await
            .success
        );

        let mut empty = scope_params("write");
        empty["path"] = json!("/workspace/empty.txt");
        empty["content"] = json!("");
        assert!(
            tool.execute_with_context(empty, &execution_context(&run_scope, 2, "empty-write"))
                .await
                .success
        );

        assert_eq!(
            transport.written_contents(),
            vec![b"  keep this newline\n".to_vec(), Vec::new()]
        );
    }

    #[test]
    fn descriptor_requires_the_existing_external_mutation_policy() {
        let tool = CompanyAgentSubstrateTool::new();
        let descriptor = tool.descriptor();
        assert_eq!(
            descriptor.annotations.effect.as_deref(),
            Some("external_mutation")
        );
        assert_eq!(
            descriptor.annotations.approval.as_deref(),
            Some("runtime_policy")
        );
        assert!(descriptor
            .annotations
            .permissions
            .iter()
            .any(|permission| permission == "network:write"));
        assert!(descriptor.input_schema["properties"]
            .get("company_id")
            .is_none());
        assert_eq!(
            tool.annotations_for_call(&json!({"action": "status"}))
                .permissions,
            vec!["network:read"]
        );
        assert_eq!(
            tool.annotations_for_call(&json!({"action": "shell"}))
                .permissions,
            vec!["subprocess:execute", "network:write"]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn live_registry_supplies_authoritative_scope(pool: sqlx::PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY_ID",
            "agent-substrate-registry-test",
        );
        let transport = Arc::new(RecordingTransport::default());
        let tool = Arc::new(CompanyAgentSubstrateTool::with_transport(transport.clone()));
        let (run_scope, binding) = seed_scope(&pool, "registry-authority").await;
        let mut registry = crate::tools::ToolRegistry::new_with_permissions(
            crate::tools::tool_permissions::ToolPermissionContext::permissive(),
        );
        registry.register(tool);
        registry.set_private_tool_cycle_journal_scope(run_scope);
        let call = crate::tools::ToolCall {
            name: TOOL_NAME.into(),
            parameters: scope_params("status"),
            call_id: "registry-authority-status".into(),
            harness_run: None,
            idempotency_key: Some("registry-authority-status".into()),
        };
        registry
            .bind_private_tool_cycle_call(&call.call_id, 1)
            .expect("bind authoritative registry call");

        let result = registry.execute(call).await;

        assert!(result.output.success, "{:?}", result.output.error);
        let expected_environment_id = binding.environment_id();
        assert!(transport
            .calls()
            .iter()
            .any(|call| call == &format!("status:{expected_environment_id}")));
        assert_eq!(
            result
                .output
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.pointer("/binding/run_id")),
            Some(&json!(binding.run_id))
        );
    }
}
