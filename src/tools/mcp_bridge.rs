//! Register Hermes-style HTTP MCP tools on the personal-agent [`super::ToolRegistry`].
//!
//! Loads enabled plugin manifests (same as coder assistant), maps MCP providers to
//! JSON-RPC `tools/call` at the manifest endpoint. Optional runtime discovery via
//! `tools/list` when `HSM_PERSONAL_MCP_DISCOVER=1`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{json, Map, Value};
use tracing::{info, warn};

use super::{Tool, ToolOutput, ToolRegistry};
use crate::coder_assistant::plugin_lifecycle::PluginManager;
use crate::coder_assistant::schemas::{
    ObjectSchema, ParameterType, ToolProviderKind, ToolProviderRuntime, ToolSchema,
};
use crate::tools::connector_runtime::{auth_header, enforce_policy};
use crate::tools::security::validate_outbound_url;

fn unix_now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn param_type_str(t: &ParameterType) -> &'static str {
    match t {
        ParameterType::String => "string",
        ParameterType::Integer => "integer",
        ParameterType::Number => "number",
        ParameterType::Boolean => "boolean",
        ParameterType::Array => "array",
        ParameterType::Object => "object",
    }
}

/// JSON Schema `parameters` object for [`Tool::parameters_schema`].
pub fn coder_tool_schema_to_parameters_json(schema: &ToolSchema) -> Value {
    let mut props = Map::new();
    for (k, ps) in &schema.parameters.properties {
        let mut prop = json!({
            "type": param_type_str(&ps.param_type),
            "description": ps.description,
        });
        if let Some(def) = &ps.default {
            prop.as_object_mut()
                .expect("object")
                .insert("default".to_string(), def.clone());
        }
        if let Some(en) = &ps.enum_values {
            prop.as_object_mut()
                .expect("object")
                .insert("enum".to_string(), json!(en));
        }
        props.insert(k.clone(), prop);
    }
    json!({
        "type": "object",
        "properties": props,
        "required": schema.required,
    })
}

struct DecodedMcpToolResult {
    text: String,
    data: Option<Value>,
}

fn decode_mcp_tool_result(body: &str) -> Result<DecodedMcpToolResult, String> {
    let parsed = match serde_json::from_str::<Value>(body) {
        Ok(v) => v,
        Err(_) => {
            return Ok(DecodedMcpToolResult {
                text: body.to_string(),
                data: None,
            });
        }
    };

    if let Some(err) = parsed.get("error") {
        return Err(err.to_string());
    }

    let value = parsed.get("result").unwrap_or(&parsed);

    if value
        .get("isError")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return Err(value.to_string());
    }

    if let Some(out) = value.get("output").and_then(|v| v.as_str()) {
        return Ok(DecodedMcpToolResult {
            text: out.to_string(),
            data: value.get("structuredContent").cloned(),
        });
    }
    let structured = value.get("structuredContent").cloned();
    if let Some(content) = value.get("content") {
        if let Some(text) = content.as_str() {
            return Ok(DecodedMcpToolResult {
                text: text.to_string(),
                data: structured,
            });
        }
        if let Some(items) = content.as_array() {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|it| it.get("text").and_then(|t| t.as_str()))
                .map(|s| s.to_string())
                .collect();
            if !parts.is_empty() {
                return Ok(DecodedMcpToolResult {
                    text: parts.join("\n"),
                    data: structured,
                });
            }
        }
    }
    if let Some(sc) = value.get("structuredContent") {
        return Ok(DecodedMcpToolResult {
            text: serde_json::to_string_pretty(sc).unwrap_or_else(|_| sc.to_string()),
            data: Some(sc.clone()),
        });
    }

    let text = match value {
        Value::String(s) => s.clone(),
        _ => serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
    };
    Ok(DecodedMcpToolResult { text, data: None })
}

/// Single MCP tool backed by HTTP JSON-RPC `tools/call`.
pub struct McpHttpTool {
    endpoint: String,
    connector_ref: Option<String>,
    tool_name: String,
    description: String,
    parameters_schema: Value,
}

impl McpHttpTool {
    pub fn new(endpoint: impl Into<String>, schema: &ToolSchema) -> Self {
        Self {
            endpoint: endpoint.into(),
            connector_ref: None,
            tool_name: schema.name.clone(),
            description: schema.description.clone(),
            parameters_schema: coder_tool_schema_to_parameters_json(schema),
        }
    }

    pub fn from_discovered(
        endpoint: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        let mut params = input_schema;
        if !params.is_object() || params.get("type").is_none() {
            params = json!({
                "type": "object",
                "properties": {},
                "required": []
            });
        }
        Self {
            endpoint: endpoint.into(),
            connector_ref: None,
            tool_name: name.into(),
            description: description.into(),
            parameters_schema: params,
        }
    }

    pub fn with_connector_ref(mut self, connector_ref: Option<String>) -> Self {
        self.connector_ref = connector_ref
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        self
    }
}

#[async_trait]
impl Tool for McpHttpTool {
    fn name(&self) -> &str {
        &self.tool_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.parameters_schema.clone()
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let client = match reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(format!("MCP HTTP client: {e}")),
        };
        let endpoint = match validate_outbound_url(&self.endpoint) {
            Ok(u) => u,
            Err(e) => return ToolOutput::error(format!("MCP endpoint blocked by SSRF guard: {e}")),
        };

        let request_body = json!({
            "jsonrpc": "2.0",
            "id": format!("mcp-{}-{}", self.tool_name, unix_now()),
            "method": "tools/call",
            "params": {
                "name": self.tool_name,
                "arguments": params,
            }
        });
        if let Some(ref connector_ref) = self.connector_ref {
            let host = endpoint.host_str().unwrap_or_default().to_string();
            if let Err(e) = enforce_policy(connector_ref, "POST", &host) {
                return ToolOutput::error(format!("Connector policy blocked MCP call: {e}"));
            }
        }
        let mut req = client.post(endpoint).json(&request_body);
        if let Some(ref connector_ref) = self.connector_ref {
            if let Some((name, value)) = auth_header(connector_ref) {
                req = req.header(name, value);
            }
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return ToolOutput::error(format!("MCP request failed: {e}")),
        };

        let status = resp.status();
        let body = match resp.text().await {
            Ok(b) => b,
            Err(e) => return ToolOutput::error(format!("MCP body read failed: {e}")),
        };

        if !status.is_success() {
            return ToolOutput::error(format!("MCP HTTP {}: {}", status.as_u16(), body));
        }

        match decode_mcp_tool_result(&body) {
            Ok(decoded) => {
                let mut output = ToolOutput::success(decoded.text)
                    .with_metadata(json!({ "provider": "mcp_http" }));
                if let Some(data) = decoded.data {
                    output = output.with_data(data);
                }
                output
            }
            Err(e) => ToolOutput::error(e),
        }
    }
}

fn mcp_endpoint(
    manifest: &crate::coder_assistant::plugin_lifecycle::PluginManifest,
) -> Option<String> {
    let p = &manifest.provider;
    if p.kind != ToolProviderKind::Mcp {
        return None;
    }
    match p.runtime.as_ref() {
        Some(ToolProviderRuntime::Http) | None => {}
        _ => return None,
    }
    p.endpoint.clone().filter(|e| !e.trim().is_empty())
}

async fn discover_tools_list(endpoint: &str) -> Option<Vec<Value>> {
    let endpoint = validate_outbound_url(endpoint).ok()?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let body = json!({
        "jsonrpc": "2.0",
        "id": format!("list-{}", unix_now()),
        "method": "tools/list",
        "params": filter_discover_params(),
    });
    let resp = client.post(endpoint).json(&body).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let tools = v
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(|t| t.as_array())
        .cloned()?;
    Some(tools)
}

/// Some MCP servers expect `params: {}`; others accept omitted. Send empty object.
fn filter_discover_params() -> Value {
    json!({})
}

fn personal_mcp_discovery_enabled() -> bool {
    std::env::var("HSM_PERSONAL_MCP_DISCOVER")
        .map(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

fn enabled_mcp_manifests_with_security(
    scan_security: bool,
) -> Result<Vec<crate::coder_assistant::plugin_lifecycle::PluginManifest>, String> {
    let manager = PluginManager::from_env();
    let manifests = if scan_security {
        manager.list_manifests()
    } else {
        manager.list_manifests_for_diagnostics()
    };
    manifests
        .map(|manifests| {
            manifests
                .into_iter()
                .filter(|manifest| {
                    manifest.enabled && manifest.provider.kind == ToolProviderKind::Mcp
                })
                .collect()
        })
        .map_err(|error| format!("plugin manifests: {error}"))
}

fn enabled_mcp_manifests(
) -> Result<Vec<crate::coder_assistant::plugin_lifecycle::PluginManifest>, String> {
    enabled_mcp_manifests_with_security(true)
}

fn enabled_mcp_manifests_for_projection(
) -> Result<Vec<crate::coder_assistant::plugin_lifecycle::PluginManifest>, String> {
    enabled_mcp_manifests_with_security(false)
}

/// Return source-backed MCP metadata without calling a remote `tools/list`
/// endpoint.  The runtime may discover additional tools asynchronously during
/// agent startup; the projection marks that portion as deferred instead of
/// pretending a synchronous composition dump is network-complete.
pub fn personal_mcp_manifest_projection() -> Result<Vec<Value>, String> {
    let discover = personal_mcp_discovery_enabled();
    Ok(enabled_mcp_manifests_for_projection()?
        .into_iter()
        .map(|manifest| {
            let endpoint_configured = mcp_endpoint(&manifest).is_some();
            json!({
                "plugin_id": manifest.id,
                "provider_id": manifest.provider.id,
                "kind": "mcp",
                "endpoint_configured": endpoint_configured,
                "declared_tools": manifest.tools.iter().map(|tool| tool.name.clone()).collect::<Vec<_>>(),
                "discovery_enabled": discover,
                "discovery_completeness": if discover {
                    "deferred_network_tools_list"
                } else {
                    "manifest_only"
                },
                "source": "src/tools/mcp_bridge.rs::register_personal_mcp_tools",
            })
        })
        .collect())
}

/// Register the non-network portion of the personal MCP tool surface.  This
/// is shared by the real async bootstrap and the synchronous composition
/// projector so manifest-declared tools cannot silently disappear from the
/// diagnostic catalog.
fn register_mcp_manifest_tools_from_manifests(
    registry: &mut ToolRegistry,
    manifests: &[crate::coder_assistant::plugin_lifecycle::PluginManifest],
    warn_collisions: bool,
) -> usize {
    let mut registered = 0usize;
    for manifest in manifests {
        let Some(endpoint) = mcp_endpoint(manifest) else {
            continue;
        };
        for tool in &manifest.tools {
            if registry.has(&tool.name) {
                if warn_collisions {
                    warn!(
                        target: "hsm_personal_mcp",
                        plugin = %manifest.id,
                        tool = %tool.name,
                        "skipping MCP tool: name collides with native tool"
                    );
                }
                continue;
            }
            registry.register(Arc::new(
                McpHttpTool::new(&endpoint, tool)
                    .with_connector_ref(Some(manifest.provider.id.clone())),
            ));
            registered += 1;
        }
    }
    registered
}

pub fn register_personal_mcp_manifest_tools(registry: &mut ToolRegistry) -> Result<usize, String> {
    let manifests = enabled_mcp_manifests()?;
    Ok(register_mcp_manifest_tools_from_manifests(
        registry, &manifests, true,
    ))
}

/// Register manifest-declared MCP tools for the read-only composition
/// projection. This path validates checksums but deliberately skips the
/// runtime vulnerability-report writer; no diagnostic dump should mutate
/// plugin state.
pub fn register_personal_mcp_manifest_tools_for_projection(
    registry: &mut ToolRegistry,
) -> Result<usize, String> {
    let manifests = enabled_mcp_manifests_for_projection()?;
    Ok(register_mcp_manifest_tools_from_manifests(
        registry, &manifests, false,
    ))
}

fn discovered_tool_to_mcp_tool(endpoint: &str, tool: &Value) -> Option<Arc<dyn Tool>> {
    let name = tool.get("name")?.as_str()?.to_string();
    let description = tool
        .get("description")
        .and_then(|d| d.as_str())
        .unwrap_or("MCP tool (discovered)")
        .to_string();
    let input = tool
        .get("inputSchema")
        .cloned()
        .or_else(|| tool.get("parameters").cloned())
        .unwrap_or_else(|| {
            json!({
                "type": "object",
                "properties": {},
                "required": []
            })
        });
    Some(Arc::new(McpHttpTool::from_discovered(
        endpoint,
        name,
        description,
        input,
    )))
}

fn blank_object_schema() -> ObjectSchema {
    ObjectSchema {
        schema_type: "object".to_string(),
        properties: HashMap::new(),
    }
}

/// Fallback schema when `tools/list` returns tools without `inputSchema`.
fn minimal_schema(name: &str, description: &str) -> ToolSchema {
    ToolSchema {
        name: name.to_string(),
        description: description.to_string(),
        parameters: blank_object_schema(),
        required: vec![],
    }
}

/// Register MCP tools from enabled plugin manifests; optionally merge `tools/list` discovery.
pub async fn register_personal_mcp_tools(registry: &mut ToolRegistry) {
    let discover = personal_mcp_discovery_enabled();
    let manifests = match enabled_mcp_manifests() {
        Ok(m) => m,
        Err(e) => {
            warn!(target: "hsm_personal_mcp", "plugin manifests: {}", e);
            return;
        }
    };

    let registered_from_manifest =
        register_mcp_manifest_tools_from_manifests(registry, &manifests, true) as u32;
    let mut registered_from_discover = 0u32;

    for manifest in manifests {
        if !manifest.enabled {
            continue;
        }
        let Some(endpoint) = mcp_endpoint(&manifest) else {
            continue;
        };

        if discover {
            if let Some(listed) = discover_tools_list(&endpoint).await {
                for item in listed {
                    let name = match item.get("name").and_then(|n| n.as_str()) {
                        Some(n) => n.to_string(),
                        None => continue,
                    };
                    if registry.has(&name) {
                        continue;
                    }
                    if let Some(t) = discovered_tool_to_mcp_tool(&endpoint, &item).map(|tool| {
                        Arc::new(
                            McpHttpTool::from_discovered(
                                &endpoint,
                                tool.name().to_string(),
                                tool.description().to_string(),
                                tool.parameters_schema(),
                            )
                            .with_connector_ref(Some(manifest.provider.id.clone())),
                        ) as Arc<dyn Tool>
                    }) {
                        registry.register(t);
                        registered_from_discover += 1;
                    } else {
                        let desc = item
                            .get("description")
                            .and_then(|d| d.as_str())
                            .unwrap_or("");
                        let schema = minimal_schema(&name, desc);
                        registry.register(Arc::new(
                            McpHttpTool::new(&endpoint, &schema)
                                .with_connector_ref(Some(manifest.provider.id.clone())),
                        ));
                        registered_from_discover += 1;
                    }
                }
            } else if manifest.tools.is_empty() {
                warn!(
                    target: "hsm_personal_mcp",
                    plugin = %manifest.id,
                    endpoint = %endpoint,
                    "tools/list discovery failed or returned empty; no static tools in manifest"
                );
            }
        }
    }

    if registered_from_manifest > 0 || registered_from_discover > 0 {
        info!(
            target: "hsm_personal_mcp",
            from_manifest = registered_from_manifest,
            from_discover = registered_from_discover,
            discover,
            "registered MCP tools on personal agent registry"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_preserves_mcp_structured_content_and_text() {
        let decoded = decode_mcp_tool_result(
            r#"{"jsonrpc":"2.0","result":{"content":[{"type":"text","text":"customer 42"}],"structuredContent":{"customer_id":42}}}"#,
        )
        .expect("decode MCP result");

        assert_eq!(decoded.text, "customer 42");
        assert_eq!(decoded.data, Some(json!({"customer_id": 42})));
    }
}
