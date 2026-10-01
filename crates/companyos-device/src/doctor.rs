use crate::{
    built_in_adapters, control_daemon, executable_on_path, read_policy, session_migrate_binary,
    session_migrate_version, write_default_policy, DaemonAction, DevicePaths,
};
use serde::Serialize;
use std::{env, fs, process::Command};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DoctorSeverity {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DoctorCheck {
    pub id: String,
    pub severity: DoctorSeverity,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DoctorReport {
    pub healthy: bool,
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    fn finish(checks: Vec<DoctorCheck>) -> Self {
        let healthy = checks
            .iter()
            .all(|check| check.severity != DoctorSeverity::Error);
        Self { healthy, checks }
    }
}

pub fn run_doctor(paths: &DevicePaths, fix: bool, version: &str) -> DoctorReport {
    let mut checks = Vec::new();
    if fix {
        match paths
            .ensure_private()
            .and_then(|_| write_default_policy(paths).map(|_| ()))
        {
            Ok(()) => {}
            Err(error) => {
                checks.push(error_check(
                    "local-paths",
                    format!("repair failed: {error}"),
                ));
                return DoctorReport::finish(checks);
            }
        }
    }

    for (id, path) in [
        ("config", &paths.config),
        ("data", &paths.data),
        ("logs", &paths.logs),
    ] {
        if path.is_dir() {
            checks.push(ok_check(id, path.display().to_string()));
        } else {
            checks.push(error_check(id, format!("missing: {}", path.display())));
        }
    }

    let policy = match read_policy(paths) {
        Ok(policy) => {
            checks.push(ok_check(
                "policy",
                paths.policy_path().display().to_string(),
            ));
            policy
        }
        Err(error) => {
            checks.push(error_check("policy", error));
            return DoctorReport::finish(checks);
        }
    };

    if let Some(minimum) = &policy.update.required_version_min {
        match (parse_version(version), parse_version(minimum)) {
            (Some(have), Some(need)) if have < need => checks.push(error_check(
                "version",
                format!(
                    "build {version} is below policy required_version_min {minimum}; rerun the signed installer"
                ),
            )),
            (Some(_), Some(_)) => checks.push(ok_check(
                "version",
                format!("{version} satisfies required_version_min {minimum}"),
            )),
            _ => checks.push(warn_check(
                "version",
                format!("could not compare build {version} with required_version_min {minimum}"),
            )),
        }
    }

    if fix && !paths.update_channel_path().is_file() {
        if let Err(error) = fs::write(
            paths.update_channel_path(),
            format!("{}\n", policy.update.channel),
        ) {
            checks.push(error_check(
                "update-channel",
                format!("could not write channel: {error}"),
            ));
        }
    }
    match fs::read_to_string(paths.update_channel_path()) {
        Ok(channel) if channel.trim() == policy.update.channel => {
            checks.push(ok_check("update-channel", policy.update.channel.clone()))
        }
        Ok(channel) => checks.push(error_check(
            "update-channel",
            format!(
                "{} does not match policy {}",
                channel.trim(),
                policy.update.channel
            ),
        )),
        Err(error) => checks.push(error_check("update-channel", format!("missing: {error}"))),
    }

    if fix {
        if let Err(error) = control_daemon(paths, DaemonAction::Start) {
            checks.push(error_check("daemon", error));
        }
    }
    match control_daemon(paths, DaemonAction::Status) {
        Ok(status) if status.healthy => checks.push(ok_check(
            "daemon",
            format!("healthy pid={}", status.pid.unwrap_or_default()),
        )),
        Ok(_) => checks.push(error_check("daemon", "not running")),
        Err(error) => checks.push(error_check("daemon", error)),
    }

    if let Some(keychain) = keychain_binary() {
        if executable_on_path(keychain, env::var_os("PATH").as_deref()) {
            checks.push(ok_check("keychain", format!("{keychain} available")));
        } else {
            checks.push(warn_check(
                "keychain",
                format!("{keychain} not available; local sessions remain usable"),
            ));
        }
    }

    match (session_migrate_binary(), session_migrate_version()) {
        (None, _) => checks.push(warn_check(
            "session-migrate",
            "not installed; run `companyos migrate install` to add the local migration engine",
        )),
        (Some(binary), None) => checks.push(warn_check(
            "session-migrate",
            format!("{binary} was found, but its --version probe failed"),
        )),
        (Some(binary), Some(version))
            if version != crate::PINNED_SESSION_MIGRATE_VERSION =>
        {
            checks.push(warn_check(
                "session-migrate",
                format!(
                    "{binary} reports {version}; Company OS requires {}; run `companyos migrate upgrade`",
                    crate::PINNED_SESSION_MIGRATE_VERSION
                ),
            ))
        }
        (Some(binary), Some(version)) if cfg!(target_os = "macos") => {
            checks.push(warn_check(
                "session-migrate",
                format!(
                    "{binary} {version} available; macOS permits best-effort Claude Code and Codex routes only, and upstream certifies Linux only"
                ),
            ))
        }
        (Some(binary), Some(version)) if !cfg!(target_os = "linux") => {
            checks.push(warn_check(
                "session-migrate",
                format!(
                    "{binary} {version} found, but Company OS migration is disabled on this platform"
                ),
            ))
        }
        (Some(binary), Some(version)) => checks.push(ok_check(
            "session-migrate",
            format!("{binary} {version} available for local native-session migration"),
        )),
    }

    let path = env::var_os("PATH");
    for adapter in built_in_adapters()
        .iter()
        .filter(|adapter| policy.allows_harness(adapter.id))
    {
        let Some(binary) = adapter.binary else {
            checks.push(warn_check(
                format!("harness-{}", adapter.id),
                "remote or custom adapter requires configuration",
            ));
            continue;
        };
        let mut found = executable_on_path(binary, path.as_deref());
        if !found && fix && adapter.install_command.is_some() {
            match install_harness(adapter.id) {
                Ok(()) => found = executable_on_path(binary, env::var_os("PATH").as_deref()),
                Err(error) => checks.push(error_check(format!("harness-{}", adapter.id), error)),
            }
        }
        if found {
            checks.push(ok_check(format!("harness-{}", adapter.id), "available"));
        } else if adapter.install_command.is_some() {
            checks.push(error_check(
                format!("harness-{}", adapter.id),
                format!(
                    "missing; install: {}",
                    adapter.install_command.unwrap_or_default()
                ),
            ));
        } else {
            checks.push(warn_check(
                format!("harness-{}", adapter.id),
                "not installed",
            ));
        }
    }
    DoctorReport::finish(checks)
}

/// `MAJOR.MINOR.PATCH` with an optional leading `v`; anything after the
/// patch digits (a pre-release tag) is ignored for ordering.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches('v').split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts
        .next()
        .unwrap_or("0")
        .split(|ch: char| !ch.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

fn install_harness(id: &str) -> Result<(), String> {
    let package = match id {
        "claude-code" => "@anthropic-ai/claude-code",
        "codex" => "@openai/codex",
        _ => return Err(format!("automatic install is not supported for {id}")),
    };
    let output = Command::new("npm")
        .args(["install", "-g", package])
        .output()
        .map_err(|error| format!("could not run npm install for {id}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "npm install for {id} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn keychain_binary() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("security")
    } else if cfg!(target_os = "linux") {
        Some("secret-tool")
    } else if cfg!(target_os = "windows") {
        Some("cmdkey")
    } else {
        None
    }
}

fn ok_check(id: impl Into<String>, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck {
        id: id.into(),
        severity: DoctorSeverity::Ok,
        detail: detail.into(),
    }
}
fn warn_check(id: impl Into<String>, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck {
        id: id.into(),
        severity: DoctorSeverity::Warn,
        detail: detail.into(),
    }
}
fn error_check(id: impl Into<String>, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck {
        id: id.into(),
        severity: DoctorSeverity::Error,
        detail: detail.into(),
    }
}
