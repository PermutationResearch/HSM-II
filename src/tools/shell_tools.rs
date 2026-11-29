//! Shell Operation Tools
//!
//! Bash execution, grep search, and file finding.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;
use tracing::debug;

use super::{object_schema, Tool, ToolOutput};
use crate::tools::security::sanitize_working_dir_input;
use crate::tools::subprocess_env::{apply_minimal_env_tokio, warn_host_bash_unsafe_once};

/// Maximum output size (100KB)
const MAX_OUTPUT_SIZE: usize = 100 * 1024;
/// Command timeout in seconds
const CMD_TIMEOUT_SECS: u64 = 30;
/// Maximum caller-configurable command timeout in seconds
const MAX_CMD_TIMEOUT_SECS: u64 = 600;
/// Maximum grep results
const MAX_GREP_RESULTS: usize = 100;
/// Maximum find results
const MAX_FIND_RESULTS: usize = 1000;

fn bash_command_timeout_seconds(raw: Option<&str>) -> u64 {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map(|seconds| seconds.clamp(1, MAX_CMD_TIMEOUT_SECS))
        .unwrap_or(CMD_TIMEOUT_SECS)
}

fn bash_command_timeout() -> Duration {
    Duration::from_secs(bash_command_timeout_seconds(
        std::env::var("HSM_BASH_TIMEOUT_SECONDS").ok().as_deref(),
    ))
}

// ============================================================================
// Bash Tool
// ============================================================================

pub struct BashTool;

impl BashTool {
    pub fn new() -> Self {
        Self
    }

    fn argv_allowlist() -> Option<HashSet<String>> {
        let raw = std::env::var("HSM_BASH_ARGV_ALLOWLIST").unwrap_or_default();
        let set: HashSet<String> = raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if set.is_empty() {
            None
        } else {
            Some(set)
        }
    }

    fn bash_argv_only_from_env() -> bool {
        std::env::var("HSM_BASH_ARGV_ONLY")
            .map(|v| {
                let s = v.trim();
                s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
            })
            .unwrap_or(false)
    }

    async fn execute_argv_owned(
        argv: Vec<String>,
        working_dir: Option<String>,
        timeout: Duration,
    ) -> Result<(String, String, i32), String> {
        if crate::harness::srt_sandbox_enabled() {
            return Err(
                "bash argv execution is disabled with HSM_SRT until cancellable process-tree termination is available".to_string(),
            );
        }
        if argv.is_empty() || argv[0].is_empty() {
            return Err("argv must be a non-empty array with a program path or name first".into());
        }
        let prog_path = std::path::Path::new(&argv[0]);
        let base = prog_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(argv[0].as_str());
        if let Some(set) = Self::argv_allowlist() {
            if !set.contains(base) {
                return Err(format!(
                    "program `{base}` not allowed by HSM_BASH_ARGV_ALLOWLIST"
                ));
            }
        }
        let cwd = working_dir.as_deref().map(std::path::Path::new);
        // Fail-closed: the argv path is wrapped under the same host isolation
        // as `bash -c` (Seatbelt on macOS, container boundary or explicit
        // firejail/unshare on Linux); a bare host spawn needs HSM_UNSAFE_HOST_BASH=1.
        let std_command = crate::harness::host_argv_command(&argv, cwd)?;
        if matches!(
            crate::harness::resolve_host_bash_isolate(),
            Ok(crate::harness::BashHostIsolate::None)
        ) {
            warn_host_bash_unsafe_once();
        }
        let command = tokio::process::Command::from(std_command);
        crate::harness::run_owned_command(command, timeout, MAX_OUTPUT_SIZE)
            .await
            .map_err(|error| error.to_string())
    }

    fn format_bash_triple(stdout: String, stderr: String, code: i32) -> ToolOutput {
        let stdout_len = stdout.len();
        let stderr_len = stderr.len();

        let truncated_stdout = if stdout.len() > MAX_OUTPUT_SIZE {
            let mut boundary = MAX_OUTPUT_SIZE;
            while !stdout.is_char_boundary(boundary) {
                boundary -= 1;
            }
            format!(
                "{}...\n[Output truncated, total: {} bytes]",
                &stdout[..boundary],
                stdout.len()
            )
        } else {
            stdout
        };

        let result_text = if code == 0 {
            if truncated_stdout.is_empty() && !stderr.is_empty() {
                format!("Command completed (exit code 0)\n\nstderr:\n{}", stderr)
            } else {
                truncated_stdout
            }
        } else {
            format!(
                "Command failed (exit code {})\n\nstdout:\n{}\n\nstderr:\n{}",
                code, truncated_stdout, stderr
            )
        };

        let output = if code == 0 {
            ToolOutput::success(result_text)
        } else {
            ToolOutput::error(result_text)
        };
        output.with_metadata(serde_json::json!({
            "exit_code": code,
            "stdout_bytes": stdout_len,
            "stderr_bytes": stderr_len,
        }))
    }

    fn with_rtk_metadata(mut output: ToolOutput, rtk: Value) -> ToolOutput {
        match output.metadata.take() {
            Some(Value::Object(mut metadata)) => {
                metadata.insert("rtk".into(), rtk);
                output.metadata = Some(Value::Object(metadata));
            }
            Some(metadata) => {
                output.metadata = Some(serde_json::json!({
                    "tool_metadata": metadata,
                    "rtk": rtk,
                }));
            }
            None => output.metadata = Some(serde_json::json!({"rtk": rtk})),
        }
        output
    }

    async fn execute_bash_owned(
        command: String,
        working_dir: Option<String>,
        timeout: Duration,
        rtk_plan: &crate::tools::rtk_output::RtkExecutionPlan,
    ) -> Result<(String, String, i32), String> {
        if crate::harness::srt_sandbox_enabled() {
            return Err(
                "bash execution is disabled with HSM_SRT until cancellable process-tree termination is available".to_string(),
            );
        }
        let cwd = working_dir.as_deref().map(std::path::Path::new);
        // `host_bash_command` refuses a bare host spawn unless an operator
        // opted out; the one-time warning fires only for that opt-out.
        let std_command = crate::harness::host_bash_command(&command, cwd)?;
        if matches!(
            crate::harness::resolve_host_bash_isolate(),
            Ok(crate::harness::BashHostIsolate::None)
        ) {
            warn_host_bash_unsafe_once();
        }
        let mut command = tokio::process::Command::from(std_command);
        rtk_plan.apply_execution_env(&mut command);
        crate::harness::run_owned_command(command, timeout, MAX_OUTPUT_SIZE)
            .await
            .map_err(|error| error.to_string())
    }

    async fn execute_staged(command: &str, cwd: Option<&str>) -> ToolOutput {
        let output = match crate::harness::run_in_docker_staged(
            command,
            cwd,
            bash_command_timeout(),
        )
        .await
        {
            Ok((stdout, stderr, code)) => Self::format_bash_triple(stdout, stderr, code),
            Err(error) => {
                crate::company_os::pre_write_guardrails::record_active_revision_refusal(
                    "staged_shell_unavailable",
                    &error,
                )
                .await;
                ToolOutput::error(format!("governed shell staging failed: {error}"))
            }
        };
        let mut output = output;
        let mut metadata = output
            .metadata
            .take()
            .unwrap_or_else(|| serde_json::json!({}));
        metadata["workspace_publication"] = serde_json::json!({
            "source_access": "read_only", "execution_workspace": "disposable_container_copy",
            "published": false, "write_provenance": "unobserved",
            "artifact_policy": "discarded_on_container_cleanup",
        });
        output.metadata = Some(metadata);
        output
    }

    async fn execute_lease_bound_docker(
        command: &str,
        cwd: Option<&str>,
        timeout: Duration,
        staged: bool,
    ) -> ToolOutput {
        let result = if staged {
            crate::harness::run_in_docker_staged(command, cwd, timeout).await
        } else {
            crate::harness::run_in_docker(command, cwd, timeout).await
        };
        match result {
            Ok((stdout, stderr, code)) => Self::format_bash_triple(stdout, stderr, code),
            Err(error) => ToolOutput::error(format!("lease-bound shell execution failed: {error}")),
        }
    }
}

#[async_trait::async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Execute a bash command or (preferred) argv-only: pass `argv` as [\"prog\", \"arg1\", ...]. Use with caution. 30s timeout. HSM_BASH_POLICY=strict, HSM_BASH_ARGV_ONLY=1, HSM_BASH_ARGV_ALLOWLIST=ls,git. With the default Company workspace runtime, commands and argv use a disposable Docker copy with the source mounted read-only; build artifacts are discarded and edits must use governed file tools. Selecting HSM_COMPANY_WORKSPACE_RUNTIME=macos_pilot currently refuses every shell call because native Mac execution admission is not implemented. Outside Company runs, Docker is the default shell wrapper (HSM_THREAD_WORKSPACE=1); argv uses the configured host isolation. Host hardening: HSM_BASH_ISOLATE=firejail|unshare. HSM_SRT=1 fails closed for this tool until cancellable process-tree termination is available. HSM_DOCKER_BASH=0, HSM_UNSAFE_HOST_BASH=1."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "command",
                "Shell command (ignored when `argv` is set; required unless argv-only mode)",
                false,
            ),
            (
                "argv",
                "Optional: execute without shell — JSON array of strings, e.g. [\"ls\", \"-la\"]",
                false,
            ),
            (
                "working_dir",
                "Working directory for the command (optional)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        if let Some(reason) = crate::company_os::macos_runtime::shell_refusal().await {
            return ToolOutput::error(reason).with_metadata(serde_json::json!({
                "reason_code":reason,"runtimeIntegration":"blocked","activationAvailable":false}));
        }
        // A worker shell call is admitted only while its exact durable
        // environment lease remains active. The per-command Docker runner
        // mounts only the task-local leased workspace writable.
        let lease_context = crate::company_os::worker_environment_lease::current_context();
        if let Some(context) = lease_context.as_ref() {
            if let Err(error) = context.validate_active().await {
                return ToolOutput::error(format!("worker shell lease refused: {error}"));
            }
            if crate::harness::current_root().as_deref() != Some(context.workspace_root.as_path()) {
                return ToolOutput::error(
                    "worker shell refused because its scoped workspace does not match the active lease",
                );
            }
            if !crate::harness::docker_bash_enabled() {
                return ToolOutput::error(
                    "lease-bound shell requires the isolated Docker terminal provider",
                );
            }
        }
        let staged = crate::company_os::pre_write_guardrails::active_shell_requires_staging();
        let argv_param: Option<Vec<String>> = params
            .get("argv")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty());

        if Self::bash_argv_only_from_env() && argv_param.is_none() {
            return ToolOutput::error(
                "HSM_BASH_ARGV_ONLY is set: provide `argv` as a JSON array of strings (no shell).",
            );
        }

        let cwd: Option<String> = match params.get("working_dir").and_then(|v| v.as_str()) {
            Some(w) => match crate::harness::resolve_tool_fs_path(w) {
                Ok(p) => match sanitize_working_dir_input(&p.to_string_lossy()) {
                    Ok(_) => Some(p.to_string_lossy().into_owned()),
                    Err(e) => return ToolOutput::error(e),
                },
                Err(e) => return ToolOutput::error(e),
            },
            None => {
                if crate::harness::current_root().is_some() {
                    match crate::harness::resolve_tool_fs_path(".") {
                        Ok(p) => match sanitize_working_dir_input(&p.to_string_lossy()) {
                            Ok(_) => Some(p.to_string_lossy().into_owned()),
                            Err(e) => return ToolOutput::error(e),
                        },
                        Err(e) => return ToolOutput::error(e),
                    }
                } else {
                    None
                }
            }
        };

        if let Some(argv) = argv_param {
            if lease_context.is_some() {
                let base = std::path::Path::new(&argv[0])
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(&argv[0]);
                if Self::argv_allowlist().is_some_and(|allowed| !allowed.contains(base)) {
                    return ToolOutput::error(format!(
                        "program `{base}` not allowed by HSM_BASH_ARGV_ALLOWLIST"
                    ));
                }
                let command = argv
                    .iter()
                    .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
                    .collect::<Vec<_>>()
                    .join(" ");
                return Self::execute_lease_bound_docker(
                    &command,
                    cwd.as_deref(),
                    bash_command_timeout(),
                    staged,
                )
                .await;
            }
            if staged {
                let base = std::path::Path::new(&argv[0])
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(&argv[0]);
                if Self::argv_allowlist().is_some_and(|allowed| !allowed.contains(base)) {
                    return ToolOutput::error(format!(
                        "program `{base}` not allowed by HSM_BASH_ARGV_ALLOWLIST"
                    ));
                }
                let command = argv
                    .iter()
                    .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
                    .collect::<Vec<_>>()
                    .join(" ");
                return Self::execute_staged(&command, cwd.as_deref()).await;
            }
            if crate::harness::docker_bash_enabled() {
                return ToolOutput::error(
                    "argv runs on the host process; disable container bash first (HSM_DOCKER_BASH=0 or HSM_UNSAFE_HOST_BASH=1), or use the shell command field to run inside Docker when enabled.",
                );
            }
            debug!("Executing argv: {:?}", argv);
            return match Self::execute_argv_owned(argv, cwd, bash_command_timeout()).await {
                Ok((stdout, stderr, code)) => Self::format_bash_triple(stdout, stderr, code),
                Err(error) => ToolOutput::error(error),
            };
        }

        let command = params
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if command.is_empty() {
            return ToolOutput::error("Command parameter is required (or pass argv array)");
        }

        let bash_policy = crate::tools::bash_policy::bash_policy_from_env();
        if let Err(e) = crate::tools::bash_policy::validate_bash_command(&command, bash_policy) {
            return ToolOutput::error(e);
        }

        if staged {
            return Self::execute_staged(&command, cwd.as_deref()).await;
        }

        debug!("Executing bash: {}", command);

        // Parsed effect of the command text, recorded on the receipt so the
        // ledger shows what the classifier saw, not only what ran.
        let classification = company_os_run_capability::shell_effect::classify(&command);
        let shell_effect = serde_json::json!({
            "shell_effect": classification.effect.as_str(),
            "shell_effect_reason": classification.reason_code,
            "shell_programs": classification.programs,
        });

        let timeout = bash_command_timeout();
        let (result, rtk_metadata) = if crate::harness::docker_bash_enabled() {
            let metadata = serde_json::json!({
                "schema": "company_os.rtk_output_projection.v1",
                "mode": "disabled",
                "status": "docker_managed",
                "applied": false,
                "original_command_admitted": true,
                "telemetry_disabled": true,
                "recovery": "company_os_raw",
                "measurement": {
                    "status": "not_applicable",
                    "source": "rtk_private_history",
                },
            });
            (
                crate::harness::run_in_docker(&command, cwd.as_deref(), timeout).await,
                metadata,
            )
        } else {
            let plan = match crate::tools::rtk_output::prepare(&command, cwd.as_deref()).await {
                Ok(plan) => plan,
                Err(error) => {
                    return ToolOutput::error(error.message)
                        .with_metadata(serde_json::json!({"rtk": error.metadata}));
                }
            };
            let execution_command = plan.command.clone();
            let result = Self::execute_bash_owned(execution_command, cwd, timeout, &plan).await;
            let metadata = plan.finalize_metadata();
            (result, metadata)
        };

        let mut output = match result {
            Ok((stdout, stderr, code)) => Self::with_rtk_metadata(
                Self::format_bash_triple(stdout, stderr, code),
                rtk_metadata,
            ),
            Err(error) => Self::with_rtk_metadata(ToolOutput::error(error), rtk_metadata),
        };
        let metadata = match output.metadata.take() {
            Some(Value::Object(mut existing)) => {
                if let Some(effect) = shell_effect.as_object() {
                    for (key, value) in effect {
                        existing.insert(key.clone(), value.clone());
                    }
                }
                Value::Object(existing)
            }
            Some(existing) => serde_json::json!({
                "tool_metadata": existing,
                "shell_effect": shell_effect["shell_effect"],
                "shell_effect_reason": shell_effect["shell_effect_reason"],
                "shell_programs": shell_effect["shell_programs"],
            }),
            None => shell_effect,
        };
        output.metadata = Some(metadata);
        output
    }
}

impl Default for BashTool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "bash result-contract tests stay beside formatting helpers while additional tool implementations follow"
)]
mod bash_tool_tests {
    use super::{bash_command_timeout_seconds, BashTool, FindTool, GrepTool};

    #[test]
    fn bash_timeout_override_is_bounded_and_defaults_closed() {
        assert_eq!(bash_command_timeout_seconds(None), 30);
        assert_eq!(bash_command_timeout_seconds(Some("")), 30);
        assert_eq!(bash_command_timeout_seconds(Some("not-a-number")), 30);
        assert_eq!(bash_command_timeout_seconds(Some("120")), 120);
        assert_eq!(bash_command_timeout_seconds(Some("0")), 1);
        assert_eq!(bash_command_timeout_seconds(Some("601")), 600);
    }

    #[test]
    fn nonzero_exit_is_failed_tool_evidence() {
        let output = BashTool::format_bash_triple(String::new(), "failed".into(), 1);
        assert!(!output.success);
        assert_eq!(output.metadata.as_ref().expect("metadata")["exit_code"], 1);
    }

    #[test]
    fn oversized_multibyte_stdout_truncates_without_panicking() {
        let stdout = "€".repeat((super::MAX_OUTPUT_SIZE / 3) + 2);
        let output = BashTool::format_bash_triple(stdout, String::new(), 0);
        assert!(output.success);
        assert!(output.result.contains("[Output truncated"));
    }

    #[tokio::test]
    async fn recursive_grep_does_not_read_workspace_credential_files() {
        let temp = tempfile::tempdir().expect("temporary directory");
        std::fs::write(temp.path().join(".env"), "TOKEN=secret").expect("write env");
        std::fs::write(temp.path().join(".env.local"), "TOKEN=secret").expect("write env local");

        let result = GrepTool::new()
            .grep_internal("secret", &temp.path().to_string_lossy(), None)
            .await
            .expect("grep completes");
        assert_eq!(result, "No matches found");

        let listing = FindTool::new()
            .find_internal(&temp.path().to_string_lossy(), None, None)
            .await
            .expect("find completes");
        assert!(!listing.contains(".env"));
    }

    #[tokio::test]
    async fn concurrent_worker_shell_scopes_cannot_resolve_each_others_workspace() {
        let bot_a = tempfile::tempdir().expect("bot A workspace");
        let bot_b = tempfile::tempdir().expect("bot B workspace");
        let root_a = bot_a
            .path()
            .canonicalize()
            .expect("canonical bot A workspace");
        let root_b = bot_b
            .path()
            .canonicalize()
            .expect("canonical bot B workspace");

        async fn check_scope(
            root: std::path::PathBuf,
            foreign: std::path::PathBuf,
            contents: &'static str,
        ) {
            crate::harness::with_tool_workspace_root(root.clone(), async move {
                let own = crate::harness::resolve_tool_fs_path(".")
                    .expect("resolve current leased workspace");
                assert_eq!(own, root);
                let own_file = crate::harness::resolve_tool_fs_path("owned.txt")
                    .expect("resolve own writable file");
                tokio::fs::write(&own_file, contents)
                    .await
                    .expect("write own leased workspace");
                let foreign_file = foreign.join("owned.txt");
                let foreign_read =
                    crate::harness::resolve_tool_fs_path(&foreign_file.to_string_lossy());
                let foreign_write =
                    crate::harness::resolve_tool_fs_path(&foreign_file.to_string_lossy());
                assert!(
                    foreign_read.is_err() && foreign_write.is_err(),
                    "a worker shell scope must refuse cross-bot reads and writes"
                );
            })
            .await;
        }

        tokio::join!(
            check_scope(root_a.clone(), root_b.clone(), "bot-a"),
            check_scope(root_b.clone(), root_a, "bot-b")
        );
        assert_eq!(
            tokio::fs::read_to_string(root_b.join("owned.txt"))
                .await
                .expect("bot B workspace survives bot A task completion"),
            "bot-b"
        );
    }
}

// ============================================================================
// Grep Tool
// ============================================================================

pub struct GrepTool;

impl GrepTool {
    pub fn new() -> Self {
        Self
    }

    async fn grep_internal(
        &self,
        pattern: &str,
        path: &str,
        file_pattern: Option<&str>,
    ) -> Result<String, String> {
        let mut cmd = tokio::process::Command::new("grep");
        apply_minimal_env_tokio(&mut cmd);
        cmd.arg("-r")
            .arg("-n")
            .arg("-I") // Ignore binary files
            .arg("--include")
            .arg(file_pattern.unwrap_or("*"))
            .args([
                "--exclude=.env",
                "--exclude=.env.*",
                "--exclude=.netrc",
                "--exclude=.git-credentials",
                "--exclude-dir=.git",
                "--exclude-dir=.ssh",
                "--exclude-dir=.aws",
                "--exclude-dir=.kube",
                "--exclude-dir=.docker",
                "--exclude-dir=.azure",
                "--exclude-dir=.claude",
                "--exclude-dir=.cursor",
                "--exclude-dir=.codex",
            ])
            .arg(pattern)
            .arg(path);

        let (stdout, stderr, code) = crate::harness::run_owned_command(
            cmd,
            Duration::from_secs(CMD_TIMEOUT_SECS),
            MAX_OUTPUT_SIZE,
        )
        .await
        .map_err(|error| format!("grep failed: {error}"))?;
        if code > 1 {
            return Err(format!("grep exited {code}: {}", stderr.trim()));
        }
        let lines: Vec<&str> = stdout.lines().collect();

        if lines.is_empty() {
            return Ok("No matches found".to_string());
        }

        let total = lines.len();
        let truncated = if lines.len() > MAX_GREP_RESULTS {
            &lines[..MAX_GREP_RESULTS]
        } else {
            &lines[..]
        };

        let result = truncated.join("\n");

        if total > MAX_GREP_RESULTS {
            Ok(format!(
                "{}\n\n[Showing {} of {} matches]",
                result, MAX_GREP_RESULTS, total
            ))
        } else {
            Ok(format!("{} matches:\n{}", total, result))
        }
    }
}

#[async_trait::async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Search file contents using grep. Returns matching lines with line numbers."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("pattern", "Pattern to search for", true),
            (
                "path",
                "Directory or file to search in (default: current directory)",
                false,
            ),
            (
                "include",
                "File pattern to include (e.g., '*.rs', default: all files)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let pattern = params.get("pattern").and_then(|v| v.as_str()).unwrap_or("");

        if pattern.is_empty() {
            return ToolOutput::error("Pattern parameter is required");
        }

        let path_raw = params.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let path = match crate::harness::resolve_tool_fs_path(path_raw) {
            Ok(p) => p,
            Err(e) => return ToolOutput::error(e),
        };
        let path_s = path.to_string_lossy().to_string();

        let include = params.get("include").and_then(|v| v.as_str());

        debug!("Grep: {} in {} (include: {:?})", pattern, path_s, include);

        match self.grep_internal(pattern, &path_s, include).await {
            Ok(result) => ToolOutput::success(result),
            Err(e) => ToolOutput::error(e),
        }
    }
}

impl Default for GrepTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Find Tool
// ============================================================================

pub struct FindTool;

impl FindTool {
    pub fn new() -> Self {
        Self
    }

    async fn find_internal(
        &self,
        path: &str,
        name_pattern: Option<&str>,
        file_type: Option<&str>,
    ) -> Result<String, String> {
        let mut cmd = tokio::process::Command::new("find");
        apply_minimal_env_tokio(&mut cmd);
        cmd.arg(path);

        // Max depth to prevent hanging on large directories
        cmd.arg("-maxdepth").arg("5");

        if let Some(name) = name_pattern {
            cmd.arg("-name").arg(name);
        }

        if let Some(ftype) = file_type {
            match ftype {
                "f" | "file" => cmd.arg("-type").arg("f"),
                "d" | "directory" => cmd.arg("-type").arg("d"),
                _ => &mut cmd,
            };
        }

        let (stdout, stderr, code) = crate::harness::run_owned_command(
            cmd,
            Duration::from_secs(CMD_TIMEOUT_SECS),
            MAX_OUTPUT_SIZE,
        )
        .await
        .map_err(|error| format!("find failed: {error}"))?;
        if code != 0 {
            return Err(format!("find exited {code}: {}", stderr.trim()));
        }
        let lines: Vec<&str> = stdout
            .lines()
            .filter(|line| {
                crate::tools::security::deny_untrusted_workspace_path(std::path::Path::new(line))
                    .is_ok()
            })
            .collect();

        if lines.is_empty() {
            return Ok("No files found".to_string());
        }

        let total = lines.len();
        let truncated = if lines.len() > MAX_FIND_RESULTS {
            &lines[..MAX_FIND_RESULTS]
        } else {
            &lines[..]
        };

        let result = truncated.join("\n");

        if total > MAX_FIND_RESULTS {
            Ok(format!(
                "{}\n\n[Showing {} of {} results]",
                result, MAX_FIND_RESULTS, total
            ))
        } else {
            Ok(format!("{} results:\n{}", total, result))
        }
    }
}

#[async_trait::async_trait]
impl Tool for FindTool {
    fn name(&self) -> &str {
        "find"
    }

    fn description(&self) -> &str {
        "Find files by name pattern. Searches up to 5 levels deep."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "path",
                "Directory to search in (default: current directory)",
                false,
            ),
            ("name", "File name pattern (e.g., '*.rs', 'Cargo.*')", false),
            ("type", "Type: 'f' for files, 'd' for directories", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let path_raw = params.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let path = match crate::harness::resolve_tool_fs_path(path_raw) {
            Ok(p) => p,
            Err(e) => return ToolOutput::error(e),
        };
        let path_s = path.to_string_lossy().to_string();

        let name = params.get("name").and_then(|v| v.as_str());

        let file_type = params.get("type").and_then(|v| v.as_str());

        debug!(
            "Find: in {} (name: {:?}, type: {:?})",
            path_s, name, file_type
        );

        match self.find_internal(&path_s, name, file_type).await {
            Ok(result) => ToolOutput::success(result),
            Err(e) => ToolOutput::error(e),
        }
    }
}

impl Default for FindTool {
    fn default() -> Self {
        Self::new()
    }
}
