//! Company OS's device-plane contracts.
//!
//! This crate intentionally has no HTTP client.  The local product remains
//! useful while offline; a control-plane client can be layered on top of these
//! policy, adapter, and telemetry boundaries without gaining access to session
//! contents.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

mod daemon_runtime;
mod doctor;
#[cfg_attr(unix, expect(unsafe_code, reason = "signals to managed harness process groups via libc"))]
mod harness_runtime;
mod migration;
#[cfg(unix)]
#[expect(unsafe_code, reason = "pseudo-terminal allocation and child setup via libc")]
mod pty;
#[cfg_attr(
    target_os = "macos",
    expect(unsafe_code, reason = "launchd domain uid via libc")
)]
mod service;
#[cfg_attr(unix, expect(unsafe_code, reason = "raw terminal mode, poll, and read via libc"))]
mod terminal;

pub use daemon_runtime::{call_daemon, probe_daemon, run_daemon, DaemonHealth, DaemonState};
pub use doctor::{run_doctor, DoctorCheck, DoctorReport, DoctorSeverity};
pub use harness_runtime::{HarnessEvent, HarnessSession};
pub use migration::{
    run_migration_command, session_migrate_binary, session_migrate_version,
    validate_migration_policy, PINNED_SESSION_MIGRATE_VERSION,
};
pub use service::{control_daemon, DaemonAction};
pub use terminal::{attach_harness_terminal, run_harness_terminal};

pub const POLICY_SCHEMA: &str = "companyos.device-policy.v1";
pub const TELEMETRY_SCHEMA: &str = "companyos.telemetry.v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePaths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub logs: PathBuf,
}

impl DevicePaths {
    /// Returns the documented OS-specific paths. `COMPANYOS_HOME` is a
    /// deliberately test/development-only override; it never changes the
    /// persisted product defaults.
    pub fn from_environment() -> Self {
        if let Some(root) = env::var_os("COMPANYOS_HOME") {
            let root = PathBuf::from(root);
            return Self {
                config: root.join("config"),
                data: root.join("data"),
                logs: root.join("logs"),
            };
        }
        Self::for_platform(env::consts::OS, home_dir(), env::var_os("APPDATA"))
    }

    pub fn for_platform(os: &str, home: PathBuf, appdata: Option<OsString>) -> Self {
        match os {
            "macos" => {
                let root = home.join("Library/Application Support/Company OS");
                Self {
                    config: root.join("config"),
                    data: root.join("data"),
                    logs: root.join("logs"),
                }
            }
            "windows" => {
                let root = appdata
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData/Roaming"))
                    .join("CompanyOS");
                Self {
                    config: root.join("config"),
                    data: root.join("data"),
                    logs: root.join("logs"),
                }
            }
            _ => {
                let config = env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"))
                    .join("companyos");
                let data = env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".local/share"))
                    .join("companyos");
                Self {
                    logs: data.join("logs"),
                    config,
                    data,
                }
            }
        }
    }

    pub fn policy_path(&self) -> PathBuf {
        self.config.join("policy.yaml")
    }

    pub fn update_channel_path(&self) -> PathBuf {
        self.config.join("update-channel")
    }

    pub fn daemon_state_path(&self) -> PathBuf {
        self.data.join("daemon-state.json")
    }

    pub fn daemon_socket_path(&self) -> PathBuf {
        self.data.join("companyos-daemon.sock")
    }

    pub fn device_identity_path(&self) -> PathBuf {
        self.data.join("device-identity.json")
    }

    pub fn log_path(&self) -> PathBuf {
        self.logs.join("companyos.log")
    }

    pub fn ensure_private(&self) -> io::Result<()> {
        for path in [&self.config, &self.data, &self.logs] {
            fs::create_dir_all(path)?;
            restrict_directory(path)?;
        }
        Ok(())
    }
}

/// Endpoint identity is local to the fleet plane.  It is deliberately not a
/// Company OS user, task, or agent identity and therefore conveys no
/// operating-ledger authority.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub device_id: String,
    pub hostname: String,
}

/// Returns the endpoint identity, allocating it once in the durable device
/// data directory. Normal updates and non-purging uninstalls preserve it.
pub fn read_or_create_device_identity(paths: &DevicePaths) -> Result<DeviceIdentity, String> {
    paths
        .ensure_private()
        .map_err(|error| format!("prepare device identity directory: {error}"))?;
    let path = paths.device_identity_path();
    match fs::read_to_string(&path) {
        Ok(contents) => {
            let mut identity: DeviceIdentity = serde_json::from_str(&contents)
                .map_err(|error| format!("parse device identity: {error}"))?;
            // Earlier builds could only read the hostname from the environment
            // and recorded the placeholder; repair it in place, keeping the id.
            if identity.hostname == UNKNOWN_HOST {
                let resolved = device_hostname();
                if resolved != UNKNOWN_HOST {
                    identity.hostname = resolved;
                    let _ = fs::write(
                        &path,
                        serde_json::to_vec_pretty(&identity).unwrap_or_default(),
                    );
                }
            }
            Ok(identity)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let identity = DeviceIdentity {
                device_id: Uuid::new_v4().to_string(),
                hostname: device_hostname(),
            };
            fs::write(
                &path,
                serde_json::to_vec_pretty(&identity)
                    .map_err(|error| format!("serialize device identity: {error}"))?,
            )
            .map_err(|error| format!("write device identity: {error}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                    .map_err(|error| format!("protect device identity: {error}"))?;
            }
            Ok(identity)
        }
        Err(error) => Err(format!("read device identity: {error}")),
    }
}

const UNKNOWN_HOST: &str = "unknown-host";

/// The kernel's hostname where the platform exposes it; macOS and most Linux
/// shells do not export `HOSTNAME`, which is why the environment is only a
/// fallback.
#[cfg_attr(unix, expect(unsafe_code, reason = "gethostname via libc"))]
fn device_hostname() -> String {
    #[cfg(unix)]
    {
        let mut buffer = [0u8; 256];
        // SAFETY: `buffer` is valid for writes of its full length.
        let rc = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
        if rc == 0 {
            let end = buffer
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(buffer.len());
            if let Ok(name) = std::str::from_utf8(&buffer[..end]) {
                let name = name.trim();
                if !name.is_empty() {
                    return name.to_owned();
                }
            }
        }
    }
    env::var("COMPUTERNAME")
        .or_else(|_| env::var("HOSTNAME"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| UNKNOWN_HOST.into())
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(unix)]
fn restrict_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn restrict_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TelemetryLevel {
    #[default]
    Off,
    Minimal,
    Standard,
    Diagnostics,
}

impl TelemetryLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            TelemetryLevel::Off => "off",
            TelemetryLevel::Minimal => "minimal",
            TelemetryLevel::Standard => "standard",
            TelemetryLevel::Diagnostics => "diagnostics",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SyncMode {
    #[default]
    Local,
    Optional,
    Required,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteDiagnostics {
    #[default]
    Prompt,
    Allow,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetryPolicy {
    pub level: TelemetryLevel,
    pub sink: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatePolicy {
    pub channel: String,
    pub required_version_min: Option<String>,
}

impl Default for UpdatePolicy {
    fn default() -> Self {
        Self {
            channel: "stable".into(),
            required_version_min: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspacePolicy {
    pub root_allowlist: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct DevicePolicy {
    pub schema: String,
    pub allowed_harnesses: Vec<String>,
    /// Overrides `allowed_harnesses`; lets an organization subtract from the
    /// built-in default allow-list without restating it.
    pub denied_harnesses: Vec<String>,
    pub allowed_model_providers: Vec<String>,
    pub require_company_gateway: bool,
    /// The company model gateway every harness must use when
    /// `require_company_gateway` is set. The daemon sets the harness's base
    /// URL to this value and strips vendor keys from the child, so neither a
    /// shell variable nor a keychain entry can route around it.
    pub company_gateway_url: Option<String>,
    pub telemetry: TelemetryPolicy,
    pub update: UpdatePolicy,
    pub sync: SyncMode,
    pub workspace: WorkspacePolicy,
    pub data_residency: Option<String>,
    pub crash_reports: bool,
    pub remote_diagnostics: RemoteDiagnostics,
}

impl Default for DevicePolicy {
    fn default() -> Self {
        let mut allowed_harnesses: Vec<String> = built_in_adapters()
            .iter()
            .map(|adapter| adapter.id.into())
            .collect();
        for format in migration::NATIVE_SESSION_FORMATS {
            if !allowed_harnesses.iter().any(|allowed| allowed == format) {
                allowed_harnesses.push((*format).into());
            }
        }
        Self {
            schema: POLICY_SCHEMA.into(),
            allowed_harnesses,
            denied_harnesses: Vec::new(),
            allowed_model_providers: Vec::new(),
            require_company_gateway: false,
            company_gateway_url: None,
            telemetry: TelemetryPolicy::default(),
            update: UpdatePolicy::default(),
            sync: SyncMode::Local,
            workspace: WorkspacePolicy::default(),
            data_residency: None,
            crash_reports: false,
            remote_diagnostics: RemoteDiagnostics::Prompt,
        }
    }
}

impl DevicePolicy {
    pub fn parse_yaml(input: &str) -> Result<Self, String> {
        let policy: Self = serde_yaml::from_str(input).map_err(|error| error.to_string())?;
        policy.validate()?;
        Ok(policy)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != POLICY_SCHEMA {
            return Err(format!("expected policy schema {POLICY_SCHEMA}"));
        }
        if !matches!(
            self.update.channel.as_str(),
            "stable" | "beta" | "org-pinned"
        ) {
            return Err("update.channel must be stable, beta, or org-pinned".into());
        }
        if self.telemetry.level != TelemetryLevel::Off && self.telemetry.sink.is_none() {
            return Err("telemetry.sink is required when telemetry.level is not off".into());
        }
        match (
            &self.require_company_gateway,
            self.company_gateway_url.as_deref(),
        ) {
            (true, None) => {
                return Err(
                    "company_gateway_url is required when require_company_gateway is true".into(),
                );
            }
            (_, Some(url)) if !(url.starts_with("https://") || url.starts_with("http://")) => {
                return Err("company_gateway_url must be an http(s) URL".into());
            }
            _ => {}
        }
        for adapter in &self.allowed_harnesses {
            if adapter.trim().is_empty() {
                return Err("allowed_harnesses cannot contain an empty adapter id".into());
            }
        }
        for adapter in &self.denied_harnesses {
            if adapter.trim().is_empty() {
                return Err("denied_harnesses cannot contain an empty adapter id".into());
            }
        }
        Ok(())
    }

    /// Fields this build accepts and validates but does not act on. Printed by
    /// `companyos policy validate` so an administrator is never told a knob is
    /// live when it is inert. Enforced today: `allowed_harnesses`,
    /// `denied_harnesses`, `workspace.root_allowlist`,
    /// `allowed_model_providers` and `require_company_gateway` (at launch),
    /// `update.channel` and `update.required_version_min` (by `doctor`), and
    /// `telemetry.level` (nothing exports at any level in this build).
    pub fn unenforced_fields() -> &'static [&'static str] {
        &[
            "sync",
            "data_residency",
            "crash_reports",
            "remote_diagnostics",
            "telemetry.sink",
        ]
    }

    /// A harness runs only when the allow-list names it and the deny-list
    /// does not; deny wins so an organization policy can subtract from the
    /// default allow-list.
    pub fn allows_harness(&self, id: &str) -> bool {
        !self.denied_harnesses.iter().any(|denied| denied == id)
            && self.allowed_harnesses.iter().any(|allowed| allowed == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HarnessAdapter {
    pub id: &'static str,
    pub display_name: &'static str,
    pub binary: Option<&'static str>,
    pub install_command: Option<&'static str>,
    pub attach_protocol: &'static str,
}

pub fn built_in_adapters() -> &'static [HarnessAdapter] {
    &[
        HarnessAdapter {
            id: "claude-code",
            display_name: "Claude Code",
            binary: Some("claude"),
            install_command: Some("npm install -g @anthropic-ai/claude-code"),
            attach_protocol: "pty",
        },
        HarnessAdapter {
            id: "codex",
            display_name: "Codex",
            binary: Some("codex"),
            install_command: Some("npm install -g @openai/codex"),
            attach_protocol: "pty",
        },
        HarnessAdapter {
            id: "cursor",
            display_name: "Cursor",
            binary: Some("cursor"),
            install_command: None,
            attach_protocol: "pty",
        },
        HarnessAdapter {
            id: "devin",
            display_name: "Devin",
            binary: None,
            install_command: None,
            attach_protocol: "http",
        },
        HarnessAdapter {
            id: "grok",
            display_name: "Grok",
            binary: None,
            install_command: None,
            attach_protocol: "http",
        },
        HarnessAdapter {
            id: "hermes",
            display_name: "Hermes",
            binary: Some("hermes"),
            install_command: None,
            attach_protocol: "pty",
        },
        HarnessAdapter {
            id: "pi",
            display_name: "Pi",
            binary: Some("pi"),
            install_command: None,
            attach_protocol: "pty",
        },
        // This is an external-vendor adapter identifier, never a Company OS
        // product name, bundle id, file path, or protocol.
        HarnessAdapter {
            id: "zeron",
            display_name: "External Zeron adapter",
            binary: Some("zeron"),
            install_command: None,
            attach_protocol: "pty",
        },
        HarnessAdapter {
            id: "generic-openai-compatible",
            display_name: "OpenAI-compatible endpoint",
            binary: None,
            install_command: None,
            attach_protocol: "http",
        },
        HarnessAdapter {
            id: "generic-cli-mcp",
            display_name: "CLI / MCP",
            binary: None,
            install_command: None,
            attach_protocol: "stdio-jsonrpc",
        },
        HarnessAdapter {
            id: "custom-http-harness",
            display_name: "Custom HTTP harness",
            binary: None,
            install_command: None,
            attach_protocol: "http",
        },
    ]
}

pub fn executable_on_path(binary: &str, path: Option<&std::ffi::OsStr>) -> bool {
    let Some(path) = path else { return false };
    env::split_paths(path).any(|directory| {
        let candidate = directory.join(binary);
        candidate.is_file() || cfg!(windows) && directory.join(format!("{binary}.exe")).is_file()
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TelemetryEvent {
    pub schema: String,
    pub event: String,
    pub occurred_at: String,
    #[serde(default)]
    pub attributes: Map<String, Value>,
}

const STANDARD_EVENTS: &[&str] = &[
    "install",
    "update",
    "enroll",
    "policy_apply",
    "daemon_heartbeat",
    "ui_performance",
    "harness_attach_success",
    "harness_attach_fail",
    "crash",
    "feature_used",
];
const FORBIDDEN_ATTRIBUTE_TERMS: &[&str] = &[
    "source",
    "file_body",
    "file_contents",
    "diff",
    "prompt",
    "completion",
    "tool_argument",
    "authorization",
    "cookie",
    "token",
    "secret",
    "password",
    "ssh_key",
    "keystroke",
    "screenshot",
    "microphone",
    "webcam",
];

/// The only event names the validator accepts; `companyos telemetry explain`
/// prints this list so the CLI and the validator cannot drift apart.
pub fn approved_telemetry_events() -> &'static [&'static str] {
    STANDARD_EVENTS
}

/// Attribute-name fragments the validator refuses outright.
pub fn rejected_telemetry_terms() -> &'static [&'static str] {
    FORBIDDEN_ATTRIBUTE_TERMS
}

/// Rejects, rather than merely masking, events that look like they contain
/// private work. A caller must send a newly constructed safe event.
pub fn validate_telemetry_event(
    event: &TelemetryEvent,
    level: &TelemetryLevel,
) -> Result<(), String> {
    if *level == TelemetryLevel::Off {
        return Err("telemetry export is disabled by policy".into());
    }
    if event.schema != TELEMETRY_SCHEMA {
        return Err(format!("expected telemetry schema {TELEMETRY_SCHEMA}"));
    }
    if !STANDARD_EVENTS.contains(&event.event.as_str()) {
        return Err("event is not in the approved telemetry vocabulary".into());
    }
    let allowed = allowed_telemetry_attributes(&event.event);
    for (key, value) in &event.attributes {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "telemetry attribute `{key}` is not approved for {}",
                event.event
            ));
        }
        validate_telemetry_value(key, value)?;
    }
    reject_private_attributes(&event.attributes)
}

fn allowed_telemetry_attributes(event: &str) -> &'static [&'static str] {
    match event {
        "install" | "update" => &["version", "os", "arch", "channel", "outcome"],
        "enroll" => &["outcome", "error_class"],
        "policy_apply" => &["policy_revision", "outcome", "error_class"],
        "daemon_heartbeat" => &[
            "uptime_seconds",
            "cpu_percent_bucket",
            "memory_mb_bucket",
            "session_count",
            "harness_ids",
        ],
        "ui_performance" => &["cold_start_ms", "hitch_count"],
        "harness_attach_success" => &["harness_id", "attach_ms"],
        "harness_attach_fail" => &["harness_id", "error_class"],
        "crash" => &["component", "error_class", "stack_fingerprint"],
        "feature_used" => &["feature"],
        _ => &[],
    }
}

fn validate_telemetry_value(key: &str, value: &Value) -> Result<(), String> {
    match value {
        Value::String(value) if value.len() <= 128 => Ok(()),
        Value::Number(_) | Value::Bool(_) => Ok(()),
        Value::Array(values) if key == "harness_ids" && values.len() <= 32 => {
            if values
                .iter()
                .all(|value| matches!(value, Value::String(id) if id.len() <= 64))
            {
                Ok(())
            } else {
                Err("harness_ids must be a short list of adapter identifiers".into())
            }
        }
        _ => Err(format!(
            "telemetry attribute `{key}` has an unsafe value shape"
        )),
    }
}

fn reject_private_attributes(attributes: &Map<String, Value>) -> Result<(), String> {
    for (key, value) in attributes {
        let key = key.to_ascii_lowercase();
        if FORBIDDEN_ATTRIBUTE_TERMS
            .iter()
            .any(|term| key.contains(term))
        {
            return Err(format!("telemetry attribute `{key}` is prohibited"));
        }
        reject_private_value(value)?;
    }
    Ok(())
}

fn reject_private_value(value: &Value) -> Result<(), String> {
    match value {
        Value::Object(child) => reject_private_attributes(child),
        Value::Array(items) => items.iter().try_for_each(reject_private_value),
        _ => Ok(()),
    }
}

pub fn read_policy(paths: &DevicePaths) -> Result<DevicePolicy, String> {
    match fs::read_to_string(paths.policy_path()) {
        Ok(contents) => DevicePolicy::parse_yaml(&contents),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(DevicePolicy::default()),
        Err(error) => Err(format!("could not read local policy: {error}")),
    }
}

pub fn write_default_policy(paths: &DevicePaths) -> io::Result<bool> {
    paths.ensure_private()?;
    let policy_path = paths.policy_path();
    if policy_path.exists() {
        return Ok(false);
    }
    let policy = serde_yaml::to_string(&DevicePolicy::default())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(&policy_path, policy)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&policy_path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_mode_is_local_and_telemetry_off() {
        let policy = DevicePolicy::default();
        assert_eq!(policy.telemetry.level, TelemetryLevel::Off);
        assert_eq!(policy.sync, SyncMode::Local);
    }

    #[test]
    fn managed_telemetry_requires_a_visible_sink() {
        let policy = DevicePolicy {
            telemetry: TelemetryPolicy {
                level: TelemetryLevel::Standard,
                sink: None,
            },
            ..DevicePolicy::default()
        };
        assert!(policy.validate().unwrap_err().contains("telemetry.sink"));
    }

    #[test]
    fn requiring_the_gateway_needs_a_gateway_url() {
        let policy = DevicePolicy {
            require_company_gateway: true,
            ..DevicePolicy::default()
        };
        assert!(policy
            .validate()
            .unwrap_err()
            .contains("company_gateway_url"));
        let policy = DevicePolicy {
            require_company_gateway: true,
            company_gateway_url: Some("ftp://gateway".into()),
            ..DevicePolicy::default()
        };
        assert!(policy.validate().unwrap_err().contains("http(s)"));
        let policy = DevicePolicy {
            require_company_gateway: true,
            company_gateway_url: Some("https://gateway.example.invalid/v1".into()),
            ..DevicePolicy::default()
        };
        assert!(policy.validate().is_ok());
    }

    #[test]
    fn policy_rejects_unknown_fields() {
        let input = "schema: companyos.device-policy.v1\nunknown: value\n";
        assert!(DevicePolicy::parse_yaml(input).is_err());
    }

    #[test]
    fn denied_harness_is_refused_even_when_the_allow_list_names_it() {
        let policy = DevicePolicy {
            denied_harnesses: vec!["devin".into()],
            ..DevicePolicy::default()
        };
        assert!(
            policy.allowed_harnesses.iter().any(|id| id == "devin"),
            "the default allow-list names devin, so only the deny-list can refuse it"
        );
        assert!(
            !policy.allows_harness("devin"),
            "deny-list must override the allow-list"
        );
        assert!(
            policy.allows_harness("claude-code"),
            "unrelated harnesses stay allowed"
        );
    }

    #[test]
    fn policy_parses_a_deny_list_and_rejects_an_empty_denied_id() {
        let policy = DevicePolicy::parse_yaml(
            "schema: companyos.device-policy.v1\ndenied_harnesses: [grok]\n",
        )
        .expect("a policy that only subtracts from the default allow-list parses");
        assert!(!policy.allows_harness("grok"));
        assert!(policy.allows_harness("codex"));
        let error = DevicePolicy::parse_yaml(
            "schema: companyos.device-policy.v1\ndenied_harnesses: [\" \"]\n",
        )
        .unwrap_err();
        assert!(error.contains("denied_harnesses"), "got: {error}");
    }

    #[test]
    fn telemetry_rejects_source_and_prompt_attributes() {
        let mut attributes = Map::new();
        attributes.insert("prompt_text".into(), Value::String("do not export".into()));
        let event = TelemetryEvent {
            schema: TELEMETRY_SCHEMA.into(),
            event: "feature_used".into(),
            occurred_at: "2026-01-01T00:00:00Z".into(),
            attributes,
        };
        assert!(validate_telemetry_event(&event, &TelemetryLevel::Minimal).is_err());
    }

    #[test]
    fn telemetry_rejects_unrecognized_attributes_even_when_the_name_is_benign() {
        let mut attributes = Map::new();
        attributes.insert(
            "notes".into(),
            Value::String("could contain work content".into()),
        );
        let event = TelemetryEvent {
            schema: TELEMETRY_SCHEMA.into(),
            event: "feature_used".into(),
            occurred_at: "2026-01-01T00:00:00Z".into(),
            attributes,
        };
        assert!(validate_telemetry_event(&event, &TelemetryLevel::Standard)
            .unwrap_err()
            .contains("not approved"));
    }

    #[test]
    fn macos_paths_match_the_product_contract() {
        let paths = DevicePaths::for_platform("macos", PathBuf::from("/Users/alex"), None);
        assert_eq!(
            paths.config,
            PathBuf::from("/Users/alex/Library/Application Support/Company OS/config")
        );
        assert_eq!(
            paths.log_path(),
            PathBuf::from("/Users/alex/Library/Application Support/Company OS/logs/companyos.log")
        );
    }
}
