//! Shared, harness-independent Company OS run capability contract.
//!
//! The interface intentionally accepts signing material and time from its
//! callers. Server environment lookup, protected-file handling, HTTP
//! admission, online policy, approvals, and receipt persistence stay in host
//! adapters; claim construction and cryptographic verification live here once.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

pub mod desktop;
pub mod host_proof;
#[cfg(feature = "shell-effect")]
pub mod shell_effect;

pub const SCHEMA: &str = "hsm.company_os.run_capability_grant.v1";
pub const ACTION_SCHEMA: &str = "hsm.company_os.run_capability_action.v1";
const DOMAIN: &[u8] = b"hsm.company_os.run_capability_grant.v1\0";
pub const MAX_LIFETIME_SECONDS: i64 = 3600;

const READ_ONLY_SUBAGENT_MCP_TOOLS: &[&str] = &[
    "company_os_health",
    "company_os_get_company",
    "company_os_dashboard",
    "company_os_list_tasks",
    "company_os_list_papercuts",
    "company_os_list_papercut_occurrences",
    "company_os_list_task_events",
    "company_os_list_agent_runs",
    "company_os_run_story",
    "company_os_workflow_frame_timeline",
    "company_os_discover_tools",
    "company_os_describe_tool",
    "company_os_quality_context",
];

const READ_ONLY_SUBAGENT_NATIVE_TOOLS: &[&str] = &[
    "read",
    "read_file",
    "file_view",
    "file_info",
    "list_directory",
    "ls",
    "grep",
    "find",
    "search_files",
    "skills_list",
    "skill_md_read",
    "finalize_response",
];

pub fn decode_base64_key_material(value: &str, label: &str) -> Result<Vec<u8>, String> {
    let encoded = value
        .trim()
        .strip_prefix("base64:")
        .ok_or_else(|| format!("{label} must use base64: encoding"))?;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| format!("{label} is not valid base64"))
}

pub fn encode_base64_key_material(value: &[u8]) -> String {
    format!(
        "base64:{}",
        base64::engine::general_purpose::STANDARD.encode(value)
    )
}

#[derive(Clone, Debug)]
pub struct GrantRequest {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
    pub principal: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub workspace_roots: Vec<String>,
    pub policy_version: Option<String>,
    pub guardrail_contract_digest: Option<String>,
    /// Server-resolved ceiling. Callers may request subagents, but only the
    /// active Company OS RuntimePolicy may set this effective value to true.
    pub allow_subagents: bool,
    pub budget_monthly_cents: Option<i32>,
    pub issued_at_unix: i64,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Claims {
    pub schema: String,
    pub grant_id: Uuid,
    pub company_id: Uuid,
    pub principal: String,
    pub role: String,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_run_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_role: Option<String>,
    pub provider: String,
    pub model: String,
    pub scopes: Vec<String>,
    pub mcp_tools: Vec<String>,
    pub workspace_roots: Vec<String>,
    pub command_prefixes: Vec<String>,
    pub egress_domains: Vec<String>,
    #[serde(default)]
    pub native_tools: Vec<String>,
    pub allow_subagents: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_monthly_cents: Option<i32>,
    pub risk_ceiling: f64,
    pub policy_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrail_contract_digest: Option<String>,
    pub issued_at_unix: i64,
    pub expires_at_unix: i64,
    pub delegable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignedGrant {
    pub algorithm: String,
    pub payload: String,
    pub signature: String,
    pub claims: Claims,
}

#[derive(Clone, Debug)]
pub struct ChildGrantRequest {
    pub run_id: Uuid,
    pub task_id: Uuid,
    pub spawn_id: Uuid,
    pub root_run_id: Uuid,
    pub subagent_role: String,
    pub provider: String,
    pub model: String,
    /// Canonical broker-verified root of the child's isolated workspace.
    /// Child grants always carry exactly this root, never the parent's roots.
    pub workspace_root: String,
    pub budget_monthly_cents: i32,
    pub issued_at_unix: i64,
    pub expires_at_unix: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerificationTime {
    ActiveAt(i64),
    SignatureOnly,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NativeActionIntent {
    pub action_id: Uuid,
    pub kind: String,
    pub tool_name: String,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub egress_domain: Option<String>,
    #[serde(default)]
    pub risk_score: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BaselineDecision {
    Allow,
    Ask,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EligibleNativeAction {
    pub kind: String,
    pub action_kind: &'static str,
    pub effective_risk: f64,
    pub baseline: BaselineDecision,
}

fn bounded_identity(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 256
        || value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(format!("run capability grant {label} is invalid"));
    }
    Ok(())
}

fn valid_sha256_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

fn bounded_label(label: &str, value: &str, max: usize) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > max
        || value.chars().any(|character| character.is_control())
    {
        return Err(format!("{label} is invalid"));
    }
    Ok(value.to_owned())
}

fn lexical_absolute(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(part) => normalized.push(part),
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Prefix(_) => return None,
        }
    }
    Some(normalized)
}

fn target_within_roots(target: &str, roots: &[String]) -> bool {
    let Some(target) = lexical_absolute(target) else {
        return false;
    };
    roots.iter().any(|root| {
        let Some(root) = lexical_absolute(root) else {
            return false;
        };
        if target.starts_with(&root) {
            return true;
        }
        // Hooks resolve symlinks in targets (`/tmp/x` arrives as
        // `/private/tmp/x` on macOS) while grants carry the root as the host
        // spelled it. Compare against the root's canonical form too — same
        // directory, two spellings is containment, not escape.
        std::fs::canonicalize(&root)
            .ok()
            .and_then(|canonical| canonical.to_str().map(str::to_owned))
            .is_some_and(|canonical| target.starts_with(&canonical))
    })
}

fn command_has_shell_control(command: &str) -> bool {
    command.contains('\n')
        || command.contains('\r')
        || command.contains(';')
        || command.contains("&&")
        || command.contains("||")
        || command.contains('|')
        || command.contains('>')
        || command.contains('<')
        || command.contains('`')
        || command.contains("$(")
}

fn command_matches_prefix(command: &str, prefixes: &[String]) -> bool {
    let command = command.trim();
    !command.is_empty()
        && !command_has_shell_control(command)
        && prefixes.iter().any(|prefix| {
            let prefix = prefix.trim();
            command == prefix
                || command
                    .strip_prefix(prefix)
                    .and_then(|suffix| suffix.chars().next())
                    .is_some_and(char::is_whitespace)
        })
}

fn exact_domain_allowed(domain: &str, allowed: &[String]) -> bool {
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    !domain.is_empty()
        && domain.len() <= 253
        && domain
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
        && allowed.iter().any(|allowed| {
            allowed
                .trim()
                .trim_end_matches('.')
                .eq_ignore_ascii_case(&domain)
        })
}

fn is_read_only_subagent_role(role: Option<&str>) -> bool {
    matches!(role, Some("scout" | "researcher" | "reviewer" | "oracle"))
}

fn retain_allowlisted(values: &[String], allowlist: &[&str]) -> Vec<String> {
    values
        .iter()
        .filter(|value| allowlist.contains(&value.as_str()))
        .cloned()
        .collect()
}

#[cfg(feature = "shell-effect")]
fn require_read_only_shell(command: &str) -> Result<(), String> {
    let classification = shell_effect::classify(command);
    if classification.effect == shell_effect::ShellEffect::ReadOnly {
        return Ok(());
    }
    Err(format!(
        "shell is outside the read-only subagent role ceiling: command classified {} ({})",
        classification.effect.as_str(),
        classification.reason_code
    ))
}

#[cfg(not(feature = "shell-effect"))]
fn require_read_only_shell(_command: &str) -> Result<(), String> {
    Err("shell is outside the read-only subagent role ceiling: this build has no classifier".into())
}

/// Exact alternate transport names for the same world tool capability.
/// Human acceptance/rejection names are intentionally absent.
pub fn canonical_world_tool_name(name: &str) -> &str {
    match name {
        "company_os_world_inspect" => "company_world_inspect",
        "company_os_world_history" => "company_world_history",
        "company_os_world_propose" => "company_world_propose",
        "company_os_world_repair" => "company_world_repair",
        "company_os_world_call" => "company_world_call",
        _ => name,
    }
}
/// Both exact transport spellings, for combining restrictions without widening authority.
pub fn equivalent_world_tool_names(name: &str) -> [&str; 2] {
    match name {
        "company_world_inspect" | "company_os_world_inspect" => {
            ["company_world_inspect", "company_os_world_inspect"]
        }
        "company_world_history" | "company_os_world_history" => {
            ["company_world_history", "company_os_world_history"]
        }
        "company_world_propose" | "company_os_world_propose" => {
            ["company_world_propose", "company_os_world_propose"]
        }
        "company_world_repair" | "company_os_world_repair" => {
            ["company_world_repair", "company_os_world_repair"]
        }
        "company_world_call" | "company_os_world_call" => {
            ["company_world_call", "company_os_world_call"]
        }
        _ => [name, name],
    }
}
pub fn eligible_native_action(
    claims: &Claims,
    action: &NativeActionIntent,
) -> Result<EligibleNativeAction, String> {
    let kind = bounded_label("action kind", &action.kind, 64)?.to_ascii_lowercase();
    let tool_name = bounded_label("tool name", &action.tool_name, 256)?;
    if !action.risk_score.is_finite() || !(0.0..=1.0).contains(&action.risk_score) {
        return Err("risk_score must be between 0 and 1".into());
    }
    if is_read_only_subagent_role(claims.subagent_role.as_deref()) {
        match kind.as_str() {
            "file_read" if READ_ONLY_SUBAGENT_NATIVE_TOOLS.contains(&tool_name.as_str()) => {}
            "mcp" if READ_ONLY_SUBAGENT_MCP_TOOLS.contains(&tool_name.as_str()) => {}
            // A shell command is admitted for a read-only role only when the
            // parsed command admits no write: the classifier's ReadOnly verdict
            // maps to the registry's ReadOnly authority; Mutating and Unknown
            // stay privileged and are refused here.
            "shell" => {
                let command = action
                    .command
                    .as_deref()
                    .ok_or_else(|| "shell action requires a command".to_owned())?;
                require_read_only_shell(command)?;
            }
            _ => {
                return Err(format!(
                    "{kind} is outside the read-only subagent role ceiling"
                ));
            }
        }
    }
    if matches!(
        kind.as_str(),
        "file_read" | "file_write" | "shell" | "browser"
    ) && !claims.native_tools.iter().any(|tool| tool == &tool_name)
    {
        return Err("native tool is outside the signed native-tool ceiling".into());
    }
    let (minimum_risk, action_kind, baseline) = match kind.as_str() {
        "file_read" => {
            if action.targets.is_empty()
                || action.targets.len() > 64
                || action.targets.iter().any(|target| {
                    target.len() > 4096 || !target_within_roots(target, &claims.workspace_roots)
                })
            {
                return Err("file_read target is outside the granted workspace roots".into());
            }
            (0.15, "tool_execution", BaselineDecision::Allow)
        }
        "file_write" => {
            if action.targets.is_empty()
                || action.targets.len() > 64
                || action.targets.iter().any(|target| {
                    target.len() > 4096 || !target_within_roots(target, &claims.workspace_roots)
                })
            {
                return Err("file_write target is outside the granted workspace roots".into());
            }
            (0.55, "tool_execution", BaselineDecision::Ask)
        }
        "shell" => {
            let command = action
                .command
                .as_deref()
                .ok_or_else(|| "shell action requires a command".to_owned())?;
            if command.len() > 16_384 || !command_matches_prefix(command, &claims.command_prefixes)
            {
                return Err("shell command is outside the signed command-prefix ceiling".into());
            }
            // The signed command-prefix ceiling is already the authority
            // boundary. Top-level desktop grants contain only read-only
            // commands, so asking again produces a redundant doorbell.
            (0.35, "tool_execution", BaselineDecision::Allow)
        }
        "browser" => {
            let domain = action
                .egress_domain
                .as_deref()
                .ok_or_else(|| "browser action requires an egress domain".to_owned())?;
            if !exact_domain_allowed(domain, &claims.egress_domains) {
                return Err("browser destination is outside the signed egress ceiling".into());
            }
            (0.40, "external_api_call", BaselineDecision::Ask)
        }
        "mcp" => {
            if !claims.mcp_tools.iter().any(|tool| {
                canonical_world_tool_name(tool) == canonical_world_tool_name(&action.tool_name)
            }) {
                return Err("MCP tool is outside the signed tool ceiling".into());
            }
            (0.20, "tool_execution", BaselineDecision::Allow)
        }
        "subagent" => {
            if !claims.allow_subagents {
                return Err("subagents are outside the signed run ceiling".into());
            }
            return Err(
                "provider-native subagents are not authorized; request company_os_delegate_subagent"
                    .into(),
            );
        }
        _ => return Err("unsupported native action kind".into()),
    };
    let effective_risk = action.risk_score.max(minimum_risk);
    if effective_risk > claims.risk_ceiling {
        return Err("action risk exceeds the signed run ceiling".into());
    }
    Ok(EligibleNativeAction {
        kind,
        action_kind,
        effective_risk,
        baseline,
    })
}

pub fn sha256_digest(value: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(value.as_bytes()))
}

pub fn native_action_binding_digest(
    company_id: Uuid,
    run_id: Uuid,
    grant_id: Uuid,
    action: &NativeActionIntent,
    eligible: &EligibleNativeAction,
) -> String {
    let canonical = json!({
        "schema": ACTION_SCHEMA,
        "company_id": company_id,
        "run_id": run_id,
        "grant_id": grant_id,
        "action_id": action.action_id,
        "kind": eligible.kind,
        "tool_name": action.tool_name.trim(),
        "target_digests": action.targets.iter().map(|target| sha256_digest(target)).collect::<Vec<_>>(),
        "command_digest": action.command.as_deref().map(sha256_digest),
        "egress_domain": action.egress_domain.as_deref().map(str::trim),
        "risk_score": eligible.effective_risk,
    });
    sha256_digest(&canonical.to_string())
}

fn signing_key(material: &[u8]) -> Result<SigningKey, String> {
    let bytes: [u8; 32] = material
        .try_into()
        .map_err(|_| "run capability signing key must contain exactly 32 bytes".to_owned())?;
    Ok(SigningKey::from_bytes(&bytes))
}

fn verifying_key(material: &[u8]) -> Result<VerifyingKey, String> {
    let bytes: [u8; 32] = material
        .try_into()
        .map_err(|_| "run capability verifying key must contain exactly 32 bytes".to_owned())?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|_| "run capability verifying key is malformed".to_owned())
}

pub fn verifying_key_from_signing_key(material: &[u8]) -> Result<[u8; 32], String> {
    Ok(signing_key(material)?.verifying_key().to_bytes())
}

fn signed_bytes(claims_json: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(DOMAIN.len() + claims_json.len());
    bytes.extend_from_slice(DOMAIN);
    bytes.extend_from_slice(claims_json);
    bytes
}

pub fn issue(signing_material: &[u8], request: GrantRequest) -> Result<SignedGrant, String> {
    let signing_key = signing_key(signing_material)?;
    bounded_identity("principal", &request.principal)?;
    bounded_identity("role", &request.role)?;
    bounded_identity("provider", &request.provider)?;
    bounded_identity("model", &request.model)?;
    if request
        .guardrail_contract_digest
        .as_deref()
        .is_some_and(|digest| !valid_sha256_digest(digest))
    {
        return Err("run capability guardrail contract digest is invalid".into());
    }
    if request.expires_at_unix <= request.issued_at_unix
        || request
            .expires_at_unix
            .checked_sub(request.issued_at_unix)
            .is_none_or(|duration| duration > MAX_LIFETIME_SECONDS)
    {
        return Err("run capability grant lifetime is invalid".into());
    }
    if request.workspace_roots.is_empty()
        || request.workspace_roots.len() > 8
        || request.workspace_roots.iter().any(|root| {
            !root.starts_with('/')
                || root.len() > 4096
                || root.contains('\n')
                || root.contains('\r')
        })
    {
        return Err("run capability workspace roots are invalid".into());
    }
    let mut mcp_tools = vec![
        "company_os_health".into(),
        "company_os_get_company".into(),
        "company_os_dashboard".into(),
        "company_os_list_tasks".into(),
        "company_os_list_papercuts".into(),
        "company_os_list_papercut_occurrences".into(),
        // Append-only evidence; resolution and task promotion require
        // separately admitted mutation authority.
        "company_os_papercut".into(),
        "company_os_list_task_events".into(),
        "company_os_list_agent_runs".into(),
        "company_os_run_story".into(),
        "company_os_workflow_frame_timeline".into(),
        "company_os_discover_tools".into(),
        "company_os_describe_tool".into(),
        "company_os_quality_context".into(),
    ];
    if request.allow_subagents {
        mcp_tools.push("company_os_delegate_subagent".into());
    }
    let claims = Claims {
        schema: SCHEMA.into(),
        grant_id: Uuid::new_v4(),
        company_id: request.company_id,
        principal: request.principal,
        role: request.role,
        run_id: request.run_id,
        task_id: request.task_id,
        parent_run_id: None,
        root_run_id: None,
        spawn_id: None,
        subagent_role: None,
        provider: request.provider,
        model: request.model,
        scopes: vec![
            "company_os:tasks".into(),
            "company_os:provider_evidence".into(),
        ],
        mcp_tools,
        workspace_roots: request.workspace_roots,
        command_prefixes: vec![
            "pwd".into(),
            "git status".into(),
            "git diff".into(),
            "git log".into(),
            "rg".into(),
        ],
        egress_domains: vec!["127.0.0.1".into(), "localhost".into()],
        native_tools: vec![
            // OMP exposes its shell transport as `bash`; the command remains
            // constrained by the signed read-only prefixes above.
            "bash".into(),
            "read".into(),
            "read_file".into(),
            "file_view".into(),
            "file_info".into(),
            "list_directory".into(),
            "ls".into(),
            "grep".into(),
            "find".into(),
            // Claude Code's read-only file-name discovery; same family as
            // find/search_files and bound by the same workspace-root check.
            "glob".into(),
            "search_files".into(),
            "skills_list".into(),
            "skill_md_read".into(),
            "finalize_response".into(),
        ],
        allow_subagents: request.allow_subagents,
        budget_monthly_cents: request.budget_monthly_cents,
        risk_ceiling: 0.65,
        policy_version: request.policy_version,
        guardrail_contract_digest: request.guardrail_contract_digest,
        issued_at_unix: request.issued_at_unix,
        expires_at_unix: request.expires_at_unix,
        delegable: false,
    };
    sign_claims(&signing_key, claims)
}

fn sign_claims(signing_key: &SigningKey, claims: Claims) -> Result<SignedGrant, String> {
    let claims_json = serde_json::to_vec(&claims)
        .map_err(|error| format!("run capability claims could not be encoded: {error}"))?;
    Ok(SignedGrant {
        algorithm: "ed25519".into(),
        payload: URL_SAFE_NO_PAD.encode(&claims_json),
        signature: URL_SAFE_NO_PAD.encode(signing_key.sign(&signed_bytes(&claims_json)).to_bytes()),
        claims,
    })
}

/// Derive and separately sign one child grant from a verified parent ceiling.
/// Authority-bearing collections come only from the parent and the governed
/// delegation tool is removed, so callers cannot widen tools, paths, commands,
/// egress, risk, lifetime, or recursive spawn authority.
pub fn issue_child(
    signing_material: &[u8],
    parent: &Claims,
    request: ChildGrantRequest,
) -> Result<SignedGrant, String> {
    let signing_key = signing_key(signing_material)?;
    if !parent.allow_subagents || parent.delegable {
        return Err("parent run does not permit governed child creation".into());
    }
    if parent
        .guardrail_contract_digest
        .as_deref()
        .is_some_and(|digest| !valid_sha256_digest(digest))
    {
        return Err("parent run capability guardrail contract digest is invalid".into());
    }
    bounded_identity("provider", &request.provider)?;
    bounded_identity("model", &request.model)?;
    if request.provider != parent.provider || request.model != parent.model {
        return Err("child provider/model must exactly match the parent grant".into());
    }
    if request.budget_monthly_cents <= 0
        || parent
            .budget_monthly_cents
            .is_none_or(|ceiling| request.budget_monthly_cents > ceiling)
    {
        return Err("child budget is outside the signed parent ceiling".into());
    }
    let workspace_root = std::path::Path::new(&request.workspace_root);
    if request.workspace_root.len() > 4096
        || !workspace_root.is_absolute()
        || workspace_root.parent().is_none()
        || workspace_root.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err("child workspace root must be one normalized absolute non-root path".into());
    }
    let subagent_role = bounded_label("subagent role", &request.subagent_role, 64)?;
    if !matches!(
        subagent_role.as_str(),
        "scout" | "researcher" | "reviewer" | "oracle" | "worker"
    ) {
        return Err("subagent role is outside the governed role vocabulary".into());
    }
    let expected_root = parent.root_run_id.unwrap_or(parent.run_id);
    if request.run_id.is_nil()
        || request.task_id.is_nil()
        || request.spawn_id.is_nil()
        || request.run_id == parent.run_id
        || request.root_run_id != expected_root
        || request.issued_at_unix < parent.issued_at_unix
        || request.expires_at_unix > parent.expires_at_unix
        || request.expires_at_unix <= request.issued_at_unix
    {
        return Err("child run identity or lifetime is outside the parent ceiling".into());
    }
    let mut mcp_tools: Vec<String> = parent
        .mcp_tools
        .iter()
        .filter(|tool| {
            tool.as_str() != "company_os_delegate_subagent"
                && !desktop::DESKTOP_MCP_TOOLS.contains(&tool.as_str())
        })
        .cloned()
        .collect();
    let mut command_prefixes = parent.command_prefixes.clone();
    let mut native_tools = parent.native_tools.clone();
    // Desktop input is an attended host grant, never inherited by children.
    native_tools.retain(|tool| tool != "desktop_control");
    if is_read_only_subagent_role(Some(&subagent_role)) {
        mcp_tools = retain_allowlisted(&mcp_tools, READ_ONLY_SUBAGENT_MCP_TOOLS);
        // Shell stays available to read-only roles only through the parsed
        // read-only classifier (`shell_effect`): the prefix ceiling is kept
        // from the parent, and `eligible_native_action` refuses any command
        // the parse does not prove read-only. Without a parent `bash` grant
        // there is nothing to narrow.
        let parent_shell: Vec<String> = native_tools
            .iter()
            .filter(|tool| tool.as_str() == "bash")
            .cloned()
            .collect();
        native_tools = retain_allowlisted(&native_tools, READ_ONLY_SUBAGENT_NATIVE_TOOLS);
        native_tools.extend(parent_shell);
        if !native_tools.iter().any(|tool| tool == "bash") {
            command_prefixes.clear();
        }
    }
    sign_claims(
        &signing_key,
        Claims {
            schema: SCHEMA.into(),
            grant_id: Uuid::new_v4(),
            company_id: parent.company_id,
            principal: parent.principal.clone(),
            role: parent.role.clone(),
            run_id: request.run_id,
            task_id: Some(request.task_id),
            parent_run_id: Some(parent.run_id),
            root_run_id: Some(request.root_run_id),
            spawn_id: Some(request.spawn_id),
            subagent_role: Some(subagent_role),
            provider: request.provider,
            model: request.model,
            scopes: parent.scopes.clone(),
            mcp_tools,
            workspace_roots: vec![request.workspace_root],
            command_prefixes,
            egress_domains: parent.egress_domains.clone(),
            native_tools,
            allow_subagents: false,
            budget_monthly_cents: Some(request.budget_monthly_cents),
            risk_ceiling: parent.risk_ceiling,
            policy_version: parent.policy_version.clone(),
            guardrail_contract_digest: parent.guardrail_contract_digest.clone(),
            issued_at_unix: request.issued_at_unix,
            expires_at_unix: request.expires_at_unix,
            delegable: false,
        },
    )
}

pub fn verify_signed(
    verifying_material: &[u8],
    signed: &SignedGrant,
    verification_time: VerificationTime,
) -> Result<Claims, String> {
    let verifying_key = verifying_key(verifying_material)?;
    if signed.algorithm != "ed25519" || signed.claims.schema != SCHEMA {
        return Err("run capability grant algorithm or schema is unsupported".into());
    }
    if signed
        .claims
        .guardrail_contract_digest
        .as_deref()
        .is_some_and(|digest| !valid_sha256_digest(digest))
    {
        return Err("run capability guardrail contract digest is invalid".into());
    }
    let lineage_complete = match signed.claims.parent_run_id {
        Some(parent_run_id) => {
            parent_run_id != signed.claims.run_id
                && signed.claims.root_run_id.is_some()
                && signed.claims.spawn_id.is_some()
                && signed.claims.subagent_role.is_some()
        }
        None => {
            signed.claims.root_run_id.is_none()
                && signed.claims.spawn_id.is_none()
                && signed.claims.subagent_role.is_none()
        }
    };
    if signed.claims.expires_at_unix <= signed.claims.issued_at_unix
        || signed
            .claims
            .expires_at_unix
            .checked_sub(signed.claims.issued_at_unix)
            .is_none_or(|duration| duration > MAX_LIFETIME_SECONDS)
        || signed.claims.delegable
        || !lineage_complete
    {
        return Err("run capability grant is expired or has invalid time bounds".into());
    }
    if let VerificationTime::ActiveAt(now_unix) = verification_time {
        if signed.claims.issued_at_unix > now_unix.saturating_add(30)
            || signed.claims.expires_at_unix <= now_unix
        {
            return Err("run capability grant is expired or has invalid time bounds".into());
        }
    }
    let claims_json = serde_json::to_vec(&signed.claims)
        .map_err(|error| format!("run capability claims could not be encoded: {error}"))?;
    if signed.payload != URL_SAFE_NO_PAD.encode(&claims_json) {
        return Err("run capability payload does not match its claims".into());
    }
    let signature_bytes = URL_SAFE_NO_PAD
        .decode(&signed.signature)
        .map_err(|_| "run capability grant signature is malformed".to_owned())?;
    let signature_bytes: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| "run capability grant signature is malformed".to_owned())?;
    verifying_key
        .verify(
            &signed_bytes(&claims_json),
            &Signature::from_bytes(&signature_bytes),
        )
        .map_err(|_| "run capability grant signature is invalid".to_owned())?;
    Ok(signed.claims.clone())
}

pub fn verify_encoded(
    verifying_material: &[u8],
    payload: &str,
    signature: &str,
    verification_time: VerificationTime,
) -> Result<Claims, String> {
    let claims_json = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| "run capability payload is malformed".to_owned())?;
    let claims: Claims = serde_json::from_slice(&claims_json)
        .map_err(|_| "run capability claims are malformed".to_owned())?;
    verify_signed(
        verifying_material,
        &SignedGrant {
            algorithm: "ed25519".into(),
            payload: payload.to_owned(),
            signature: signature.to_owned(),
            claims,
        },
        verification_time,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_SIGNING_KEY: [u8; 32] = *b"0123456789abcdef0123456789abcdef";
    const OTHER_SIGNING_KEY: [u8; 32] = *b"fedcba9876543210fedcba9876543210";

    fn test_verifying_key() -> [u8; 32] {
        verifying_key_from_signing_key(&TEST_SIGNING_KEY).unwrap()
    }

    fn request() -> GrantRequest {
        GrantRequest {
            company_id: Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap(),
            run_id: Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap(),
            task_id: None,
            principal: "owner".into(),
            role: "owner".into(),
            provider: "omp".into(),
            model: "openrouter/stealth/ox-alpha".into(),
            workspace_roots: vec!["/workspace/project".into()],
            policy_version: Some("policy-v1".into()),
            guardrail_contract_digest: None,
            allow_subagents: false,
            budget_monthly_cents: Some(2500),
            issued_at_unix: 1_800_000_000,
            expires_at_unix: 1_800_000_900,
        }
    }

    #[test]
    fn signed_grants_bind_the_sealed_effective_guardrail_digest() {
        let key = [7_u8; 32];
        let mut request = request();
        let expected = format!("sha256:{}", "a".repeat(64));
        request.guardrail_contract_digest = Some(expected.clone());

        let grant = issue(&key, request).expect("guardrail-bound grant");
        assert_eq!(
            grant.claims.guardrail_contract_digest.as_deref(),
            Some(expected.as_str())
        );

        let mut malformed = self::request();
        malformed.guardrail_contract_digest = Some("sha256:not-a-digest".into());
        assert!(issue(&key, malformed)
            .expect_err("malformed contract digest must fail closed")
            .contains("guardrail contract digest"));
    }

    #[test]
    fn world_builder_transport_aliases_preserve_exact_task_ceiling() {
        let mut selected = request();
        selected.task_id = Some(Uuid::new_v4());
        let signed =
            desktop::issue_with_task_world_control(&TEST_SIGNING_KEY, selected, false, true)
                .unwrap();
        let claims = verify_encoded(
            &test_verifying_key(),
            &signed.payload,
            &signed.signature,
            VerificationTime::ActiveAt(1_800_000_100),
        )
        .unwrap();
        assert!(claims
            .scopes
            .iter()
            .any(|scope| scope == "company_os:tools"));
        for name in [
            "company_world_history",
            "company_os_world_history",
            "company_world_propose",
            "company_os_world_propose",
            "company_os_world_repair",
        ] {
            let mut intent = action("mcp");
            intent.tool_name = name.into();
            assert!(
                eligible_native_action(&claims, &intent).is_ok(),
                "authorized task world tool {name} refused"
            );
        }
        for name in [
            "company_os_world_accept",
            "company_world_accept",
            "company_os_world_reject",
            "company_os_update_task",
        ] {
            let mut intent = action("mcp");
            intent.tool_name = name.into();
            assert!(
                eligible_native_action(&claims, &intent).is_err(),
                "ungranted tool {name} admitted"
            );
        }
        let ordinary =
            desktop::issue_with_task_world_control(&TEST_SIGNING_KEY, request(), false, false)
                .unwrap();
        assert!(!ordinary
            .claims
            .scopes
            .iter()
            .any(|scope| scope == "company_os:tools"));
        let mut intent = action("mcp");
        intent.tool_name = "company_os_world_propose".into();
        assert!(eligible_native_action(&ordinary.claims, &intent).is_err());
        assert!(
            desktop::issue_with_task_world_control(&TEST_SIGNING_KEY, request(), false, true)
                .is_err()
        );
    }

    #[test]
    fn issue_and_verify_active_grant() {
        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        let claims = verify_encoded(
            &test_verifying_key(),
            &signed.payload,
            &signed.signature,
            VerificationTime::ActiveAt(1_800_000_100),
        )
        .unwrap();
        assert_eq!(claims, signed.claims);
        assert!(claims.mcp_tools.contains(&"company_os_dashboard".into()));
        assert!(!claims.mcp_tools.contains(&"company_os_call_tool".into()));
    }

    #[test]
    fn provider_grant_supports_papercut_capture_without_remediation_authority() {
        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        for tool in [
            "company_os_list_papercuts",
            "company_os_list_papercut_occurrences",
            "company_os_papercut",
        ] {
            assert!(
                signed.claims.mcp_tools.contains(&tool.into()),
                "missing {tool}"
            );
            let mut intent = action("mcp");
            intent.tool_name = tool.into();
            intent.risk_score = 0.6;
            assert!(eligible_native_action(&signed.claims, &intent).is_ok());
        }
        for tool in ["company_os_resolve_papercut", "company_os_promote_papercut"] {
            assert!(!signed.claims.mcp_tools.contains(&tool.into()));
        }
    }

    #[test]
    fn selected_subagent_grant_is_non_delegable_and_uses_only_the_governed_tool() {
        let mut selected = request();
        selected.allow_subagents = true;

        let signed = issue(&TEST_SIGNING_KEY, selected).unwrap();

        assert!(signed.claims.allow_subagents);
        assert!(!signed.claims.delegable);
        assert!(signed
            .claims
            .mcp_tools
            .contains(&"company_os_delegate_subagent".into()));

        let native_spawn = action("subagent");
        assert!(eligible_native_action(&signed.claims, &native_spawn).is_err());
    }

    #[test]
    fn child_grant_is_separately_signed_linked_and_narrower_than_its_parent() {
        let mut selected = request();
        selected.allow_subagents = true;
        selected.guardrail_contract_digest =
            Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
        let parent = issue(&TEST_SIGNING_KEY, selected).unwrap();
        let child = issue_child(
            &TEST_SIGNING_KEY,
            &parent.claims,
            ChildGrantRequest {
                run_id: Uuid::parse_str("00000000-0000-4000-8000-000000000010").unwrap(),
                task_id: Uuid::parse_str("00000000-0000-4000-8000-000000000011").unwrap(),
                spawn_id: Uuid::parse_str("00000000-0000-4000-8000-000000000012").unwrap(),
                root_run_id: parent.claims.run_id,
                subagent_role: "reviewer".into(),
                provider: "omp".into(),
                model: "openrouter/stealth/ox-alpha".into(),
                workspace_root: "/var/lib/hsm/workspace-child".into(),
                budget_monthly_cents: 1200,
                issued_at_unix: parent.claims.issued_at_unix + 10,
                expires_at_unix: parent.claims.expires_at_unix,
            },
        )
        .unwrap();

        assert_ne!(child.claims.grant_id, parent.claims.grant_id);
        assert_eq!(child.claims.parent_run_id, Some(parent.claims.run_id));
        assert_eq!(child.claims.root_run_id, Some(parent.claims.run_id));
        assert_eq!(child.claims.subagent_role.as_deref(), Some("reviewer"));
        assert!(!child.claims.allow_subagents);
        assert!(!child.claims.delegable);
        assert_eq!(child.claims.budget_monthly_cents, Some(1200));
        assert_eq!(
            child.claims.guardrail_contract_digest,
            parent.claims.guardrail_contract_digest
        );
        assert_eq!(
            child.claims.workspace_roots,
            vec!["/var/lib/hsm/workspace-child"]
        );
        assert_ne!(child.claims.workspace_roots, parent.claims.workspace_roots);
        assert!(!child
            .claims
            .mcp_tools
            .contains(&"company_os_delegate_subagent".into()));
        assert!(child
            .claims
            .mcp_tools
            .iter()
            .all(|tool| parent.claims.mcp_tools.contains(tool)));
        verify_signed(
            &test_verifying_key(),
            &child,
            VerificationTime::ActiveAt(parent.claims.issued_at_unix + 20),
        )
        .unwrap();

        for (provider, model, budget) in [
            ("codex", "openrouter/stealth/ox-alpha", 1200),
            ("omp", "other/model", 1200),
            ("omp", "openrouter/stealth/ox-alpha", 2501),
        ] {
            let refused = issue_child(
                &TEST_SIGNING_KEY,
                &parent.claims,
                ChildGrantRequest {
                    run_id: Uuid::new_v4(),
                    task_id: Uuid::new_v4(),
                    spawn_id: Uuid::new_v4(),
                    root_run_id: parent.claims.run_id,
                    subagent_role: "reviewer".into(),
                    provider: provider.into(),
                    model: model.into(),
                    workspace_root: "/var/lib/hsm/workspace-child".into(),
                    budget_monthly_cents: budget,
                    issued_at_unix: parent.claims.issued_at_unix + 10,
                    expires_at_unix: parent.claims.expires_at_unix,
                },
            );
            assert!(refused.is_err());
        }

        for workspace_root in ["", ".", "/", "relative/workspace", "/tmp/../shared"] {
            let refused = issue_child(
                &TEST_SIGNING_KEY,
                &parent.claims,
                ChildGrantRequest {
                    run_id: Uuid::new_v4(),
                    task_id: Uuid::new_v4(),
                    spawn_id: Uuid::new_v4(),
                    root_run_id: parent.claims.run_id,
                    subagent_role: "worker".into(),
                    provider: "omp".into(),
                    model: "openrouter/stealth/ox-alpha".into(),
                    workspace_root: workspace_root.into(),
                    budget_monthly_cents: 1200,
                    issued_at_unix: parent.claims.issued_at_unix + 10,
                    expires_at_unix: parent.claims.expires_at_unix,
                },
            );
            assert!(
                refused.is_err(),
                "unsafe child root was accepted: {workspace_root}"
            );
        }
    }

    #[test]
    fn read_only_subagent_grants_remove_mutation_authority_but_worker_grants_preserve_it() {
        let mut selected = request();
        selected.allow_subagents = true;
        let mut parent = issue(&TEST_SIGNING_KEY, selected).unwrap().claims;
        parent.mcp_tools.push("company_os_update_task".into());
        parent.native_tools.extend(["write".into(), "bash".into()]);
        parent.command_prefixes.push("cargo test".into());

        let child = |role: &str| {
            issue_child(
                &TEST_SIGNING_KEY,
                &parent,
                ChildGrantRequest {
                    run_id: Uuid::new_v4(),
                    task_id: Uuid::new_v4(),
                    spawn_id: Uuid::new_v4(),
                    root_run_id: parent.run_id,
                    subagent_role: role.into(),
                    provider: parent.provider.clone(),
                    model: parent.model.clone(),
                    workspace_root: "/var/lib/hsm/workspace-child".into(),
                    budget_monthly_cents: 1200,
                    issued_at_unix: parent.issued_at_unix + 10,
                    expires_at_unix: parent.expires_at_unix,
                },
            )
            .unwrap()
            .claims
        };

        for role in ["scout", "researcher", "reviewer", "oracle"] {
            let claims = child(role);
            assert!(!claims.mcp_tools.contains(&"company_os_update_task".into()));
            assert!(!claims.native_tools.contains(&"write".into()));
            // Shell survives into the read-only grant, bounded by the parsed
            // read-only classifier rather than removed outright.
            assert!(claims.native_tools.contains(&"bash".into()));
            assert!(claims.command_prefixes.contains(&"cargo test".into()));

            let mut write = action("file_write");
            write.tool_name = "write".into();
            write.targets = vec!["/var/lib/hsm/workspace-child/src/lib.rs".into()];
            assert!(eligible_native_action(&claims, &write)
                .expect_err("read-only role must refuse file writes")
                .contains("read-only"));

            let mut read = action("file_read");
            read.tool_name = "read_file".into();
            read.targets = vec!["/var/lib/hsm/workspace-child/src/lib.rs".into()];
            assert!(eligible_native_action(&claims, &read).is_ok());
            read.tool_name = "write".into();
            assert!(eligible_native_action(&claims, &read)
                .expect_err("read-only role must refuse a mutating tool disguised as a read")
                .contains("read-only"));

            for kind in ["browser", "subagent"] {
                assert!(eligible_native_action(&claims, &action(kind))
                    .expect_err("read-only role must refuse non-read actions")
                    .contains("read-only"));
            }
            // A shell action without a command, or with a mutating or
            // unclassifiable command, is refused by the role gate.
            let mut shell = action("shell");
            shell.tool_name = "bash".into();
            assert!(eligible_native_action(&claims, &shell).is_err());
            for command in ["cargo test --all", "rm -rf target", "frobnicate"] {
                shell.command = Some(command.into());
                assert!(eligible_native_action(&claims, &shell)
                    .expect_err("read-only role must refuse a non-read-only shell command")
                    .contains("read-only"));
            }

            let mut stale_claims = claims.clone();
            stale_claims.mcp_tools.push("company_os_update_task".into());
            let mut mutating_mcp = action("mcp");
            mutating_mcp.tool_name = "company_os_update_task".into();
            assert!(eligible_native_action(&stale_claims, &mutating_mcp)
                .expect_err("role gate must override stale mutating MCP authority")
                .contains("read-only"));
        }

        let worker = child("worker");
        assert!(worker.mcp_tools.contains(&"company_os_update_task".into()));
        assert!(worker.native_tools.contains(&"write".into()));
        assert!(worker.native_tools.contains(&"bash".into()));
        assert!(worker.command_prefixes.contains(&"cargo test".into()));
        let mut write = action("file_write");
        write.tool_name = "write".into();
        write.targets = vec!["/var/lib/hsm/workspace-child/src/lib.rs".into()];
        assert!(eligible_native_action(&worker, &write).is_ok());
    }

    #[test]
    fn a_scout_subagent_may_run_a_read_only_classified_bash_command_but_not_a_mutating_one() {
        let mut selected = request();
        selected.allow_subagents = true;
        let mut parent = issue(&TEST_SIGNING_KEY, selected).unwrap().claims;
        parent.native_tools.push("bash".into());
        parent
            .command_prefixes
            .extend(["git".into(), "ls".into(), "rm".into()]);
        let scout = issue_child(
            &TEST_SIGNING_KEY,
            &parent,
            ChildGrantRequest {
                run_id: Uuid::new_v4(),
                task_id: Uuid::new_v4(),
                spawn_id: Uuid::new_v4(),
                root_run_id: parent.run_id,
                subagent_role: "scout".into(),
                provider: parent.provider.clone(),
                model: parent.model.clone(),
                workspace_root: "/var/lib/hsm/workspace-child".into(),
                budget_monthly_cents: 1200,
                issued_at_unix: parent.issued_at_unix + 10,
                expires_at_unix: parent.expires_at_unix,
            },
        )
        .unwrap()
        .claims;

        let mut shell = action("shell");
        shell.tool_name = "bash".into();
        shell.command = Some("git status --short".into());
        let admitted = eligible_native_action(&scout, &shell).expect("read-only command admitted");
        assert_eq!(admitted.action_kind, "tool_execution");

        shell.command = Some("ls -la".into());
        assert!(eligible_native_action(&scout, &shell).is_ok());

        // Within the prefix ceiling but mutating: refused by the role gate
        // before the prefix check is even reached.
        shell.command = Some("rm -rf target".into());
        assert!(eligible_native_action(&scout, &shell)
            .expect_err("mutating command refused for a scout")
            .contains("mutating"));
        shell.command = Some("git push origin main".into());
        assert!(eligible_native_action(&scout, &shell)
            .expect_err("mutating git subcommand refused for a scout")
            .contains("mutating"));
        // Read-only by parse but outside the signed prefix ceiling: still refused.
        shell.command = Some("cat Cargo.toml".into());
        assert!(eligible_native_action(&scout, &shell)
            .expect_err("prefix ceiling still applies")
            .contains("command-prefix"));

        // A worker child keeps ordinary shell authority for the same command.
        let worker = issue_child(
            &TEST_SIGNING_KEY,
            &parent,
            ChildGrantRequest {
                run_id: Uuid::new_v4(),
                task_id: Uuid::new_v4(),
                spawn_id: Uuid::new_v4(),
                root_run_id: parent.run_id,
                subagent_role: "worker".into(),
                provider: parent.provider.clone(),
                model: parent.model.clone(),
                workspace_root: "/var/lib/hsm/workspace-child".into(),
                budget_monthly_cents: 1200,
                issued_at_unix: parent.issued_at_unix + 10,
                expires_at_unix: parent.expires_at_unix,
            },
        )
        .unwrap()
        .claims;
        shell.command = Some("rm -rf target".into());
        assert!(eligible_native_action(&worker, &shell).is_ok());
    }

    #[test]
    fn child_derivation_refuses_a_malformed_parent_guardrail_digest() {
        let mut selected = request();
        selected.allow_subagents = true;
        let mut parent = issue(&TEST_SIGNING_KEY, selected).unwrap().claims;
        parent.guardrail_contract_digest = Some("sha256:not-valid".into());

        let error = issue_child(
            &TEST_SIGNING_KEY,
            &parent,
            ChildGrantRequest {
                run_id: Uuid::new_v4(),
                task_id: Uuid::new_v4(),
                spawn_id: Uuid::new_v4(),
                root_run_id: parent.run_id,
                subagent_role: "worker".into(),
                provider: parent.provider.clone(),
                model: parent.model.clone(),
                workspace_root: "/var/lib/hsm/workspace-child".into(),
                budget_monthly_cents: 1200,
                issued_at_unix: parent.issued_at_unix + 10,
                expires_at_unix: parent.expires_at_unix,
            },
        )
        .expect_err("malformed sealed guardrail identity must fail closed");
        assert!(error.contains("guardrail contract digest"), "{error}");
    }

    #[test]
    fn tamper_wrong_secret_and_expiry_fail_closed() {
        let mut signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        signed.claims.workspace_roots = vec!["/".into()];
        assert!(verify_signed(
            &test_verifying_key(),
            &signed,
            VerificationTime::ActiveAt(1_800_000_100)
        )
        .is_err());

        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        assert!(verify_signed(
            &verifying_key_from_signing_key(&OTHER_SIGNING_KEY).unwrap(),
            &signed,
            VerificationTime::ActiveAt(1_800_000_100)
        )
        .is_err());
        assert!(verify_signed(
            &test_verifying_key(),
            &signed,
            VerificationTime::ActiveAt(1_800_001_000)
        )
        .is_err());
    }

    #[test]
    fn signature_only_mode_allows_terminal_settlement_after_expiry() {
        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        assert!(verify_encoded(
            &test_verifying_key(),
            &signed.payload,
            &signed.signature,
            VerificationTime::SignatureOnly,
        )
        .is_ok());
    }

    #[test]
    fn bounded_identity_lifetime_and_workspace_are_enforced() {
        let mut invalid = request();
        invalid.principal = "owner admin".into();
        assert!(issue(&TEST_SIGNING_KEY, invalid).is_err());

        let mut invalid = request();
        invalid.expires_at_unix = invalid.issued_at_unix + MAX_LIFETIME_SECONDS + 1;
        assert!(issue(&TEST_SIGNING_KEY, invalid).is_err());

        let mut invalid = request();
        invalid.workspace_roots = vec!["relative".into()];
        assert!(issue(&TEST_SIGNING_KEY, invalid).is_err());
    }

    fn action(kind: &str) -> NativeActionIntent {
        NativeActionIntent {
            action_id: Uuid::parse_str("00000000-0000-4000-8000-000000000004").unwrap(),
            kind: kind.into(),
            tool_name: "tool".into(),
            targets: Vec::new(),
            command: None,
            egress_domain: None,
            risk_score: 0.1,
        }
    }

    #[test]
    fn top_level_grant_allows_brokered_read_only_shell_commands_without_a_doorbell() {
        let claims = issue(&TEST_SIGNING_KEY, request()).unwrap().claims;
        assert!(claims.native_tools.contains(&"bash".into()));
        assert!(claims.command_prefixes.contains(&"pwd".into()));

        let mut shell = action("shell");
        shell.tool_name = "bash".into();
        shell.command = Some("pwd".into());
        assert_eq!(
            eligible_native_action(&claims, &shell).unwrap().baseline,
            BaselineDecision::Allow
        );
    }

    #[test]
    fn native_action_eligibility_is_exact_and_fail_closed() {
        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        let claims = signed.claims;

        let mut read = action("file_read");
        read.tool_name = "read_file".into();
        read.targets = vec!["/workspace/project/src/lib.rs".into()];
        assert_eq!(
            eligible_native_action(&claims, &read).unwrap().baseline,
            BaselineDecision::Allow
        );

        read.targets = vec!["/workspace/project/../../secret".into()];
        assert!(eligible_native_action(&claims, &read).is_err());

        let mut shell = action("shell");
        shell.command = Some("git status; curl example.com".into());
        assert!(eligible_native_action(&claims, &shell).is_err());

        let mut mcp = action("mcp");
        mcp.tool_name = "company_os_update_task".into();
        assert!(eligible_native_action(&claims, &mcp).is_err());
        assert!(eligible_native_action(&claims, &action("unsupported")).is_err());
    }

    #[test]
    fn native_action_eligibility_enforces_the_signed_native_tool_ceiling() {
        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        let mut claims = signed.claims;

        let mut write = action("file_write");
        write.tool_name = "write".into();
        write.targets = vec!["/workspace/project/src/lib.rs".into()];
        assert!(eligible_native_action(&claims, &write)
            .expect_err("an ungranted write tool must be refused")
            .contains("native-tool ceiling"));

        let mut shell = action("shell");
        shell.tool_name = "shell".into();
        shell.command = Some("git status".into());
        assert!(eligible_native_action(&claims, &shell)
            .expect_err("an ungranted shell tool must be refused")
            .contains("native-tool ceiling"));

        let mut browser = action("browser");
        browser.tool_name = "browser".into();
        browser.egress_domain = Some("localhost".into());
        assert!(eligible_native_action(&claims, &browser)
            .expect_err("an ungranted browser tool must be refused")
            .contains("native-tool ceiling"));

        claims
            .native_tools
            .extend(["write".into(), "shell".into(), "browser".into()]);
        assert!(eligible_native_action(&claims, &write).is_ok());
        assert!(eligible_native_action(&claims, &shell).is_ok());
        assert!(eligible_native_action(&claims, &browser).is_ok());
    }

    #[test]
    fn action_binding_digest_changes_for_every_security_dimension() {
        let signed = issue(&TEST_SIGNING_KEY, request()).unwrap();
        let claims = signed.claims;
        let mut read = action("file_read");
        read.tool_name = "read_file".into();
        read.targets = vec!["/workspace/project/src/lib.rs".into()];
        let eligible = eligible_native_action(&claims, &read).unwrap();
        let original = native_action_binding_digest(
            claims.company_id,
            claims.run_id,
            claims.grant_id,
            &read,
            &eligible,
        );

        read.tool_name = "different_reader".into();
        let changed = native_action_binding_digest(
            claims.company_id,
            claims.run_id,
            claims.grant_id,
            &read,
            &eligible,
        );
        assert_ne!(original, changed);
        assert!(original.starts_with("sha256:"));
        assert_eq!(original.len(), 71);
    }
}
