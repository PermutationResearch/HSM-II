//! Effective Company OS runtime composition.
//!
//! DeepSeek Harness makes the booted composition inspectable.  Company OS has
//! the same information, but it is spread across the runtime inventory,
//! provider environment, tool registry, skills, policy, and persistence
//! contracts.  This module is deliberately a projector, not another runtime
//! or configuration authority: it reads those existing sources, emits a
//! deterministic redacted document, and gives the document a content digest.

use hsm_api_contract::canonical_input_digest;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Public schema identifier for server-owned run evidence.
pub const SCHEMA: &str = "company_os.effective_runtime_composition.v1";
pub const PROFILE_SCHEMA: &str = "company_os.layered_runtime_profile.v1";
const RUNTIME_API_VERSION: &str = "company_os.runtime.v1";

/// A redacted, deterministic view of the runtime that can boot.
#[derive(Clone, Debug, Serialize)]
pub struct EffectiveRuntimeComposition {
    pub schema: &'static str,
    pub runtime_api: Value,
    pub providers: Vec<Value>,
    /// Provider paths that are not selected through `LlmClient`'s canonical
    /// slot resolver but still boot in a product surface (for example the
    /// native EnhancedPersonalAgent Ollama client).
    pub agent_provider_paths: Vec<Value>,
    pub tools: Vec<Value>,
    /// Source-level dynamic registrations and whether their complete tool
    /// set can be enumerated without network I/O.
    pub tool_sources: Vec<Value>,
    pub skills: Vec<Value>,
    pub prompt_contributors: Vec<Value>,
    pub memory_policy: Value,
    pub sandbox: Value,
    pub persistence: Value,
    pub extensions: Vec<Value>,
    pub configuration_provenance: Vec<Value>,
}

/// The manifest and the digest of its canonical JSON representation.
#[derive(Clone, Debug)]
pub struct RuntimeCompositionSnapshot {
    pub manifest: EffectiveRuntimeComposition,
    pub document: Value,
    pub digest: String,
}

/// One inspectable configuration layer. Layers are diagnostic inputs only;
/// activation remains owned by runtime-policy, promotion, and receipt gates.
#[derive(Clone, Debug, Serialize)]
pub struct RuntimeProfileLayer {
    pub id: String,
    pub precedence: u32,
    pub source: String,
    pub digest: String,
    pub patch: Value,
}

/// Effective profile plus a reviewable layer stack and governance boundary.
#[derive(Clone, Debug, Serialize)]
pub struct LayeredRuntimeProfile {
    pub schema: &'static str,
    pub layers: Vec<RuntimeProfileLayer>,
    pub effective: Value,
    pub digest: String,
    pub governance: Value,
}

/// One path-level difference between two redacted composition documents.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CompositionDiffEntry {
    pub path: String,
    pub kind: &'static str,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

impl RuntimeCompositionSnapshot {
    #[must_use]
    pub fn manifest_json(&self) -> Value {
        self.document.clone()
    }
}

/// Build the effective composition from the repository and current process
/// environment.  No secret value is read into the returned document.
#[must_use]
pub fn current() -> RuntimeCompositionSnapshot {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_runtime = super::macos_runtime::RuntimeSelection::from_environment();
    let manifest = EffectiveRuntimeComposition {
        schema: SCHEMA,
        runtime_api: json!({
            "version": RUNTIME_API_VERSION,
            "kernel": "hsm-agent-core",
            "session": "hsm-agent-runtime::RuntimeSession",
            "company_adapter": "src/company_os/agent_runtime.rs",
            "inventory": "docs/company-os/RUNTIME_INVENTORY.json",
            "deployment_profile": deployment_profile(),
            "inventory_digest": repository_file_digest(root, "docs/company-os/RUNTIME_INVENTORY.json"),
            "env_file_list_digest": repository_file_digest(root, "config/env-files.txt"),
            "workspace_shell": {
                "selected_runtime": workspace_runtime.label(),
                "execution_enabled": workspace_runtime == super::macos_runtime::RuntimeSelection::Docker,
                "activation_available": false,
                "reason": match workspace_runtime {
                    super::macos_runtime::RuntimeSelection::Docker => None,
                    super::macos_runtime::RuntimeSelection::MacosPilot => Some("native_mac_grant_and_admission_missing"),
                    super::macos_runtime::RuntimeSelection::Invalid => Some("workspace_runtime_configuration_invalid"),
                },
            },
        }),
        providers: provider_projection(),
        agent_provider_paths: native_agent_provider_projection(),
        tools: tool_projection(root),
        tool_sources: tool_source_projection(),
        skills: skill_projection(root),
        prompt_contributors: vec![
            json!({"id":"company_context","source":"companies.context_markdown","status":"dynamic"}),
            json!({"id":"runtime_policy","source":"runtime_policy_activation.active_runtime_policy_document","status":"dynamic"}),
            json!({"id":"goals","source":"goals + task goal ancestry","status":"dynamic"}),
            json!({"id":"memory","source":"company memory retrieval","status":"policy-controlled"}),
            json!({"id":"skill_instructions","source":"company skills / SKILL.md","status":"dynamic"}),
            json!({"id":"execution_identity","source":"worker execution identity and policy markers","status":"dynamic"}),
            json!({"id":"task","source":"tasks.description and execution envelope","status":"dynamic"}),
        ],
        memory_policy: json!({
            "owner": "src/company_os/runtime_policy_apply.rs",
            "default": "enabled",
            "activation": "runtime_policy_activation",
            "retrieval": "company_memory",
            "status": "dynamic_per_company",
        }),
        sandbox: json!({
            "owner": "src/company_os/extension_host_dispatch.rs + src/tools/registry.rs",
            "default_provider": env_label("HSM_SANDBOX_PROVIDER").unwrap_or_else(|| "docker".into()),
            "execution_world": "governed ToolRegistry re-entry",
            "policy": "capability/effect/tenant scoped",
        }),
        persistence: json!({
            "world_model": "PostgreSQL Company OS",
            "run_ledger": "agent_runs",
            "event_ledgers": "execution_log + append-only governance ledgers",
            "artifacts": "Company OS blob/artifact stores",
            "session_replay": "run/session event projections",
        }),
        extensions: vec![
            json!({"id":"extension_registry","owner":"src/company_os/extension_registry.rs","status":"host-mediated"}),
            json!({"id":"extension_host","owner":"src/company_os/extension_host.rs","status":"capability-scoped"}),
            json!({"id":"extension_provider_authority","owner":"src/company_os/extension_provider_authority.rs","status":"governed"}),
            json!({"id":"extension_transport","owner":"src/company_os/extension_transport.rs","status":"transport-adapter"}),
        ],
        configuration_provenance: configuration_projection(root),
    };
    let document = serde_json::to_value(&manifest).expect("runtime composition serializes");
    let digest = canonical_input_digest(&document);
    RuntimeCompositionSnapshot {
        manifest,
        document,
        digest,
    }
}

/// Return the current composition as a layered, inspectable profile.
#[must_use]
pub fn layered_current() -> LayeredRuntimeProfile {
    let snapshot = current();
    let canonical = snapshot.document.clone();
    let profile = deployment_profile();
    let layers = vec![
        layer(
            "canonical",
            0,
            "Company OS runtime composition projector",
            canonical.clone(),
        ),
        layer(
            "deployment-profile",
            10,
            "HSM_COMPANY_OS_DEPLOYMENT_PROFILE",
            json!({
                "runtime_api": {"deployment_profile": profile},
            }),
        ),
        layer(
            "operator-overlays",
            20,
            "operator/runtime-policy activation (not applied by this dump)",
            json!({}),
        ),
    ];
    let mut effective = json!({});
    for item in &layers {
        merge_patch(&mut effective, &item.patch);
    }
    let digest = canonical_input_digest(&effective);
    LayeredRuntimeProfile {
        schema: PROFILE_SCHEMA,
        layers,
        effective,
        digest,
        governance: json!({
            "diagnostic_only": true,
            "activation": "runtime_policy_activation",
            "approval": "governed_mutation_admission",
            "canary": "promotion_gates",
            "rollback": "exact_predecessor_runtime_policy",
            "receipt": "company_os_governance_receipts",
            "note": "profile layers and diffs never activate a runtime by themselves",
        }),
    }
}

fn layer(id: &str, precedence: u32, source: &str, patch: Value) -> RuntimeProfileLayer {
    let digest = canonical_input_digest(&patch);
    RuntimeProfileLayer {
        id: id.into(),
        precedence,
        source: source.into(),
        digest,
        patch,
    }
}

fn merge_patch(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (key, value) in patch {
                if value.is_null() {
                    target.remove(key);
                } else {
                    merge_patch(target.entry(key).or_insert(Value::Null), value);
                }
            }
        }
        (target, patch) => *target = patch.clone(),
    }
}

/// Compare two redacted compositions without exposing values that were not
/// already present in the supplied documents.
#[must_use]
pub fn composition_diff(before: &Value, after: &Value) -> Vec<CompositionDiffEntry> {
    let mut output = Vec::new();
    diff_values("$", before, after, &mut output);
    output
}

/// Validate a user-supplied baseline before it is used for a diagnostic diff.
/// The CLI accepts only the same redacted composition shape it emits; this
/// prevents the diff surface from becoming an accidental secret echo tool.
pub fn validate_redacted_composition(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "composition baseline must be a JSON object".to_owned())?;
    let schema = object
        .get("schema")
        .and_then(Value::as_str)
        .ok_or_else(|| "composition baseline must include string schema".to_owned())?;
    if schema != SCHEMA {
        return Err(format!("unsupported composition schema {schema:?}"));
    }
    for key in [
        "runtime_api",
        "providers",
        "tools",
        "skills",
        "prompt_contributors",
        "memory_policy",
        "sandbox",
        "persistence",
        "extensions",
        "configuration_provenance",
    ] {
        if !object.contains_key(key) {
            return Err(format!("composition baseline is missing {key:?}"));
        }
    }
    let serialized = serde_json::to_string(value).map_err(|error| error.to_string())?;
    let lower = serialized.to_ascii_lowercase();
    for marker in [
        "authorization:",
        "authorization=",
        "bearer ",
        "password=",
        "secret=",
        "token=",
    ] {
        if lower.contains(marker) {
            return Err(format!(
                "composition baseline contains forbidden marker {marker:?}"
            ));
        }
    }
    for key in ["agent_provider_paths", "tool_sources"] {
        if let Some(value) = object.get(key) {
            if !value.is_array() {
                return Err(format!(
                    "composition baseline field {key:?} must be an array"
                ));
            }
        }
    }
    Ok(())
}

/// Validate a complete layered profile emitted by [`layered_current`]. A
/// profile is accepted for inspection only when every layer is structurally
/// versioned, digested, and explicitly marked diagnostic-only. No profile
/// input can activate or mutate runtime policy through this module.
pub fn validate_redacted_profile(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "layered profile must be a JSON object".to_owned())?;
    if object.get("schema").and_then(Value::as_str) != Some(PROFILE_SCHEMA) {
        return Err("unsupported layered profile schema".to_owned());
    }
    let layers = object
        .get("layers")
        .and_then(Value::as_array)
        .ok_or_else(|| "layered profile must include a layers array".to_owned())?;
    if layers.is_empty() {
        return Err("layered profile must include at least one layer".to_owned());
    }
    let mut seen_ids = std::collections::BTreeSet::new();
    let mut previous_precedence = None;
    let mut reconstructed = json!({});
    for (index, layer) in layers.iter().enumerate() {
        let layer = layer
            .as_object()
            .ok_or_else(|| format!("layer {index} must be an object"))?;
        for key in ["id", "precedence", "source", "digest", "patch"] {
            if !layer.contains_key(key) {
                return Err(format!("layer {index} is missing {key:?}"));
            }
        }
        let id = layer.get("id").and_then(Value::as_str).unwrap_or("").trim();
        let precedence = layer
            .get("precedence")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("layer {index} precedence must be an integer"))?;
        if id.is_empty() || !seen_ids.insert(id.to_owned()) {
            return Err(format!("layer {index} has an empty or duplicate id"));
        }
        if previous_precedence.is_some_and(|previous| precedence <= previous) {
            return Err(format!(
                "layer {index} precedence must be strictly increasing"
            ));
        }
        previous_precedence = Some(precedence);
        if layer
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            return Err(format!("layer {index} has invalid source"));
        }
        let patch = layer
            .get("patch")
            .ok_or_else(|| format!("layer {index} is missing patch"))?;
        let expected_layer_digest = canonical_input_digest(patch);
        if layer.get("digest").and_then(Value::as_str) != Some(expected_layer_digest.as_str()) {
            return Err(format!("layer {index} digest does not match patch"));
        }
        merge_patch(&mut reconstructed, patch);
    }
    let effective = object
        .get("effective")
        .ok_or_else(|| "layered profile must include effective state".to_owned())?;
    if &reconstructed != effective {
        return Err("layered profile effective state does not match ordered layers".to_owned());
    }
    let expected_effective_digest = canonical_input_digest(effective);
    if object.get("digest").and_then(Value::as_str) != Some(expected_effective_digest.as_str()) {
        return Err("layered profile digest does not match effective state".to_owned());
    }
    if object
        .get("governance")
        .and_then(|governance| governance.get("diagnostic_only"))
        != Some(&Value::Bool(true))
    {
        return Err("layered profile must declare governance.diagnostic_only=true".to_owned());
    }
    let serialized = serde_json::to_string(value).map_err(|error| error.to_string())?;
    let lower = serialized.to_ascii_lowercase();
    for marker in [
        "authorization:",
        "authorization=",
        "bearer ",
        "password=",
        "secret=",
        "token=",
    ] {
        if lower.contains(marker) {
            return Err(format!(
                "layered profile contains forbidden marker {marker:?}"
            ));
        }
    }
    Ok(())
}

fn diff_values(path: &str, before: &Value, after: &Value, output: &mut Vec<CompositionDiffEntry>) {
    match (before, after) {
        (Value::Object(left), Value::Object(right)) => {
            let keys = left
                .keys()
                .chain(right.keys())
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            for key in keys {
                let child = format!("{path}.{}", key.replace('.', "\\."));
                match (left.get(&key), right.get(&key)) {
                    (Some(left), Some(right)) => diff_values(&child, left, right, output),
                    (Some(left), None) => output.push(CompositionDiffEntry {
                        path: child,
                        kind: "removed",
                        before: Some(left.clone()),
                        after: None,
                    }),
                    (None, Some(right)) => output.push(CompositionDiffEntry {
                        path: child,
                        kind: "added",
                        before: None,
                        after: Some(right.clone()),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(left), Value::Array(right)) if left == right => {}
        (left, right) if left == right => {}
        (left, right) => output.push(CompositionDiffEntry {
            path: path.into(),
            kind: "changed",
            before: Some(left.clone()),
            after: Some(right.clone()),
        }),
    }
}

/// Add server-owned composition evidence to a run metadata object.  Caller
/// supplied values are overwritten so a run cannot claim a forged digest.
pub fn attach_digest(meta: &mut Value, snapshot: &RuntimeCompositionSnapshot) {
    if !meta.is_object() {
        *meta = json!({});
    }
    if let Some(object) = meta.as_object_mut() {
        object.insert("runtime_composition_schema".into(), json!(SCHEMA));
        object.insert("runtime_composition_digest".into(), json!(snapshot.digest));
    }
}

/// Attach the current server-owned composition to a metadata value.
pub fn attach_current_digest(meta: &mut Value) {
    let snapshot = current();
    attach_digest(meta, &snapshot);
}

fn provider_projection() -> Vec<Value> {
    crate::llm::client::canonical_provider_composition()
}

fn native_agent_provider_projection() -> Vec<Value> {
    let config = crate::ollama_client::OllamaConfig::default();
    let model_resolution = if config.model == "auto" {
        "async_local_detection"
    } else {
        "environment_or_default"
    };
    vec![json!({
        "agent": "EnhancedPersonalAgent",
        "client": "OllamaClient",
        "provider": "ollama",
        "host": redact_endpoint(&config.host),
        "port": config.port,
        "model": config.model,
        "model_resolution": model_resolution,
        "configured": true,
        "reachability": "not_checked",
        "source": "src/personal/enhanced_agent.rs::finish_from_world",
    })]
}

fn tool_projection(_root: &Path) -> Vec<Value> {
    // Use the same profile gate as live registries. An invalid deployment
    // profile therefore yields no model-facing tools instead of silently
    // widening discovery.
    let mut registry = crate::tools::ToolRegistry::new();
    crate::tools::register_all_tools(&mut registry);
    if let Err(error) =
        crate::tools::mcp_bridge::register_personal_mcp_manifest_tools_for_projection(&mut registry)
    {
        tracing::warn!(target: "hsm_runtime_composition", %error, "MCP manifest tools omitted from composition projection");
    }
    let home = crate::personal::hsmii_home();
    crate::tools::register_personal_ops_tools(&mut registry, &home);
    let skill_catalog = Arc::new(RwLock::new(
        crate::skill_markdown::SkillMdCatalog::refresh_from_env_home(&home),
    ));
    crate::tools::register_skill_md_tools(&mut registry, skill_catalog);
    let schemas = registry.get_schemas();
    let mut tools = registry
        .list_tools()
        .into_iter()
        .map(|(name, description)| {
            let descriptor = schemas.iter().find(|schema| {
                schema.pointer("/function/name").and_then(Value::as_str) == Some(name)
            });
            json!({
                "id": name,
                "description_digest": digest_text(description),
                "descriptor": descriptor
                    .as_ref()
                    .and_then(|value| value.pointer("/function/descriptor_hash"))
                    .cloned(),
                "effect": crate::tools::ToolAnnotations::for_tool(name, &json!({})).effect,
            })
        })
        .collect::<Vec<_>>();
    tools.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    tools
}

fn tool_source_projection() -> Vec<Value> {
    let mcp = match crate::tools::mcp_bridge::personal_mcp_manifest_projection() {
        Ok(rows) => rows,
        Err(error) => vec![json!({
            "plugin_manifest_error": crate::harness::redact_secrets(&error),
            "source": "src/tools/mcp_bridge.rs::PluginManager::list_manifests",
        })],
    };
    let home = crate::personal::hsmii_home();
    let skill_count = crate::skill_markdown::SkillMdCatalog::refresh_from_env_home(&home).len();
    vec![
        json!({
            "id": "personal_mcp",
            "kind": "mcp",
            "providers": mcp,
            "complete_without_network": std::env::var("HSM_PERSONAL_MCP_DISCOVER")
                .map(|value| !matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(true),
            "source": "src/tools/mcp_bridge.rs",
        }),
        json!({
            "id": "personal_ops",
            "kind": "ops",
            "registered_tools": ["read_operations", "list_tickets"],
            "complete_without_network": true,
            "source": "src/tools/ops_tools.rs",
        }),
        json!({
            "id": "skill_markdown",
            "kind": "skill_catalog",
            "registered_tools": ["skills_list", "skill_md_read", "skill_resource_read"],
            "discovered_skill_count": skill_count,
            "complete_without_network": true,
            "source": "src/tools/skill_md_tools.rs + src/skill_markdown.rs",
        }),
    ]
}

fn skill_projection(root: &Path) -> Vec<Value> {
    let mut paths = Vec::new();
    let mut roots = vec![root.join("skills"), root.join(".agents/skills")];
    let home = crate::personal::hsmii_home();
    roots.push(home.join("skills"));
    if let Ok(external) = std::env::var("HSM_SKILL_EXTERNAL_DIRS") {
        roots.extend(
            external
                .split(',')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        );
    }
    for base in roots {
        collect_skill_files(&base, &mut paths);
    }
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            json!({
                "id": relative,
                "source": relative,
                "content_digest": std::fs::read(&path).ok().map(|bytes| digest_bytes(&bytes)),
            })
        })
        .collect()
}

fn redact_endpoint(raw: &str) -> String {
    let value = raw.trim().trim_end_matches('/');
    let lower = value.to_ascii_lowercase();
    if value.contains('@')
        || [
            "key=",
            "token=",
            "secret=",
            "password=",
            "authorization=",
            "bearer=",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        "<set:redacted>".into()
    } else {
        value.to_owned()
    }
}

fn collect_skill_files(base: &Path, output: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_skill_files(&path, output);
        } else if path.file_name().and_then(|name| name.to_str()) == Some("SKILL.md") {
            output.push(path);
        }
    }
}

fn configuration_projection(root: &Path) -> Vec<Value> {
    let mut output = crate::company_os::config_contract::resolve(root)
        .into_iter()
        .map(|report| {
            let origin = match &report.origin {
                crate::company_os::config_contract::Origin::ProcessEnv => "process_env".to_string(),
                crate::company_os::config_contract::Origin::File(file) => format!("file:{file}"),
                crate::company_os::config_contract::Origin::Unset => "unset".to_string(),
            };
            json!({
                "name": report.name,
                "purpose": report.purpose,
                "requirement": format!("{:?}", report.requirement),
                "origin": origin,
                "defined_in": report.defined_in,
                "satisfied": !report.is_unsatisfied(),
            })
        })
        .collect::<Vec<_>>();
    output.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
    output
}

/// Return an environment value only when it is safe to display as provenance.
/// Credentials, tokens, passwords, and URLs containing userinfo are represented
/// by presence/absence rather than their value.
fn env_label(key: &str) -> Option<String> {
    let value = std::env::var(key).ok()?.trim().to_string();
    if value.is_empty() || looks_secret_key(key) || value.contains('@') {
        return Some("<set:redacted>".into());
    }
    Some(value)
}

fn deployment_profile() -> &'static str {
    match company_os_core::deployment_profile::CompanyOsDeploymentProfile::from_environment() {
        Ok(company_os_core::deployment_profile::CompanyOsDeploymentProfile::Operational) => {
            "operational"
        }
        Ok(company_os_core::deployment_profile::CompanyOsDeploymentProfile::GovernedAnalytics) => {
            "governed-analytics"
        }
        Err(_) => "invalid",
    }
}

fn repository_file_digest(root: &Path, relative: &str) -> Option<String> {
    std::fs::read(root.join(relative))
        .ok()
        .map(|bytes| digest_bytes(&bytes))
}

fn looks_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "BEARER", "CREDENTIAL"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn digest_text(value: &str) -> String {
    digest_bytes(value.as_bytes())
}

fn digest_bytes(value: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_provenance_is_redacted() {
        if let Some(value) = env_label("OPENAI_API_KEY") {
            assert_eq!(value, "<set:redacted>");
        }
        assert!(looks_secret_key("HSM_BEADS_OUTBOX_EXECUTOR_TOKEN"));
        assert!(!looks_secret_key("HSM_CONSOLE_URL"));
    }

    #[test]
    fn manifest_digest_is_canonical_and_attaches_server_evidence() {
        let snapshot = current();
        assert!(snapshot.digest.starts_with("sha256:"));
        assert_eq!(snapshot.digest, canonical_input_digest(&snapshot.document));
        let mut meta = json!({
            "runtime_composition_digest": "sha256:forged",
            "caller_value": true,
        });
        attach_digest(&mut meta, &snapshot);
        assert_eq!(meta["runtime_composition_digest"], snapshot.digest);
        assert_eq!(meta["runtime_composition_schema"], SCHEMA);
        assert_eq!(meta["caller_value"], true);
    }

    #[test]
    fn provider_projection_preserves_order_without_values() {
        let providers = provider_projection();
        assert!(!providers.is_empty());
        let orders = providers
            .iter()
            .map(|provider| provider["order"].as_u64().expect("order"))
            .collect::<Vec<_>>();
        assert_eq!(orders, (0..orders.len() as u64).collect::<Vec<_>>());
        let serialized = serde_json::to_string(&providers).unwrap();
        assert!(!serialized.contains("sk-"));
    }

    #[test]
    fn provider_projection_matches_the_canonical_llm_provider_selection() {
        static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV_LOCK.lock().expect("provider environment lock");
        let names = [
            "HSM_AGENT_CHAT_PROVIDER",
            "HSM_LLM_PROVIDER_ORDER",
            "HSM_SGLANG_BASE_URL",
            "HSM_NEMOTRON_SGLANG_BASE_URL",
            "HSM_SGLANG_API_KEY",
            "OPENAI_API_KEY",
            "OPENROUTER_API_KEY",
        ];
        let previous = names
            .iter()
            .map(|name| ((*name).to_owned(), std::env::var(name).ok()))
            .collect::<Vec<_>>();
        for name in names {
            std::env::remove_var(name);
        }
        std::env::set_var("HSM_AGENT_CHAT_PROVIDER", "sglang");
        let providers = provider_projection();
        assert_eq!(providers[0]["id"], "sglang");
        assert_eq!(providers[0]["configured"], true);
        assert_eq!(providers[0]["effective"], true);
        for (name, value) in previous {
            if let Some(value) = value {
                std::env::set_var(name, value);
            } else {
                std::env::remove_var(name);
            }
        }
    }

    #[test]
    fn composition_includes_dynamic_sources_and_native_agent_provider_path() {
        let document = current().document;
        assert_eq!(
            document["agent_provider_paths"][0]["client"],
            "OllamaClient"
        );
        let tool_ids = document["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        for id in [
            "read_operations",
            "list_tickets",
            "skills_list",
            "skill_md_read",
        ] {
            assert!(tool_ids.contains(id), "missing dynamic tool {id}");
        }
        let source_ids = document["tool_sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|source| source["id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert!(source_ids.contains("personal_mcp"));
        assert!(source_ids.contains("personal_ops"));
        assert!(source_ids.contains("skill_markdown"));
    }

    #[test]
    fn layered_profile_is_reviewable_and_diagnostic_only() {
        let profile = layered_current();
        assert_eq!(profile.schema, PROFILE_SCHEMA);
        assert_eq!(profile.layers.len(), 3);
        assert_eq!(profile.governance["diagnostic_only"], Value::Bool(true));
        assert_eq!(
            profile.effective["runtime_api"]["deployment_profile"],
            deployment_profile()
        );
    }

    #[test]
    fn composition_diff_is_path_stable() {
        let before = json!({"runtime_api":{"version":"one"},"tools":["a"]});
        let after = json!({"runtime_api":{"version":"two"},"tools":["a"],"new":true});
        assert_eq!(
            composition_diff(&before, &after),
            vec![
                CompositionDiffEntry {
                    path: "$.new".into(),
                    kind: "added",
                    before: None,
                    after: Some(json!(true)),
                },
                CompositionDiffEntry {
                    path: "$.runtime_api.version".into(),
                    kind: "changed",
                    before: Some(json!("one")),
                    after: Some(json!("two")),
                },
            ]
        );
    }

    #[test]
    fn redacted_composition_validation_rejects_wrong_shape_and_secrets() {
        assert!(validate_redacted_composition(&json!({"schema": SCHEMA})).is_err());
        let mut baseline = current().document;
        baseline["providers"][0]["endpoint"] = json!("https://example.test/?token=secret");
        assert!(validate_redacted_composition(&baseline).is_err());
        // Report the rejection reason: a bare `is_ok()` tells you the canonical
        // document failed validation but not which rule rejected it.
        if let Err(error) = validate_redacted_composition(&current().document) {
            panic!("canonical composition must validate, got: {error}");
        }
    }

    #[test]
    fn layered_profile_validation_rejects_activation_or_secret_bearing_inputs() {
        let profile = layered_current();
        let value = serde_json::to_value(&profile).unwrap();
        if let Err(error) = validate_redacted_profile(&value) {
            panic!("canonical layered profile must validate, got: {error}");
        }
        let mut activated = value.clone();
        activated["governance"]["diagnostic_only"] = Value::Bool(false);
        assert!(validate_redacted_profile(&activated).is_err());
        let mut secret = value;
        secret["layers"][0]["patch"]["api_key"] = json!("secret=do-not-print");
        assert!(validate_redacted_profile(&secret).is_err());
    }

    #[test]
    fn layered_profile_validation_checks_digests_order_and_merge() {
        let value = serde_json::to_value(layered_current()).unwrap();

        let mut bad_layer_digest = value.clone();
        bad_layer_digest["layers"][0]["digest"] = json!("sha256:forged");
        assert!(validate_redacted_profile(&bad_layer_digest).is_err());

        let mut bad_effective = value.clone();
        bad_effective["effective"]["runtime_api"]["version"] = json!("forged");
        assert!(validate_redacted_profile(&bad_effective).is_err());

        let mut duplicate_id = value.clone();
        duplicate_id["layers"][1]["id"] = duplicate_id["layers"][0]["id"].clone();
        assert!(validate_redacted_profile(&duplicate_id).is_err());

        let mut bad_precedence = value;
        bad_precedence["layers"][1]["precedence"] = json!(0);
        assert!(validate_redacted_profile(&bad_precedence).is_err());
    }
}
