//! Canonical Company OS adapter manifest.
//!
//! Worker implementations may use different transports, but discovery and
//! governance consume this one HSM-owned contract.

use std::collections::BTreeSet;

use axum::{extract::Path, http::StatusCode, routing::get, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::console::ConsoleState;

pub const ADAPTER_CONTRACT_VERSION: &str = "hsm.company_os.adapter.v1";
pub const HSM_NATIVE_WORKER_ID: &str = "hsm_native_worker";
pub const HSM_NATIVE_WORKER_PERSISTED_TOKEN: &str = "native_hermes";
/// Normalize execution backend aliases to a stable, coarse-grained sentinel
/// family (`hsm_native_worker`, `rlm_repl`, `coding_worker`, `vendor_cli`,
/// `remote_daemon`) used to compare and persist legacy `execution_backend`
/// values.
///
/// These sentinels are NOT `adapter_id`s from [`adapter_catalog`]: the
/// catalog namespaces vendor CLIs per vendor (`vendor_cli:codex`,
/// `vendor_cli:openclaw`, ...), while this function deliberately collapses
/// all of them to the bare `"vendor_cli"` family so backend comparisons stay
/// coarse. Use [`adapter_manifest`] when the actual catalog `adapter_id` is
/// needed. Historical values are accepted on input, but callers that create
/// new execution records must persist the returned canonical ID.
pub fn canonical_execution_backend(value: &str) -> Option<&'static str> {
    let value = value.trim().to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }
    match value.as_str() {
        other
            if other == HSM_NATIVE_WORKER_ID
                || other == HSM_NATIVE_WORKER_PERSISTED_TOKEN
                || matches!(
                    other,
                    "company_react_worker"
                        | "native"
                        | "react"
                        | "hermes"
                        | "thin_react"
                        | "smol_code"
                        | "smol"
                        | "code_agent"
                ) =>
        {
            Some(HSM_NATIVE_WORKER_ID)
        }
        "rlm_repl" | "rlm" | "repl" => Some("rlm_repl"),
        "coding_worker" | "coding" | "external_coder" => Some("coding_worker"),
        "vendor_cli" => Some("vendor_cli"),
        "openclaw" | "openclaw_2" | "openclaw_2.0" => Some("vendor_cli"),
        "remote_daemon" => Some("remote_daemon"),
        other if other.starts_with("vendor_cli:") => Some("vendor_cli"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdapterExecutionMode {
    InProcess,
    Webhook,
    Bridged,
    VendorCli,
    Mcp,
    Browser,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AdapterCapabilities {
    pub features: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AdapterPermission {
    pub permission: String,
    pub required: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct TranscriptContract {
    pub streaming: bool,
    pub event_types: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ArtifactContract {
    pub kinds: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReceiptContract {
    pub required: bool,
    pub event_types: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AdapterManifest {
    pub schema: String,
    pub adapter_id: String,
    pub display_name: String,
    pub execution_mode: AdapterExecutionMode,
    pub aliases: Vec<String>,
    pub persisted_compatibility_token: Option<String>,
    pub capabilities: AdapterCapabilities,
    pub required_permissions: Vec<AdapterPermission>,
    pub transcript: TranscriptContract,
    pub artifacts: ArtifactContract,
    pub receipts: ReceiptContract,
}

impl AdapterManifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != ADAPTER_CONTRACT_VERSION {
            return Err(format!("unsupported adapter schema {}", self.schema));
        }
        if self.adapter_id.trim().is_empty() || self.display_name.trim().is_empty() {
            return Err("adapter_id and display_name are required".to_string());
        }
        validate_unique_non_empty("alias", &self.aliases)?;
        validate_unique_non_empty("capability", &self.capabilities.features)?;
        validate_unique_non_empty("transcript event", &self.transcript.event_types)?;
        validate_unique_non_empty("artifact kind", &self.artifacts.kinds)?;
        if self.receipts.required {
            validate_unique_non_empty("receipt event", &self.receipts.event_types)?;
        }
        if self
            .required_permissions
            .iter()
            .any(|permission| permission.permission.trim().is_empty())
        {
            return Err("adapter permissions cannot be empty".to_string());
        }
        Ok(())
    }
}

fn validate_unique_non_empty(label: &str, values: &[String]) -> Result<(), String> {
    if values.is_empty() {
        return Err(format!("at least one {label} is required"));
    }
    let mut seen = BTreeSet::new();
    for value in values {
        let normalized = value.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(format!("{label} cannot be empty"));
        }
        if !seen.insert(normalized) {
            return Err(format!("duplicate {label}: {value}"));
        }
    }
    Ok(())
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn permission(permission: &str, required: bool) -> AdapterPermission {
    AdapterPermission {
        permission: permission.to_string(),
        required,
    }
}

fn manifest(
    adapter_id: &str,
    display_name: &str,
    execution_mode: AdapterExecutionMode,
    aliases: &[&str],
    features: &[&str],
    permissions: Vec<AdapterPermission>,
    artifact_kinds: &[&str],
) -> AdapterManifest {
    AdapterManifest {
        schema: ADAPTER_CONTRACT_VERSION.to_string(),
        adapter_id: adapter_id.to_string(),
        display_name: display_name.to_string(),
        execution_mode,
        aliases: strings(aliases),
        persisted_compatibility_token: None,
        capabilities: AdapterCapabilities {
            features: strings(features),
        },
        required_permissions: permissions,
        transcript: TranscriptContract {
            streaming: true,
            event_types: strings(&[
                "planning",
                "assistant_delta",
                "tool_call",
                "tool_result",
                "final_response",
                "error",
            ]),
        },
        artifacts: ArtifactContract {
            kinds: strings(artifact_kinds),
        },
        receipts: ReceiptContract {
            required: true,
            event_types: strings(&[
                "dispatch",
                "policy_decision",
                "tool_side_effect",
                "artifact",
                "terminal",
            ]),
        },
    }
}

pub fn adapter_catalog() -> Vec<AdapterManifest> {
    let mut native = manifest(
        HSM_NATIVE_WORKER_ID,
        "HSM native worker",
        AdapterExecutionMode::InProcess,
        &[
            HSM_NATIVE_WORKER_PERSISTED_TOKEN,
            "company_react_worker",
            "native",
            "react",
            "hermes",
        ],
        &[
            "planning",
            "tool_calls",
            "finalization",
            "memory",
            "governance",
            "eval_traces",
        ],
        vec![
            permission("company_os:tasks", true),
            permission("company_os:tools", true),
            permission("company_os:memory", false),
        ],
        &["transcript", "files", "memory", "eval_trace"],
    );
    native.persisted_compatibility_token = Some(HSM_NATIVE_WORKER_PERSISTED_TOKEN.to_string());

    vec![
        native,
        manifest(
            "external",
            "External worker",
            AdapterExecutionMode::Webhook,
            &["external_webhook", "external_bridged"],
            &["wake", "claim", "progress", "completion", "reconciliation"],
            vec![
                permission("company_os:tasks", true),
                permission("network:configured_destination", true),
            ],
            &["transcript", "files", "usage", "external_receipt"],
        ),
        manifest(
            "vendor_cli:codex",
            "Codex CLI",
            AdapterExecutionMode::VendorCli,
            &["codex", "openai_codex"],
            &["coding", "mcp_executor", "streaming", "cancellation"],
            vec![
                permission("process:vendor_cli", true),
                permission("credential:openai", true),
                permission("company_os:mcp", true),
                permission("network:provider_api", true),
            ],
            &["transcript"],
        ),
        manifest(
            "vendor_cli:claude_code",
            "Claude Code CLI",
            AdapterExecutionMode::VendorCli,
            &["claude", "claude_code"],
            &[
                "coding",
                "mcp_executor",
                "streaming",
                "steering",
                "cancellation",
            ],
            vec![
                permission("process:vendor_cli", true),
                permission("credential:anthropic", true),
                permission("company_os:mcp", true),
                permission("network:provider_api", true),
            ],
            &["transcript"],
        ),
        manifest(
            "vendor_cli:gemini",
            "Gemini CLI",
            AdapterExecutionMode::VendorCli,
            &["gemini", "gemini_cli"],
            &["coding", "mcp", "tool_reentry", "artifacts"],
            vec![
                permission("process:vendor_cli", true),
                permission("credential:gemini", true),
                permission("company_os:mcp", true),
                permission("network:provider_api", true),
            ],
            &["transcript"],
        ),
        manifest(
            "vendor_cli:opencode",
            "OpenCode adapter",
            AdapterExecutionMode::VendorCli,
            &["opencode_cli"],
            &["coding", "mcp_executor", "streaming", "cancellation"],
            vec![
                permission("process:vendor_cli", true),
                // The anonymous OpenCode model never receives a vault key.
                permission("credential:openrouter", false),
                permission("company_os:mcp", true),
                permission("network:provider_api", true),
            ],
            &["transcript"],
        ),
        manifest(
            "vendor_cli:openclaw",
            "OpenClaw 2.0 Agent CLI",
            AdapterExecutionMode::VendorCli,
            &["openclaw", "openclaw_2", "openclaw_2.0"],
            &[
                "agent_exec",
                "tool_calls",
                "streaming",
                "isolated_execution",
                "cancellation",
            ],
            vec![
                permission("process:vendor_cli", true),
                permission("credential:openclaw", true),
                permission("company_os:tasks", true),
            ],
            &["transcript", "usage", "provider_result"],
        ),
        manifest(
            "remote_daemon",
            "Company OS daemon CLI",
            AdapterExecutionMode::Bridged,
            &["daemon_cli", "custom_daemon", "hsm_daemon"],
            &["task_claim", "cli_exec", "heartbeat", "cancellation"],
            vec![
                permission("company_os:tasks", true),
                permission("process:daemon_cli", true),
            ],
            &["transcript", "usage", "daemon_receipt"],
        ),
        manifest(
            "mcp",
            "MCP worker adapter",
            AdapterExecutionMode::Mcp,
            &["model_context_protocol"],
            &["tool_discovery", "tool_calls", "stdio", "streamable_http"],
            vec![permission("company_os:mcp", true)],
            &["transcript", "tool_output"],
        ),
        manifest(
            "browser",
            "Browser worker adapter",
            AdapterExecutionMode::Browser,
            &["browser_worker", "playwright", "webmcp_page_tools"],
            &["navigation", "screenshots", "downloads", "form_actions"],
            vec![
                permission("browser:session", true),
                permission("network:configured_destination", true),
            ],
            &["transcript", "inline_screenshot", "download"],
        ),
    ]
}

fn normalize_adapter_lookup(value: &str) -> String {
    value.trim().to_ascii_lowercase().replace('-', "_")
}

pub fn adapter_manifest(adapter_id_or_alias: &str) -> Option<AdapterManifest> {
    let lookup = normalize_adapter_lookup(adapter_id_or_alias);
    adapter_catalog().into_iter().find(|manifest| {
        normalize_adapter_lookup(&manifest.adapter_id) == lookup
            || manifest
                .aliases
                .iter()
                .any(|alias| normalize_adapter_lookup(alias) == lookup)
            || manifest
                .persisted_compatibility_token
                .as_deref()
                .is_some_and(|token| normalize_adapter_lookup(token) == lookup)
    })
}

async fn get_catalog() -> Json<Value> {
    Json(json!({
        "schema": ADAPTER_CONTRACT_VERSION,
        "adapters": adapter_catalog(),
    }))
}

async fn get_manifest(
    Path(adapter_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    adapter_manifest(&adapter_id)
        .map(|manifest| Json(json!({ "adapter": manifest })))
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "adapter not found", "adapter_id": adapter_id })),
            )
        })
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/adapters", get(get_catalog))
        .route("/api/company/adapters/:adapter_id", get(get_manifest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_covers_native_and_compatibility_worker_families() {
        let catalog = adapter_catalog();
        let ids = catalog
            .iter()
            .map(|manifest| manifest.adapter_id.as_str())
            .collect::<Vec<_>>();

        for required in [
            "hsm_native_worker",
            "external",
            "vendor_cli:codex",
            "vendor_cli:claude_code",
            "vendor_cli:gemini",
            "vendor_cli:opencode",
            "vendor_cli:openclaw",
            "remote_daemon",
            "mcp",
            "browser",
        ] {
            assert!(
                ids.contains(&required),
                "missing adapter manifest {required}"
            );
        }
    }

    #[test]
    fn backend_aliases_resolve_to_the_canonical_native_worker_id() {
        for alias in [
            "hsm_native_worker",
            "native_hermes",
            "company_react_worker",
            "native",
            "react",
            "hermes",
            "thin_react",
        ] {
            assert_eq!(
                canonical_execution_backend(alias),
                Some(HSM_NATIVE_WORKER_ID),
                "alias {alias} should resolve to the canonical native worker ID"
            );
        }
        assert_eq!(canonical_execution_backend("rlm"), Some("rlm_repl"));
        assert_eq!(canonical_execution_backend("openclaw"), Some("vendor_cli"));
        assert_eq!(canonical_execution_backend("unknown"), None);
    }

    #[test]
    fn every_manifest_answers_the_full_hsm_adapter_contract() {
        for manifest in adapter_catalog() {
            manifest
                .validate()
                .expect("catalog manifests must validate");
            assert!(!manifest.capabilities.features.is_empty());
            assert!(!manifest.transcript.event_types.is_empty());
            assert!(!manifest.artifacts.kinds.is_empty());
            assert!(manifest.receipts.required);
            assert!(!manifest.receipts.event_types.is_empty());
        }
    }

    #[test]
    fn native_manifest_preserves_the_historical_storage_token() {
        let native = adapter_manifest("native_hermes").expect("native compatibility alias");
        assert_eq!(native.adapter_id, "hsm_native_worker");
        assert_eq!(
            native.persisted_compatibility_token.as_deref(),
            Some("native_hermes")
        );
        assert!(native
            .aliases
            .iter()
            .any(|alias| alias == "company_react_worker"));
        assert_eq!(native.execution_mode, AdapterExecutionMode::InProcess);
        assert_eq!(
            adapter_manifest("openclaw").unwrap().adapter_id,
            "vendor_cli:openclaw"
        );
    }
}
