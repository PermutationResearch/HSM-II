//! Governed MCP bridge for the OpenRouter ACP lane.
//!
//! The adapter deliberately owns no Company OS credentials.  It launches the
//! broker with the server-issued, non-secret grant already present in its
//! environment, discovers the broker's MCP catalog, applies the explicit
//! allowlist, and exposes only those definitions to the provider transport.
//! Every call is serialized over the broker-owned stdio MCP process and is
//! journaled before/after execution.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Write,
    sync::Arc,
    time::Duration,
};

use hsm_agent_tools::{
    mcp_protocol::{McpClientSession, McpDiscoveredTool, McpProtocolError},
    Tool, ToolContext, ToolDefinition, ToolExecution, ToolInput, Tools,
};
use hsm_agent_transport::{ProviderToolCall, ToolAdmission, ToolExecutionJournal};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
    time::timeout,
};

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const MCP_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const MCP_CALL_TIMEOUT: Duration = Duration::from_secs(300);
const MCP_MAX_TOOLS: usize = 40;

#[derive(Debug, thiserror::Error)]
pub enum McpBridgeError {
    #[error("MCP bridge is not configured: {0}")]
    Configuration(String),
    #[error("MCP bridge protocol failed: {0}")]
    Protocol(String),
    #[error("MCP bridge I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("MCP bridge JSON failed: {0}")]
    Json(#[from] serde_json::Error),
}

struct McpConnection {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    session: McpClientSession,
}

impl McpConnection {
    async fn connect(executable: &str) -> Result<(Self, Vec<McpDiscoveredTool>), McpBridgeError> {
        let mut child = Command::new(executable)
            .arg("--mcp")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                McpBridgeError::Configuration(format!(
                    "could not launch Company OS provider broker `{executable}`: {error}"
                ))
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpBridgeError::Configuration("MCP broker has no stdin".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpBridgeError::Configuration("MCP broker has no stdout".to_owned()))?;
        let session = McpClientSession::new(
            MCP_PROTOCOL_VERSION,
            "hsm-acp-company-os-bridge",
            env!("CARGO_PKG_VERSION"),
        )
        .map_err(protocol_error)?;
        let mut connection = Self {
            _child: child,
            stdin,
            stdout: BufReader::new(stdout),
            session,
        };

        let initialize = connection
            .session
            .initialize_request()
            .map_err(protocol_error)?;
        let initialize_id = request_id(&initialize)?;
        connection.write_request(&initialize).await?;
        let response = connection
            .read_response(initialize_id, MCP_STARTUP_TIMEOUT)
            .await?;
        connection
            .session
            .accept_initialize(&response)
            .map_err(protocol_error)?;

        let initialized = connection
            .session
            .initialized_notification()
            .map_err(protocol_error)?;
        connection.write_request(&initialized).await?;

        let mut cursor = None;
        let mut discovered = Vec::new();
        loop {
            let request = connection
                .session
                .tools_list_request(cursor.as_deref())
                .map_err(protocol_error)?;
            let id = request_id(&request)?;
            connection.write_request(&request).await?;
            let response = connection.read_response(id, MCP_STARTUP_TIMEOUT).await?;
            let page = connection
                .session
                .accept_tools_list(&response)
                .map_err(protocol_error)?;
            discovered.extend(page.tools);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        Ok((connection, discovered))
    }

    async fn call(
        &mut self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<(String, bool), McpBridgeError> {
        let request = self
            .session
            .tool_call_request(name, arguments)
            .map_err(protocol_error)?;
        let id = request_id(&request)?;
        self.write_request(&request).await?;
        let response = self.read_response(id, MCP_CALL_TIMEOUT).await?;
        let result = self
            .session
            .accept_tool_call(&response)
            .map_err(protocol_error)?;
        let text = if result.text.is_empty() {
            result
                .structured_content
                .map(|value| value.to_string())
                .unwrap_or_default()
        } else {
            result.text
        };
        Ok((text, result.is_error))
    }

    async fn write_request(&mut self, request: &Value) -> Result<(), McpBridgeError> {
        let mut encoded = serde_json::to_vec(request)?;
        encoded.push(b'\n');
        self.stdin.write_all(&encoded).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn read_response(
        &mut self,
        expected_id: u64,
        deadline: Duration,
    ) -> Result<Value, McpBridgeError> {
        let read = async {
            loop {
                let mut line = String::new();
                let count = self.stdout.read_line(&mut line).await?;
                if count == 0 {
                    return Err(McpBridgeError::Protocol(
                        "Company OS MCP broker exited before its response".to_owned(),
                    ));
                }
                let value: Value = serde_json::from_str(line.trim_end())?;
                // MCP servers may emit notifications while a request is in
                // flight. Ignore only notifications; a mismatched response
                // is a cross-session/protocol failure and must stop the turn.
                if value.get("id").is_none() {
                    continue;
                }
                if value.get("id").and_then(Value::as_u64) != Some(expected_id) {
                    return Err(McpBridgeError::Protocol(format!(
                        "MCP response id does not match request {expected_id}"
                    )));
                }
                return Ok(value);
            }
        };
        timeout(deadline, read)
            .await
            .map_err(|_| McpBridgeError::Protocol("MCP broker response timed out".to_owned()))?
    }
}

fn request_id(request: &Value) -> Result<u64, McpBridgeError> {
    request
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or_else(|| McpBridgeError::Protocol("MCP request has no numeric id".to_owned()))
}

fn protocol_error(error: McpProtocolError) -> McpBridgeError {
    McpBridgeError::Protocol(error.to_string())
}

#[derive(Clone)]
struct McpToolSpec {
    name: String,
    definition: ToolDefinition,
}

#[derive(Clone)]
pub(crate) struct McpToolCatalog {
    bridge: Arc<Mutex<McpConnection>>,
    tools: Arc<Vec<McpToolSpec>>,
}

impl McpToolCatalog {
    /// Returns `Ok(None)` for ordinary/local runs. Governed OpenRouter sets
    /// `HSM_ACP_MCP_REQUIRED=1`, making a missing broker or empty allowlist a
    /// hard launch error rather than a silent text-only degradation.
    pub(crate) async fn from_environment() -> Result<Option<Self>, McpBridgeError> {
        if std::env::var("HSM_ACP_MCP_REQUIRED").ok().as_deref() != Some("1") {
            return Ok(None);
        }
        let executable = std::env::var("HSM_ACP_MCP_BROKER_EXECUTABLE")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                McpBridgeError::Configuration(
                    "HSM_ACP_MCP_BROKER_EXECUTABLE is required".to_owned(),
                )
            })?;
        let allowlist = parse_allowlist(&std::env::var("HSM_ACP_MCP_TOOLS").map_err(|_| {
            McpBridgeError::Configuration("HSM_ACP_MCP_TOOLS is required".to_owned())
        })?)?;
        let (connection, discovered) = McpConnection::connect(&executable).await?;
        let allowed = allowlist.iter().collect::<HashSet<_>>();
        let mut specs = Vec::new();
        for tool in discovered {
            if !allowed.contains(&tool.name) {
                continue;
            }
            specs.push(McpToolSpec {
                name: tool.name.clone(),
                definition: tool_definition(&tool),
            });
        }
        if specs.is_empty() {
            return Err(McpBridgeError::Configuration(
                "Company OS MCP broker advertised no tools in the admitted allowlist".to_owned(),
            ));
        }
        Ok(Some(Self {
            bridge: Arc::new(Mutex::new(connection)),
            tools: Arc::new(specs),
        }))
    }

    pub(crate) fn build_tools(&self) -> Result<Tools, McpBridgeError> {
        let mut builder = Tools::builder();
        for spec in self.tools.iter().cloned() {
            builder = builder.tool(McpTool {
                bridge: Arc::clone(&self.bridge),
                spec,
            });
        }
        builder
            .build()
            .map_err(|error| McpBridgeError::Configuration(error.to_string()))
    }
}

fn parse_allowlist(raw: &str) -> Result<Vec<String>, McpBridgeError> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for name in raw
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        if name.len() > 128
            || name.chars().any(|character| {
                !(character.is_ascii_alphanumeric() || character == '_' || character == '-')
            })
        {
            return Err(McpBridgeError::Configuration(format!(
                "MCP allowlist tool name `{name}` is invalid"
            )));
        }
        if !seen.insert(name.to_owned()) {
            return Err(McpBridgeError::Configuration(format!(
                "MCP allowlist contains duplicate tool `{name}`"
            )));
        }
        names.push(name.to_owned());
    }
    if names.is_empty() {
        return Err(McpBridgeError::Configuration(
            "MCP allowlist must contain at least one tool".to_owned(),
        ));
    }
    if names.len() > MCP_MAX_TOOLS {
        return Err(McpBridgeError::Configuration(format!(
            "MCP allowlist exceeds the {MCP_MAX_TOOLS}-tool ceiling"
        )));
    }
    Ok(names)
}

fn tool_definition(tool: &McpDiscoveredTool) -> ToolDefinition {
    let mut definition = ToolDefinition::function(
        tool.name.clone(),
        tool.description.clone(),
        Value::Object(tool.input_schema.clone()),
    );
    if let Some(schema) = tool.output_schema.clone() {
        definition = definition.with_output_schema(Value::Object(schema));
    }
    definition
}

struct McpTool {
    bridge: Arc<Mutex<McpConnection>>,
    spec: McpToolSpec,
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.spec.name
    }

    fn definition(&self) -> ToolDefinition {
        self.spec.definition.clone()
    }

    async fn execute(&self, input: ToolInput, _context: ToolContext<'_>) -> ToolExecution {
        let raw = match input.function_json() {
            Ok(raw) => raw,
            Err(error) => return ToolExecution::error(error.to_string()),
        };
        let arguments: Map<String, Value> = match serde_json::from_str(raw.get()) {
            Ok(arguments) => arguments,
            Err(error) => return ToolExecution::error(format!("invalid MCP arguments: {error}")),
        };
        let mut bridge = self.bridge.lock().await;
        match bridge.call(&self.spec.name, arguments).await {
            Ok((output, is_error)) if is_error => ToolExecution::error(output),
            Ok((output, _)) => ToolExecution::text(output),
            Err(error) => ToolExecution::error(error.to_string()),
        }
    }
}

/// Append-only tool-cycle evidence. Raw arguments/results are intentionally
/// omitted; their digests and bounded sizes let the Company OS receipt prove
/// which call occurred without copying business data into provider logs.
pub(crate) struct McpToolJournal {
    file: Arc<File>,
    binding: Option<Value>,
    in_flight: Mutex<HashMap<String, ()>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_is_explicit_bounded_and_duplicate_free() {
        assert_eq!(
            parse_allowlist(" company_os_health,company_os_dashboard ").unwrap(),
            vec!["company_os_health", "company_os_dashboard"]
        );
        assert!(parse_allowlist("company_os_health,company_os_health").is_err());
        assert!(parse_allowlist("company.os_health").is_err());
        assert!(parse_allowlist("").is_err());
    }

    #[test]
    fn allowlist_ceiling_fails_closed() {
        let names = (0..=MCP_MAX_TOOLS)
            .map(|index| format!("company_os_tool_{index}"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(parse_allowlist(&names).is_err());
    }

    #[test]
    fn discovered_definition_preserves_input_and_output_schemas() {
        let discovered = McpDiscoveredTool {
            name: "company_os_health".into(),
            title: Some("Health".into()),
            description: "read-only health".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {"scope": {"type": "string"}}
            })
            .as_object()
            .cloned()
            .unwrap(),
            output_schema: Some(
                serde_json::json!({"type": "object"})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ),
        };
        let definition = tool_definition(&discovered);
        assert_eq!(definition.name, "company_os_health");
        assert_eq!(definition.description.as_str(), "read-only health");
        assert!(definition.output_schema.is_some());
    }
}

impl McpToolJournal {
    pub(crate) fn new(file: Arc<File>, binding: Option<Value>) -> Self {
        Self {
            file,
            binding,
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    fn call_key(session_id: &str, turn: u64, call: &ProviderToolCall) -> String {
        format!("{session_id}:{turn}:{}", call.id)
    }

    fn digest(value: &str) -> String {
        let mut digest = Sha256::new();
        digest.update(value.as_bytes());
        format!("sha256:{:x}", digest.finalize())
    }

    fn append(&self, record: Value) -> Result<(), String> {
        let mut encoded = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
        encoded.push(b'\n');
        let mut file = &*self.file;
        file.write_all(&encoded)
            .map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl ToolExecutionJournal for McpToolJournal {
    async fn admit(
        &self,
        session_id: &str,
        turn: u64,
        call: &ProviderToolCall,
        _trace: &hsm_agent_transport::TraceContext,
    ) -> Result<ToolAdmission, String> {
        let key = Self::call_key(session_id, turn, call);
        let mut in_flight = self.in_flight.lock().await;
        if in_flight.insert(key.clone(), ()).is_some() {
            return Ok(ToolAdmission::ReconciliationRequired(
                "duplicate MCP tool call has no proven durable result".to_owned(),
            ));
        }
        drop(in_flight);
        self.append(serde_json::json!({
            "schema": "hsm.headless-provider-journal.v1",
            "kind": "mcp_tool_admitted",
            "session_id": session_id,
            "turn": turn,
            "call_id": call.id,
            "tool": call.name,
            "arguments_sha256": Self::digest(&call.arguments),
            "argument_bytes": call.arguments.len(),
            "host_model_binding": self.binding.clone(),
        }))?;
        Ok(ToolAdmission::Execute)
    }

    async fn complete(
        &self,
        session_id: &str,
        turn: u64,
        call: &ProviderToolCall,
        result: &ToolExecution,
        _trace: &hsm_agent_transport::TraceContext,
    ) -> Result<(), String> {
        let key = Self::call_key(session_id, turn, call);
        self.in_flight.lock().await.remove(&key);
        self.append(serde_json::json!({
            "schema": "hsm.headless-provider-journal.v1",
            "kind": "mcp_tool_completed",
            "session_id": session_id,
            "turn": turn,
            "call_id": call.id,
            "tool": call.name,
            "success": result.success,
            "tool_policy": result.tool_policy,
            "result_sha256": Self::digest(&result.output),
            "result_bytes": result.output.len(),
            "host_model_binding": self.binding.clone(),
        }))
    }
}
