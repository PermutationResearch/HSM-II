//! Vendor coding-CLI lane: provider registry and governed credential resolution.
//!
//! The hardened `coding_worker` lane ([`super::coding_worker_runtime`]) runs an
//! arbitrary worker binary with no network and no filesystem writes. A vendor
//! coding CLI cannot live there — it must reach its provider API and must launch
//! itself — so it gets a **separate, weaker, explicitly documented tier**
//! ([`super::coding_worker_runtime::Containment::VendorCli`]). This module owns
//! the provider dimension of that tier.
//!
//! ## What is provider-specific
//!
//! Only three things: which binary to launch, which credential the CLI needs,
//! and which of its *native* tools must be refused so mutations cannot bypass
//! the governed ToolRegistry re-entry. Everything else — admission, run
//! authority, frame protocol, tool re-entry, receipts, settlement — is shared
//! with the hardened lane.
//!
//! ## Credentials
//!
//! [`super::coding_worker_runtime`] refuses credential-shaped env names even
//! when an operator allowlists them, because a hardened worker's only credential
//! is its one-time run token. A vendor CLI genuinely needs a provider API key,
//! so this lane resolves **exactly one** key per provider from the governed
//! `company_credentials` vault — company-scoped and decrypted through the same
//! path [`super::model_gateway`] uses for BYO OpenRouter keys — and injects it
//! under exactly one known name. Arbitrary credential-shaped env passthrough
//! stays refused.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rand::RngCore;
use sqlx::PgPool;
use uuid::Uuid;

/// Adapter family kill switches and receipts identify this lane by. Individual
/// providers register as `vendor_cli:<provider>` so one can be disabled without
/// touching the others.
pub const VENDOR_CLI_ADAPTER: &str = "vendor_cli";
/// Explicit host-local Codex subscription credentials.  This is intentionally
/// not inferred from `HOME`: unattended Company OS work must opt into the
/// host's subscription file and the file is copied into a disposable run home
/// before the CLI starts.
pub const CODEX_SUBSCRIPTION_AUTH_FILE_ENV: &str = "HSM_VENDOR_CLI_CODEX_AUTH_FILE";
const MAX_CODEX_AUTH_FILE_BYTES: usize = 1024 * 1024;

/// A coding agent this lane can drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorProvider {
    ClaudeCode,
    Codex,
    Gemini,
    OpenCode,
}

impl VendorProvider {
    /// Parses an operator-supplied provider name. Unknown names fail closed —
    /// there is no default provider.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "claude_code" | "claude" => Ok(Self::ClaudeCode),
            "codex" | "openai_codex" => Ok(Self::Codex),
            "gemini" | "gemini_cli" => Ok(Self::Gemini),
            "opencode" | "opencode_cli" => Ok(Self::OpenCode),
            // Not a vendor CLI. Driving an OpenRouter model directly is what
            // the `rlm_repl` backend already does through `model_gateway`;
            // duplicating it here would be a second implementation of a
            // working one.
            "openrouter" | "openrouter_inline" => Err(
                "openrouter is not a vendor CLI; use the `rlm_repl` backend, \
                 which drives OpenRouter models through the model gateway"
                    .to_string(),
            ),
            other => Err(format!(
                "unknown vendor CLI provider {other:?}; expected one of \
                 claude_code, codex, gemini, opencode"
            )),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::OpenCode => "opencode",
        }
    }

    /// Kill-switch adapter name. `HSM_WORKER_KILL_ADAPTERS=vendor_cli:codex`
    /// disables one provider; `vendor_cli` is not itself matched by this, so
    /// disabling the whole family means listing each provider (or using the
    /// company/global scope).
    #[must_use]
    pub fn adapter_name(self) -> String {
        format!("{VENDOR_CLI_ADAPTER}:{}", self.as_str())
    }

    /// Binds runtime admission to the public Company OS adapter contract.
    /// Catalog-only providers cannot launch: the manifest must exist, validate,
    /// and identify the vendor CLI execution mode used by this lane.
    pub fn validate_manifest(self) -> Result<(), String> {
        let adapter_name = self.adapter_name();
        let manifest = super::adapter_protocol::adapter_manifest(&adapter_name)
            .ok_or_else(|| format!("missing adapter manifest {adapter_name}"))?;
        manifest.validate()?;
        if manifest.execution_mode != super::adapter_protocol::AdapterExecutionMode::VendorCli {
            return Err(format!(
                "adapter manifest {adapter_name} has incompatible execution mode {:?}",
                manifest.execution_mode
            ));
        }
        Ok(())
    }

    /// Env var naming the vendor binary. Unset means the provider is not
    /// configured on this host and the lane refuses rather than guessing a path.
    #[must_use]
    pub fn binary_env_var(self) -> Option<&'static str> {
        match self {
            Self::ClaudeCode => Some("HSM_VENDOR_CLI_CLAUDE_CODE_BIN"),
            Self::Codex => Some("HSM_VENDOR_CLI_CODEX_BIN"),
            Self::Gemini => Some("HSM_VENDOR_CLI_GEMINI_BIN"),
            Self::OpenCode => Some("HSM_VENDOR_CLI_OPENCODE_BIN"),
        }
    }

    /// The single env name the resolved provider credential is injected under.
    #[must_use]
    pub fn api_key_env_var(self) -> &'static str {
        match self {
            Self::ClaudeCode => "ANTHROPIC_API_KEY",
            Self::Codex => "OPENAI_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
            Self::OpenCode => "OPENROUTER_API_KEY",
        }
    }

    /// The session gateway upstream this CLI can be pointed at, and the env
    /// name that sets its API root. `None` means the CLI has no verified
    /// base-URL override yet, so it still receives the vault key directly.
    ///
    /// Claude Code: `ANTHROPIC_BASE_URL` is an origin; the CLI appends
    /// `/v1/messages` and sends `ANTHROPIC_API_KEY` as `x-api-key`.
    #[must_use]
    pub fn session_gateway(self) -> Option<(super::session_gateway::Upstream, &'static str)> {
        match self {
            Self::ClaudeCode => Some((
                super::session_gateway::Upstream::Anthropic,
                "ANTHROPIC_BASE_URL",
            )),
            Self::Codex | Self::Gemini | Self::OpenCode => None,
        }
    }

    /// `company_credentials.provider_key` values accepted for this provider,
    /// most specific first.
    #[must_use]
    pub fn credential_provider_keys(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &["anthropic_api_key", "anthropic"],
            Self::Codex => &["openai_api_key", "openai"],
            Self::Gemini => &["gemini_api_key", "google_api_key", "gemini"],
            Self::OpenCode => &["openrouter_api_key", "openrouter"],
        }
    }

    /// Native CLI tools this provider is asked to refuse.
    ///
    /// **Defence in depth, not the boundary.** The boundary is the lane's
    /// sandbox: the clone is read-only to the CLI, so a native `Write`,
    /// `apply_patch`, or shell redirect fails with `EPERM` whether or not the
    /// CLI honours these flags. Refusing them anyway saves the model wasted
    /// turns discovering that the hard way, and keeps edits on the governed
    /// path by default.
    ///
    /// An empty list is therefore acceptable — it costs efficiency, not
    /// containment. Names are still never guessed: an unmatched entry is inert,
    /// but a wrong one would imply a refusal that was never configured.
    ///
    /// Claude Code's list mirrors `BUILTIN_FILE_MUTATION_TOOLS` in
    /// `services/claude-harness/src/runner.ts`. Gemini's feeds `excludeTools`
    /// in the generated `settings.json`, in both documented naming schemes.
    #[must_use]
    pub fn disallowed_native_tools(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &["Edit", "Write", "MultiEdit", "NotebookEdit"],
            Self::Gemini => &[
                "write_file",
                "edit",
                "replace",
                "run_shell_command",
                "WriteFileTool",
                "EditTool",
                "ShellTool",
            ],
            Self::OpenCode => &["edit", "write", "patch", "bash", "external_directory"],
            // Codex exposes no documented tool-level disable. That is an
            // efficiency gap, not a containment gap — see the doc comment.
            Self::Codex => &[],
        }
    }

    /// Whether this provider may actually run.
    ///
    /// The requirement is that the CLI accepts **our MCP server as a tool
    /// source**, so governed tools are reachable. It is deliberately *not*
    /// "the CLI can disable its native mutators": containment comes from the
    /// lane's sandbox making the clone read-only, which holds regardless of
    /// what the CLI is willing to switch off.
    ///
    /// Verification status (see `docs/company-os/VENDOR_CLI_LANE.md`):
    /// - `claude_code`: `--mcp-config`, the surface `services/claude-harness`
    ///   drives in production.
    /// - `gemini`: `mcpServers` in `settings.json`, written into the run's
    ///   disposable `HOME` (no flag exists to point at a settings file).
    /// - `codex`: `mcp_servers` in `config.toml`, likewise written into the
    ///   run's `HOME`. It has no tool-level disable, which costs efficiency
    ///   rather than containment.
    ///
    /// Every registered provider is enabled: an unverifiable one is not added
    /// here in the first place, so there is no disabled-but-present state to
    /// reason about.
    #[must_use]
    pub fn is_enabled(self) -> bool {
        match self {
            Self::ClaudeCode | Self::Gemini | Self::Codex | Self::OpenCode => true,
        }
    }

    /// Whether this CLI can act on operator guidance injected mid-run.
    ///
    /// This is a property of the vendor's process model, not of our delivery:
    /// a CLI launched in one-shot mode has already stopped reading input by the
    /// time guidance arrives, so a `Steer` frame would be discarded. Recording
    /// it lets the steer API refuse honestly rather than report a delivery the
    /// CLI will drop.
    ///
    /// - `claude_code`: yes — `--input-format stream-json` takes further user
    ///   turns on stdin without relaunching (verified 2026-08-06).
    /// - `gemini`: no — `--prompt` is one-shot and no streaming-input mode is
    ///   documented.
    #[must_use]
    pub fn supports_steer(self) -> bool {
        match self {
            Self::ClaudeCode => true,
            Self::Gemini | Self::Codex | Self::OpenCode => false,
        }
    }
}

impl std::fmt::Display for VendorProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

fn validate_private_regular_metadata(metadata: &std::fs::Metadata) -> Result<(), String> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Codex subscription auth file must be a regular non-symlink file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err("Codex subscription auth file must be owned by the current user".into());
        }
        if metadata.permissions().mode() & 0o7777 != 0o600 {
            return Err("Codex subscription auth file must have mode 0600".into());
        }
    }
    #[cfg(not(unix))]
    {
        return Err("Codex subscription auth staging requires Unix file-mode support".into());
    }
    Ok(())
}

fn validate_private_regular_file(path: &Path) -> Result<std::fs::Metadata, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| {
        "Codex subscription auth file is unavailable or could not be inspected".to_string()
    })?;
    validate_private_regular_metadata(&metadata)?;
    Ok(metadata)
}

/// Read and minimally validate a local Codex subscription login without
/// returning or logging its token.  The CLI owns the full auth-file schema;
/// Company OS only requires the subscription token region it must hand off.
fn read_codex_subscription_auth(path: &Path) -> Result<Vec<u8>, String> {
    #[cfg(not(unix))]
    {
        let _ = path;
        return Err("Codex subscription auth staging requires Unix file-mode support".into());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| {
                "Codex subscription auth file is unavailable or could not be read".to_string()
            })?;
        let metadata = file
            .metadata()
            .map_err(|_| "Codex subscription auth file could not be inspected".to_string())?;
        validate_private_regular_metadata(&metadata)?;
        if metadata.len() > MAX_CODEX_AUTH_FILE_BYTES as u64 {
            return Err("Codex subscription auth file exceeds the allowed size".into());
        }
        let mut bytes =
            Vec::with_capacity((metadata.len() as usize).min(MAX_CODEX_AUTH_FILE_BYTES));
        file.take((MAX_CODEX_AUTH_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "Codex subscription auth file could not be read".to_string())?;
        if bytes.len() > MAX_CODEX_AUTH_FILE_BYTES {
            return Err("Codex subscription auth file exceeds the allowed size".into());
        }
        let document: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
            "Codex subscription auth file is malformed or has no usable subscription token"
                .to_string()
        })?;
        let usable_token = document
            .pointer("/tokens/access_token")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .is_some_and(|token| !token.is_empty());
        if !usable_token {
            return Err(
                "Codex subscription auth file is malformed or has no usable subscription token"
                    .into(),
            );
        }
        Ok(bytes)
    }
}

/// Resolve an explicitly configured local Codex subscription file.  A missing
/// setting is a normal `None` so the caller can prefer a governed tenant API
/// key; malformed or unsafe explicit settings fail closed.
pub fn resolve_codex_subscription_auth_file() -> Result<Option<PathBuf>, String> {
    let Some(raw) = std::env::var(CODEX_SUBSCRIPTION_AUTH_FILE_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err("Codex subscription auth file path must be absolute".into());
    }
    // Validate the operator-supplied spelling before canonicalizing so a
    // symlink at the auth-file path is never accepted as a credential source.
    read_codex_subscription_auth(&path)?;
    Ok(Some(path))
}

/// Copy the validated subscription login into the run's isolated Codex home.
/// The destination is create-new so a stale or unexpected file can never be
/// silently overwritten.  The returned file contains credentials; callers must
/// keep it out of manifests, receipts, logs, and task metadata.
pub fn stage_codex_subscription_auth_file(source: &Path, destination: &Path) -> Result<(), String> {
    let bytes = read_codex_subscription_auth(source)?;
    let parent = destination
        .parent()
        .ok_or_else(|| "Codex subscription auth destination has no parent".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|_| "Codex subscription auth directory could not be created".to_string())?;
    let parent_metadata = std::fs::symlink_metadata(parent)
        .map_err(|_| "Codex subscription auth directory could not be inspected".to_string())?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
        return Err("Codex subscription auth directory must be a regular directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "Codex subscription auth directory could not be secured".to_string())?;
    }

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = options
        .open(destination)
        .map_err(|_| "Codex subscription auth destination could not be created".to_string())?;
    file.write_all(&bytes)
        .map_err(|_| "Codex subscription auth destination could not be written".to_string())?;
    file.sync_all()
        .map_err(|_| "Codex subscription auth destination could not be synced".to_string())?;
    validate_private_regular_file(destination)?;
    Ok(())
}

/// Reads and decrypts this provider's API key from the governed company vault.
///
/// Returns `Ok(None)` when the company has no connected credential for the
/// provider — the caller decides whether that is fatal (it is, for every
/// provider that must reach an API).
///
/// # Errors
///
/// Propagates query and decryption failures; never falls back to process env,
/// so a missing vault entry cannot be silently satisfied by an ambient key.
pub async fn resolve_provider_credential(
    pool: &PgPool,
    company_id: Uuid,
    provider: VendorProvider,
) -> Result<Option<String>, String> {
    let keys: Vec<String> = provider
        .credential_provider_keys()
        .iter()
        .map(|k| (*k).to_string())
        .collect();
    let row: Option<(String, String)> = sqlx::query_as(
        r#"SELECT provider_key, secret_value FROM company_credentials
           WHERE company_id = $1
             AND provider_key = ANY($2)
             AND status = 'connected'
           ORDER BY array_position($2, provider_key)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&keys)
    .fetch_optional(pool)
    .await
    .map_err(|error| error.to_string())?;

    let Some((provider_key, encrypted)) = row else {
        return Ok(None);
    };
    let context = super::workspace_catalog::company_credential_context(company_id, &provider_key);
    let plain = super::workspace_catalog::decrypt_company_secret_stored_for(&context, &encrypted)
        .map_err(|error| error.to_string())?;
    let trimmed = plain.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(trimmed.to_string()))
}

/// Coordinates of the Company OS executor's MCP server — the vendor CLI's only
/// tool source, and the same governed registry `services/claude-harness` drives.
///
/// The CLI spawns this itself, so the lane must permit `command` to exec and
/// `script_root` to be read. The host retains the control token and injects only a run token.
#[derive(Clone, Debug)]
pub struct ExecutorMcp {
    /// Runner for the MCP server (e.g. a pinned `tsx` or `node`).
    pub command: PathBuf,
    /// The MCP server entry script.
    pub script: PathBuf,
    /// Directory made readable so the runner can load the script and its deps.
    pub script_root: PathBuf,
    pub url: String,
    control_token: String,
}

/// Resolve the smallest useful read root for a JavaScript MCP entry point.
///
/// Compiled entries commonly live in `dist/` while their bare package imports
/// resolve through the sibling package-level `node_modules/`. Granting only
/// `dist/` therefore breaks module loading. We inspect at most the entry
/// directory and its direct parent, avoiding an accidental walk up to the
/// repository or filesystem root.
fn executor_mcp_script_root(script: &Path) -> Result<PathBuf, String> {
    let parent = script
        .parent()
        .ok_or_else(|| "HSM_EXECUTOR_MCP_SCRIPT has no parent directory".to_string())?;
    for candidate in parent.ancestors().take(2) {
        if candidate.join("package.json").is_file() {
            return Ok(candidate.to_path_buf());
        }
    }
    Ok(parent.to_path_buf())
}

impl ExecutorMcp {
    /// Register a short-lived executor capability for one host-selected clone.
    /// The host control bearer never crosses into the vendor process.
    ///
    /// `ttl_ms` bounds the capability to the run's own deadline, so a revoke
    /// that fails (or a cancelled run that never reaches it) leaves a token
    /// that dies with the run rather than at the executor's ceiling.
    pub async fn register_run(
        &self,
        company_id: Uuid,
        run_id: Uuid,
        workspace_root: &Path,
        ttl_ms: u64,
    ) -> Result<String, String> {
        let mut token_bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut token_bytes);
        let token: String = token_bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "executor registration client could not be built".to_string())?;
        let response = client
            .post(format!("{}/runs/register", self.url.trim_end_matches('/')))
            .bearer_auth(&self.control_token)
            .json(&serde_json::json!({
                "token": token,
                "companyId": company_id,
                "runId": run_id,
                "workspaceRoot": workspace_root.to_string_lossy(),
                "ttlMs": ttl_ms,
            }))
            .send()
            .await
            .map_err(|_| "executor run registration failed".to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "executor run registration refused with HTTP {}",
                response.status()
            ));
        }
        Ok(token)
    }

    pub async fn revoke_run(&self, token: &str) -> Result<(), String> {
        let response = reqwest::Client::new()
            .post(format!("{}/runs/revoke", self.url.trim_end_matches('/')))
            .timeout(std::time::Duration::from_secs(5))
            .bearer_auth(&self.control_token)
            .json(&serde_json::json!({ "token": token }))
            .send()
            .await
            .map_err(|_| "executor run capability revocation failed".to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "executor run capability revocation refused with HTTP {}",
                response.status()
            ));
        }
        Ok(())
    }

    /// Env the shim needs to describe this server to the CLI.
    #[must_use]
    pub fn injected_env(&self, run_token: &str) -> Vec<(String, String)> {
        vec![
            (
                "HSM_EXECUTOR_MCP_COMMAND".to_string(),
                self.command.to_string_lossy().into_owned(),
            ),
            (
                "HSM_EXECUTOR_MCP_SCRIPT".to_string(),
                self.script.to_string_lossy().into_owned(),
            ),
            ("HSM_EXECUTOR_URL".to_string(), self.url.clone()),
            ("HSM_EXECUTOR_RUN_TOKEN".to_string(), run_token.to_string()),
        ]
    }
}

/// Resolves the executor MCP server from operator configuration.
///
/// Every field is required and nothing is guessed from `PATH` or a relative
/// path: the lane also has to name these in its sandbox profile, so a wrong
/// guess would either fail opaquely or widen containment.
///
/// # Errors
///
/// Names the first missing or unresolvable setting.
pub fn resolve_executor_mcp() -> Result<ExecutorMcp, String> {
    let required = |name: &str| -> Result<String, String> {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{name} is not configured"))
    };
    let command = PathBuf::from(required("HSM_EXECUTOR_MCP_COMMAND")?);
    let script = PathBuf::from(required("HSM_EXECUTOR_MCP_SCRIPT")?);
    let script_root = executor_mcp_script_root(&script)?;
    Ok(ExecutorMcp {
        command,
        script,
        script_root,
        url: required("HSM_EXECUTOR_URL")?,
        control_token: required("HSM_EXECUTOR_CONTROL_TOKEN")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_parse_accepts_aliases_and_refuses_unknown() {
        assert_eq!(
            VendorProvider::parse("claude-code").unwrap(),
            VendorProvider::ClaudeCode
        );
        assert_eq!(
            VendorProvider::parse("  OpenAI_Codex ").unwrap(),
            VendorProvider::Codex
        );
        assert_eq!(
            VendorProvider::parse("gemini_cli").unwrap(),
            VendorProvider::Gemini
        );
        assert_eq!(
            VendorProvider::parse("opencode_cli").unwrap(),
            VendorProvider::OpenCode
        );
        assert!(VendorProvider::parse("").is_err());
        assert!(VendorProvider::parse("cursor").is_err());
    }

    /// OpenRouter is not a vendor CLI — `rlm_repl` already drives OpenRouter
    /// models through the model gateway. The refusal must say so, or an
    /// operator will read "unknown provider" and assume the capability is
    /// missing rather than living under a different backend.
    #[test]
    fn openrouter_is_refused_with_a_pointer_to_the_backend_that_does_it() {
        for alias in ["openrouter", "openrouter_inline"] {
            let error = VendorProvider::parse(alias).expect_err("not a vendor CLI");
            assert!(error.contains("rlm_repl"), "{error}");
        }
    }

    #[test]
    fn each_provider_has_a_distinct_kill_switch_adapter_name() {
        let providers = [
            VendorProvider::ClaudeCode,
            VendorProvider::Codex,
            VendorProvider::Gemini,
            VendorProvider::OpenCode,
        ];
        let mut names: Vec<String> = providers.iter().map(|p| p.adapter_name()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), providers.len());
        assert!(names.iter().all(|n| n.starts_with("vendor_cli:")));
        for provider in providers {
            provider
                .validate_manifest()
                .expect("every runtime provider must bind to a valid manifest");
        }
    }

    /// Every registered provider is a real CLI with a binary to launch.
    /// Containment is the sandbox's job, not the deny list's — a provider with
    /// no deny list is merely less efficient, since the read-only clone refuses
    /// its writes anyway.
    #[test]
    fn every_registered_provider_is_a_launchable_cli() {
        for provider in [
            VendorProvider::ClaudeCode,
            VendorProvider::Codex,
            VendorProvider::Gemini,
            VendorProvider::OpenCode,
        ] {
            assert!(
                provider.is_enabled(),
                "{provider} is registered but disabled"
            );
            assert!(
                provider.binary_env_var().is_some(),
                "{provider} names no binary"
            );
        }
    }

    /// Codex is enabled on the real requirement — MCP as a tool source. Its
    /// lack of a tool-level disable is not a containment gap, because the lane
    /// makes the clone read-only to the CLI regardless.
    ///
    /// (That it must also run with its own nested sandbox switched off is the
    /// Codex adapter's concern in `services/vendor-cli-shim`, which owns the
    /// config it writes; duplicating the fact here would invite drift.)
    #[test]
    fn codex_is_enabled_without_a_tool_level_disable() {
        assert!(VendorProvider::Codex.is_enabled());
        assert!(VendorProvider::Codex.disallowed_native_tools().is_empty());
        assert!(VendorProvider::Codex.binary_env_var().is_some());
    }

    #[test]
    fn executor_mcp_read_root_includes_package_dependencies_without_widening_to_repo() {
        let root = std::env::temp_dir().join(format!("hsm-executor-root-test-{}", Uuid::new_v4()));
        let package = root.join("executor");
        let dist = package.join("dist");
        std::fs::create_dir_all(&dist).expect("create executor fixture");
        std::fs::write(package.join("package.json"), "{}\n").expect("write package manifest");
        let script = dist.join("mcp-server.js");
        std::fs::write(&script, "// fixture\n").expect("write MCP fixture");

        assert_eq!(
            executor_mcp_script_root(&script).expect("resolve package root"),
            package
        );
        std::fs::remove_dir_all(&root).expect("remove executor fixture");
    }

    /// Gemini's docs use two naming schemes for the same tools. Both must be
    /// present: a missed scheme leaves a native mutator live, and an unmatched
    /// extra entry is merely inert.
    #[test]
    fn gemini_denies_both_documented_tool_naming_schemes() {
        let denied = VendorProvider::Gemini.disallowed_native_tools();
        for function_name in ["write_file", "replace", "run_shell_command"] {
            assert!(denied.contains(&function_name), "missing {function_name}");
        }
        for class_name in ["WriteFileTool", "EditTool", "ShellTool"] {
            assert!(denied.contains(&class_name), "missing {class_name}");
        }
    }

    /// The injected credential name must not be one an operator could smuggle
    /// in through the worker env allowlist.
    #[test]
    fn injected_credential_names_are_credential_shaped() {
        for provider in [
            VendorProvider::ClaudeCode,
            VendorProvider::Codex,
            VendorProvider::Gemini,
            VendorProvider::OpenCode,
        ] {
            let name = provider.api_key_env_var();
            assert!(
                name.contains("KEY"),
                "{name} should be refused by the generic env allowlist"
            );
        }
    }

    #[cfg(unix)]
    fn subscription_auth_fixture(root: &Path, access_token: Option<&str>) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let source = root.join("auth.json");
        let document = match access_token {
            Some(token) => format!(r#"{{"tokens":{{"access_token":"{token}"}}}}"#),
            None => r#"{"tokens":{}}"#.to_string(),
        };
        std::fs::write(&source, document).expect("write auth fixture");
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600))
            .expect("secure auth fixture");
        source
    }

    #[cfg(unix)]
    #[test]
    fn codex_subscription_auth_stages_a_private_regular_file() {
        let root = std::env::temp_dir().join(format!("hsm-codex-auth-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create auth test root");
        let source = subscription_auth_fixture(&root, Some("subscription-token"));
        let destination = root.join("run-home").join(".codex").join("auth.json");

        stage_codex_subscription_auth_file(&source, &destination).expect("stage auth file");

        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::symlink_metadata(&destination).expect("staged auth metadata");
        assert!(metadata.file_type().is_file());
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o600);
        assert_eq!(
            std::fs::read_to_string(&destination).expect("read staged auth"),
            std::fs::read_to_string(&source).expect("read source auth")
        );
        std::fs::remove_dir_all(&root).expect("remove auth test root");
    }

    #[cfg(unix)]
    #[test]
    fn codex_subscription_auth_refuses_existing_destination_without_overwrite() {
        let root = std::env::temp_dir().join(format!("hsm-codex-auth-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create auth test root");
        let source = subscription_auth_fixture(&root, Some("subscription-token"));
        let destination = root.join("run-home").join(".codex").join("auth.json");
        std::fs::create_dir_all(destination.parent().expect("destination parent"))
            .expect("create destination parent");
        std::fs::write(&destination, "existing").expect("write existing destination");

        let error = stage_codex_subscription_auth_file(&source, &destination)
            .expect_err("staging must be create-new");

        assert!(error.contains("could not be created"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&destination).expect("read existing destination"),
            "existing"
        );
        std::fs::remove_dir_all(&root).expect("remove auth test root");
    }

    #[cfg(unix)]
    #[test]
    fn codex_subscription_auth_refuses_symlink_source() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("hsm-codex-auth-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create auth test root");
        let target = subscription_auth_fixture(&root, Some("subscription-token"));
        let source = root.join("auth-link.json");
        symlink(&target, &source).expect("create auth symlink");

        let error = stage_codex_subscription_auth_file(
            &source,
            &root.join("run-home").join(".codex").join("auth.json"),
        )
        .expect_err("symlink auth source must be refused");

        assert!(
            error.contains("unavailable or could not be read"),
            "{error}"
        );
        assert!(!root.join("run-home/.codex/auth.json").exists());
        std::fs::remove_dir_all(&root).expect("remove auth test root");
    }

    #[cfg(unix)]
    #[test]
    fn codex_subscription_auth_refuses_missing_subscription_token() {
        let root = std::env::temp_dir().join(format!("hsm-codex-auth-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create auth test root");
        let source = subscription_auth_fixture(&root, None);

        let error = stage_codex_subscription_auth_file(
            &source,
            &root.join("run-home").join(".codex").join("auth.json"),
        )
        .expect_err("auth without a token must be refused");

        assert!(error.contains("no usable subscription token"), "{error}");
        std::fs::remove_dir_all(&root).expect("remove auth test root");
    }
}
