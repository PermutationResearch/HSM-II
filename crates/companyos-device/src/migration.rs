//! Local bridge to the upstream native coding-session migration engine.
//!
//! The engine reads and writes harness-owned stores directly. Company OS only
//! launches its CLI with inherited stdio; transcript data never enters device
//! daemon IPC, daemon logs, or the hosted control plane.

use crate::{executable_on_path, DevicePolicy};
use std::{
    env,
    process::{Command, ExitStatus},
};

const PACKAGE: &str = "session-migrate";
const INSTALL_SPEC: &str = "session-migrate==0.11.0";
pub const PINNED_SESSION_MIGRATE_VERSION: &str = "0.11.0";

/// Format names exposed by upstream session-migrate 0.11.0.
pub(crate) const NATIVE_SESSION_FORMATS: &[&str] = &[
    "antigravity",
    "claude",
    "codex",
    "copilot",
    "cursor",
    "devin",
    "grok",
    "hermes",
    "kilo",
    "kimi",
    "mastracode",
    "muse",
    "omp",
    "openhands",
    "opencode",
    "pi",
    "qwen",
    "vibe",
];

/// Company OS keeps macOS best-effort coverage to its two native endpoint
/// adapters until upstream publishes and validates macOS support.
pub(crate) const MACOS_SESSION_FORMATS: &[&str] = &["claude", "codex"];

/// Finds either documented upstream executable name on the current PATH.
pub fn session_migrate_binary() -> Option<&'static str> {
    let path = env::var_os("PATH");
    ["session-migrate", "smigrate"]
        .into_iter()
        .find(|binary| executable_on_path(binary, path.as_deref()))
}

/// Reads only the engine's version string; never inspects a session file.
pub fn session_migrate_version() -> Option<String> {
    let binary = session_migrate_binary()?;
    let output = Command::new(binary).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let version = output
        .trim()
        .strip_prefix("session-migrate ")
        .unwrap_or("")
        .to_owned();
    (!version.is_empty()).then_some(version)
}

/// Checks explicit source/target format selections against local device
/// policy. Transfer requires both ends to be named so a managed policy cannot
/// be sidestepped through source discovery or the upstream default target.
pub fn validate_migration_policy(policy: &DevicePolicy, args: &[String]) -> Result<(), String> {
    let Some(command_index) = find_command(args) else {
        return Ok(());
    };
    if !cfg!(target_os = "linux") && !cfg!(target_os = "macos") {
        return Err(
            "Company OS session migration is enabled on Linux and best-effort macOS only".into(),
        );
    }
    let command = args[command_index].as_str();
    let options = &args[command_index + 1..];
    let from = option_value(options, "--from");
    let to = option_value(options, "--to");
    let format = option_value(options, "--format");

    if cfg!(target_os = "macos") && matches!(command, "convert" | "import" | "transfer") {
        for adapter in [from, to, format].into_iter().flatten() {
            if !MACOS_SESSION_FORMATS.contains(&adapter) {
                return Err(format!(
                    "Company OS macOS migration is limited to Claude Code and Codex; `{adapter}` is not in the best-effort macOS format set"
                ));
            }
        }
    }

    if command == "transfer" && (from.is_none() || to.is_none()) {
        return Err(
            "Company OS requires explicit `--from` and `--to` formats for policy-checked transfers"
                .into(),
        );
    }
    if matches!(command, "convert" | "import") && to.is_none() {
        return Err(format!(
            "Company OS requires an explicit `--to` format for policy-checked {command} operations"
        ));
    }
    if matches!(command, "convert" | "import") && format.is_none() {
        return Err(format!(
            "Company OS requires an explicit source `--format` for policy-checked {command} operations"
        ));
    }

    for adapter in [from, to, format].into_iter().flatten() {
        if !NATIVE_SESSION_FORMATS.contains(&adapter) {
            return Err(format!(
                "`{adapter}` is not a session-migrate 0.11.0 format"
            ));
        }
        let policy_id = policy_id_for_format(adapter);
        let allowed = policy
            .allowed_harnesses
            .iter()
            .any(|id| id == adapter || id == policy_id);
        let denied = policy
            .denied_harnesses
            .iter()
            .any(|id| id == adapter || id == policy_id);
        if !allowed || denied {
            return Err(format!(
                "session migration format `{adapter}` is blocked by device policy; allow it in `allowed_harnesses` and remove any matching deny entry"
            ));
        }
    }
    Ok(())
}

fn find_command(args: &[String]) -> Option<usize> {
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--catalog" => index += 2,
            "inspect" | "convert" | "import" | "transfer" | "catalog" => return Some(index),
            _ => index += 1,
        }
    }
    None
}

fn option_value<'a>(args: &'a [String], option: &str) -> Option<&'a str> {
    for (index, argument) in args.iter().enumerate() {
        if argument == option {
            return args.get(index + 1).map(String::as_str);
        }
        if let Some(value) = argument.strip_prefix(&format!("{option}=")) {
            return Some(value);
        }
    }
    None
}

fn policy_id_for_format(format: &str) -> &str {
    match format {
        "claude" => "claude-code",
        "omp" => "pi",
        other => other,
    }
}

/// Runs an upstream migration command locally, or explicitly installs/upgrades
/// the engine when requested by the user.
pub fn run_migration_command(args: &[String]) -> Result<ExitStatus, String> {
    match args {
        [action] if action == "install" => run_package_manager(false),
        [action] if action == "upgrade" => run_package_manager(true),
        [action, ..] if action == "install" || action == "upgrade" => Err(format!(
            "`companyos migrate {action}` takes no additional arguments"
        )),
        _ => {
            let binary = session_migrate_binary().ok_or_else(|| {
                format!(
                    "{PACKAGE} is not installed; run `companyos migrate install` (requires uv or pipx and Python 3.11+)"
                )
            })?;
            let installed = session_migrate_version()
                .ok_or_else(|| format!("could not read `{binary} --version`"))?;
            if installed != PINNED_SESSION_MIGRATE_VERSION {
                return Err(format!(
                    "Company OS requires session-migrate {PINNED_SESSION_MIGRATE_VERSION}; installed engine reports `{installed}`. Run `companyos migrate upgrade` to restore the release pinned by this Company OS version"
                ));
            }
            Command::new(binary)
                .args(args)
                .status()
                .map_err(|error| format!("could not start {binary}: {error}"))
        }
    }
}

fn run_package_manager(upgrade: bool) -> Result<ExitStatus, String> {
    let path = env::var_os("PATH");
    let (program, args): (&str, &[&str]) = if executable_on_path("uv", path.as_deref()) {
        if upgrade {
            ("uv", &["tool", "install", "--force", INSTALL_SPEC])
        } else {
            ("uv", &["tool", "install", INSTALL_SPEC])
        }
    } else if executable_on_path("pipx", path.as_deref()) {
        if upgrade {
            ("pipx", &["install", "--force", INSTALL_SPEC])
        } else {
            ("pipx", &["install", INSTALL_SPEC])
        }
    } else {
        return Err(
            "installing session-migrate requires `uv` or `pipx`; install one, then rerun this command"
                .into(),
        );
    };
    Command::new(program)
        .args(args)
        .status()
        .map_err(|error| format!("could not start {program}: {error}"))
}
