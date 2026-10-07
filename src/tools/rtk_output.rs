//! Optional RTK command-output projection for the governed `bash` tool.
//!
//! Company OS admits and receipts the caller's original command. This module
//! may then ask the pinned `rtk` companion to produce an equivalent command
//! whose output is smaller for the model. RTK is never an authority boundary:
//! unavailable, unsupported, or invalid rewrites fall back to the original
//! command unless the operator explicitly selects required mode.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::bash_policy::{validate_bash_command, BashPolicy};
use super::subprocess_env::apply_minimal_env_tokio;

const REWRITE_TIMEOUT: Duration = Duration::from_secs(2);
const REWRITE_OUTPUT_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RtkMode {
    Disabled,
    Auto,
    Required,
}

impl RtkMode {
    fn from_raw(raw: Option<&str>) -> Self {
        match raw.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
            "1" | "auto" | "on" | "true" | "yes" => Self::Auto,
            "required" | "require" | "strict" => Self::Required,
            _ => Self::Disabled,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Auto => "auto",
            Self::Required => "required",
        }
    }
}

#[derive(Clone, Debug)]
struct RtkConfig {
    mode: RtkMode,
    binary: PathBuf,
    recall_db: Option<PathBuf>,
    rewrite_timeout: Duration,
}

impl RtkConfig {
    fn from_env() -> Self {
        let mode = RtkMode::from_raw(std::env::var("HSM_RTK_MODE").ok().as_deref());
        let binary = std::env::var_os("HSM_RTK_BIN")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("rtk"));
        let recall_db = std::env::var_os("HSM_RTK_RECALL_DB")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HSM_DATA_DIR")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .map(|root| root.join("rtk").join("recall.db"))
            });
        Self {
            mode,
            binary,
            recall_db,
            rewrite_timeout: REWRITE_TIMEOUT,
        }
    }
}

#[derive(Debug)]
pub(crate) struct RtkExecutionPlan {
    pub(crate) command: String,
    pub(crate) metadata: Value,
    recall_db: Option<PathBuf>,
    tracking_db: Option<RtkTrackingDb>,
    applied: bool,
}

#[derive(Debug)]
struct RtkTrackingDb {
    _directory: tempfile::TempDir,
    path: PathBuf,
    /// RTK invocations in the projected command. A command list may record
    /// fewer (`a && b` stops when `a` fails) but never more.
    max_records: usize,
}

impl RtkTrackingDb {
    fn new(max_records: usize) -> Result<Self, std::io::Error> {
        let directory = tempfile::Builder::new()
            .prefix("company-os-rtk-measurement-")
            .tempdir()?;
        let path = directory.path().join("history.db");
        Ok(Self {
            _directory: directory,
            path,
            max_records,
        })
    }

    fn measurement(&self) -> Value {
        let unavailable = || {
            json!({
                "status": "unavailable",
                "source": "rtk_private_history",
            })
        };
        let Ok(connection) = rusqlite::Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            return unavailable();
        };
        let Ok(record_count) = connection.query_row("SELECT COUNT(*) FROM commands", [], |row| {
            row.get::<_, i64>(0)
        }) else {
            return unavailable();
        };
        if record_count < 1 || record_count as usize > self.max_records {
            return unavailable();
        }
        let Ok((input_tokens, output_tokens, saved_tokens, execution_time_ms, negative_rows)) =
            connection.query_row(
                "SELECT SUM(input_tokens), SUM(output_tokens), SUM(saved_tokens), SUM(exec_time_ms),
                        SUM(input_tokens < 0 OR output_tokens < 0 OR saved_tokens < 0 OR exec_time_ms < 0)
                 FROM commands",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
        else {
            return unavailable();
        };
        if negative_rows != 0 || saved_tokens > input_tokens {
            return unavailable();
        }
        let savings_percent = if input_tokens == 0 {
            0.0
        } else {
            saved_tokens as f64 * 100.0 / input_tokens as f64
        };
        json!({
            "status": "measured",
            "source": "rtk_private_history",
            "estimated_input_tokens": input_tokens,
            "estimated_output_tokens": output_tokens,
            "estimated_saved_tokens": saved_tokens,
            "estimated_savings_percent": savings_percent,
            "rtk_execution_time_ms": execution_time_ms,
            "rtk_invocations": record_count,
        })
    }
}

impl RtkExecutionPlan {
    fn original(command: &str, config: &RtkConfig, status: &str) -> Self {
        Self {
            command: command.to_string(),
            metadata: projection_metadata(config.mode, status, false),
            recall_db: None,
            tracking_db: None,
            applied: false,
        }
    }

    pub(crate) fn apply_execution_env(&self, command: &mut tokio::process::Command) {
        if !self.applied {
            return;
        }
        command.env("RTK_TELEMETRY_DISABLED", "1");
        if let Some(path) = self.recall_db.as_ref() {
            command.env("RTK_RECALL_DB", path);
        }
        if let Some(tracking) = self.tracking_db.as_ref() {
            command.env("RTK_DB_PATH", &tracking.path);
        }
    }

    /// Consume the plan after execution so its isolated RTK history database is
    /// read exactly once and then deleted with the private temporary directory.
    pub(crate) fn finalize_metadata(mut self) -> Value {
        if self.applied {
            let measurement = self
                .tracking_db
                .take()
                .map(|tracking| tracking.measurement())
                .unwrap_or_else(|| {
                    json!({
                        "status": "unavailable",
                        "source": "rtk_private_history",
                    })
                });
            self.metadata["measurement"] = measurement;
        }
        self.metadata
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RtkPlanError {
    pub(crate) message: String,
    pub(crate) metadata: Value,
}

fn projection_metadata(mode: RtkMode, status: &str, applied: bool) -> Value {
    json!({
        "schema": "company_os.rtk_output_projection.v1",
        "mode": mode.as_str(),
        "status": status,
        "applied": applied,
        "original_command_admitted": true,
        "telemetry_disabled": true,
        "recovery": if applied { "rtk_recall" } else { "company_os_raw" },
        "measurement": {
            "status": if applied { "pending" } else { "not_applicable" },
            "source": "rtk_private_history",
        },
    })
}

fn shell_quote(value: &Path) -> Result<String, String> {
    let value = value.to_string_lossy();
    if value.is_empty()
        || value.len() > 4096
        || value
            .chars()
            .any(|character| character == '\0' || character == '\n' || character == '\r')
    {
        return Err("RTK binary path is empty, oversized, or contains control characters".into());
    }
    Ok(format!("'{}'", value.replace('\'', "'\\''")))
}

fn bind_configured_binary(rewritten: &str, binary: &Path) -> Result<String, String> {
    let rewritten = rewritten.trim();
    let Some(rest) = rewritten.strip_prefix("rtk") else {
        return Err("RTK rewrite did not begin with the rtk executable".into());
    };
    if rest
        .chars()
        .next()
        .is_some_and(|character| !character.is_whitespace())
    {
        return Err("RTK rewrite used an unexpected executable token".into());
    }
    let bound = format!("{}{}", shell_quote(binary)?, rest);
    validate_bash_command(&bound, BashPolicy::Strict)
        .map_err(|error| format!("RTK rewrite was not a simple attestable command: {error}"))?;
    Ok(bound)
}

/// A shell command list split at its top-level control operators
/// (`&&`, `||`, `;`, `|`, `|&`). Segments are trimmed.
#[derive(Debug, PartialEq, Eq)]
struct CommandList<'a> {
    segments: Vec<&'a str>,
    operators: Vec<&'static str>,
}

/// Quote-aware split used to compare a command list with RTK's rewrite of it.
/// Constructs whose boundaries this scanner cannot see reliably are refused:
/// newlines, command/process substitution, subshells and grouping parens,
/// here-documents, comments, background jobs, and `case` terminators.
fn split_command_list(command: &str) -> Result<CommandList<'_>, String> {
    if command.contains(['\n', '\r']) {
        return Err("newlines are not projectable".into());
    }
    let bytes = command.as_bytes();
    let mut segments = Vec::new();
    let mut operators = Vec::new();
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    fn push_segment<'a>(segments: &mut Vec<&'a str>, segment: &'a str) -> Result<(), String> {
        let segment = segment.trim();
        if segment.is_empty() {
            return Err("empty command in list".into());
        }
        segments.push(segment);
        Ok(())
    }
    while i < bytes.len() {
        let byte = bytes[i];
        let next = bytes.get(i + 1).copied();
        if in_single {
            if byte == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            match byte {
                b'\\' => {
                    i += 2;
                    continue;
                }
                b'"' => in_double = false,
                b'`' => return Err("command substitution is not projectable".into()),
                b'$' if next == Some(b'(') => {
                    return Err("command substitution is not projectable".into())
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        let operator: Option<&'static str> = match byte {
            b'\'' => {
                in_single = true;
                None
            }
            b'"' => {
                in_double = true;
                None
            }
            b'\\' => {
                i += 2;
                continue;
            }
            b'`' => return Err("command substitution is not projectable".into()),
            b'(' | b')' => {
                return Err("subshells, grouping, and substitutions are not projectable".into())
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                return Err("comments are not projectable".into())
            }
            b'<' if next == Some(b'<') => return Err("here-documents are not projectable".into()),
            // Redirections stay inside their segment; `>&` / `<&` duplicate a descriptor.
            b'>' | b'<' => {
                i += if next == Some(b'&') { 2 } else { 1 };
                continue;
            }
            b'&' if next == Some(b'&') => Some("&&"),
            b'&' if next == Some(b'>') => {
                i += 2;
                continue;
            }
            b'&' => return Err("background jobs are not projectable".into()),
            b'|' if next == Some(b'|') => Some("||"),
            b'|' if next == Some(b'&') => Some("|&"),
            b'|' => Some("|"),
            b';' if next == Some(b';') => return Err("case terminators are not projectable".into()),
            b';' => Some(";"),
            _ => None,
        };
        if let Some(operator) = operator {
            push_segment(&mut segments, &command[start..i])?;
            operators.push(operator);
            i += operator.len();
            start = i;
            continue;
        }
        i += 1;
    }
    if in_single || in_double {
        return Err("unclosed quote in bash command".into());
    }
    push_segment(&mut segments, &command[start..])?;
    Ok(CommandList {
        segments,
        operators,
    })
}

/// Accept RTK's rewrite of a command list only when it keeps the list's
/// structure and every changed segment is routed through `rtk`: either the
/// original segment with `rtk ` prepended, or (when both sides are simple
/// attestable commands) an RTK-chosen equivalent such as `rtk read FILE`.
/// Returns the command bound to the configured binary and the number of
/// segments RTK runs.
fn project_command_list(
    original: &str,
    rewritten: &str,
    binary: &Path,
) -> Result<(String, usize), String> {
    let original = split_command_list(original)?;
    let rewritten = split_command_list(rewritten)
        .map_err(|error| format!("RTK rewrite is not a projectable command list: {error}"))?;
    if original.operators != rewritten.operators
        || original.segments.len() != rewritten.segments.len()
    {
        return Err("RTK rewrite changed the command list structure".into());
    }
    let quoted_binary = shell_quote(binary)?;
    let mut command = String::new();
    let mut projected = 0usize;
    for (index, (before, after)) in original
        .segments
        .iter()
        .zip(rewritten.segments.iter())
        .enumerate()
    {
        if index > 0 {
            command.push(' ');
            command.push_str(original.operators[index - 1]);
            command.push(' ');
        }
        if before == after {
            command.push_str(before);
            continue;
        }
        let Some(rest) = after
            .strip_prefix("rtk")
            .filter(|rest| rest.starts_with(char::is_whitespace))
        else {
            return Err("RTK rewrite changed a segment without routing it through rtk".into());
        };
        if rest.trim_start() != *before {
            validate_bash_command(before, BashPolicy::Strict)
                .and_then(|()| validate_bash_command(after, BashPolicy::Strict))
                .map_err(|error| {
                    format!(
                        "RTK rewrote a segment that is not a simple attestable command: {error}"
                    )
                })?;
        }
        command.push_str(&quoted_binary);
        command.push_str(rest);
        projected += 1;
    }
    if projected == 0 {
        return Err("RTK rewrite did not route any segment through rtk".into());
    }
    Ok((command, projected))
}

fn required_error(config: &RtkConfig, status: &str, detail: impl Into<String>) -> RtkPlanError {
    RtkPlanError {
        message: format!(
            "RTK output projection is required but unavailable: {}",
            detail.into()
        ),
        metadata: projection_metadata(config.mode, status, false),
    }
}

async fn prepare_with_config(
    original: &str,
    working_dir: Option<&str>,
    config: &RtkConfig,
) -> Result<RtkExecutionPlan, RtkPlanError> {
    if config.mode == RtkMode::Disabled {
        return Ok(RtkExecutionPlan::original(original, config, "disabled"));
    }
    // A simple attestable command may be rewritten to any `rtk` command; a
    // command list must keep its structure (see `project_command_list`).
    let simple = validate_bash_command(original, BashPolicy::Strict).is_ok();
    if !simple {
        if let Err(error) = split_command_list(original) {
            if config.mode == RtkMode::Required {
                return Err(required_error(config, "ineligible", error));
            }
            return Ok(RtkExecutionPlan::original(original, config, "ineligible"));
        }
    }

    let mut rewrite = tokio::process::Command::new(&config.binary);
    rewrite.arg("rewrite").arg(original);
    if let Some(working_dir) = working_dir {
        rewrite.current_dir(working_dir);
    }
    apply_minimal_env_tokio(&mut rewrite);
    rewrite.env("RTK_TELEMETRY_DISABLED", "1");
    if let Some(path) = config.recall_db.as_ref() {
        rewrite.env("RTK_RECALL_DB", path);
    }

    let (stdout, stderr, exit_code) = match crate::harness::run_owned_command(
        rewrite,
        config.rewrite_timeout,
        REWRITE_OUTPUT_LIMIT,
    )
    .await
    {
        Ok(output) => output,
        Err(error) if config.mode == RtkMode::Required => {
            return Err(required_error(config, "unavailable", error.to_string()));
        }
        Err(_) => return Ok(RtkExecutionPlan::original(original, config, "unavailable")),
    };

    if !matches!(exit_code, 0 | 3) {
        if config.mode == RtkMode::Required {
            let detail = if stderr.trim().is_empty() {
                format!("rtk rewrite exited {exit_code}")
            } else {
                format!("rtk rewrite exited {exit_code}: {}", stderr.trim())
            };
            return Err(required_error(config, "unsupported", detail));
        }
        return Ok(RtkExecutionPlan::original(original, config, "unsupported"));
    }

    let rewritten = stdout.trim();
    if rewritten.is_empty() || rewritten == original.trim() {
        if config.mode == RtkMode::Required {
            return Err(required_error(
                config,
                "identity",
                "rtk rewrite did not produce a distinct projected command",
            ));
        }
        return Ok(RtkExecutionPlan::original(original, config, "identity"));
    }
    let projection = if simple {
        bind_configured_binary(rewritten, &config.binary).map(|command| (command, 1))
    } else {
        project_command_list(original, rewritten, &config.binary)
    };
    let (command, invocations) = match projection {
        Ok(projection) => projection,
        Err(error) if config.mode == RtkMode::Required => {
            return Err(required_error(config, "invalid_rewrite", error));
        }
        Err(_) => {
            return Ok(RtkExecutionPlan::original(
                original,
                config,
                "invalid_rewrite",
            ))
        }
    };

    let tracking_db = match RtkTrackingDb::new(invocations) {
        Ok(tracking) => tracking,
        Err(error) if config.mode == RtkMode::Required => {
            return Err(required_error(
                config,
                "measurement_unavailable",
                format!("could not allocate a private RTK measurement store: {error}"),
            ));
        }
        Err(_) => {
            return Ok(RtkExecutionPlan::original(
                original,
                config,
                "measurement_unavailable",
            ));
        }
    };

    let mut metadata = projection_metadata(config.mode, "rewritten", true);
    metadata["projected_invocations"] = json!(invocations);
    Ok(RtkExecutionPlan {
        command,
        metadata,
        recall_db: config.recall_db.clone(),
        tracking_db: Some(tracking_db),
        applied: true,
    })
}

pub(crate) async fn prepare(
    original: &str,
    working_dir: Option<&str>,
) -> Result<RtkExecutionPlan, RtkPlanError> {
    prepare_with_config(original, working_dir, &RtkConfig::from_env()).await
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn fake_rtk(body: &str) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().expect("temp directory");
        let binary = temp.path().join("rtk");
        std::fs::write(&binary, format!("#!/bin/sh\n{body}\n")).expect("write fake rtk");
        let mut permissions = std::fs::metadata(&binary)
            .expect("fake rtk metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&binary, permissions).expect("make fake rtk executable");
        (temp, binary)
    }

    fn config(mode: RtkMode, binary: PathBuf) -> RtkConfig {
        RtkConfig {
            mode,
            binary,
            recall_db: Some(PathBuf::from("/tmp/company-os-rtk-recall.db")),
            // Generous so a loaded machine cannot turn a fake rewrite into `unavailable`.
            rewrite_timeout: Duration::from_secs(60),
        }
    }

    #[tokio::test]
    async fn auto_mode_rewrites_simple_commands_and_binds_the_configured_binary() {
        let (_temp, binary) = fake_rtk("printf 'rtk git status'\nexit 3");
        let plan = prepare_with_config("git status", None, &config(RtkMode::Auto, binary.clone()))
            .await
            .expect("rewrite plan");

        assert!(plan.applied);
        assert!(plan
            .command
            .starts_with(&format!("'{}' git status", binary.display())));
        assert_eq!(plan.metadata["status"], "rewritten");
        assert_eq!(plan.metadata["original_command_admitted"], true);
    }

    #[tokio::test]
    async fn auto_mode_falls_back_when_rtk_has_no_equivalent() {
        let (_temp, binary) = fake_rtk("exit 1");
        let plan = prepare_with_config("htop", None, &config(RtkMode::Auto, binary))
            .await
            .expect("fallback plan");

        assert!(!plan.applied);
        assert_eq!(plan.command, "htop");
        assert_eq!(plan.metadata["status"], "unsupported");
    }

    fn fake_rtk_rewriting_to(rewrite: &str) -> (tempfile::TempDir, PathBuf) {
        fake_rtk(&format!("cat <<'EOF'\n{rewrite}\nEOF\nexit 3"))
    }

    async fn auto_plan(
        original: &str,
        rewrite: &str,
    ) -> (tempfile::TempDir, PathBuf, RtkExecutionPlan) {
        let (temp, binary) = fake_rtk_rewriting_to(rewrite);
        let plan = prepare_with_config(original, None, &config(RtkMode::Auto, binary.clone()))
            .await
            .expect("auto mode always yields a plan");
        (temp, binary, plan)
    }

    #[tokio::test]
    async fn command_lists_bind_every_rtk_segment_to_the_configured_binary() {
        let (_temp, binary, plan) = auto_plan(
            "cd web && cargo test 2>&1 | tail -40",
            "cd web && rtk cargo test 2>&1 | tail -40",
        )
        .await;

        assert!(plan.applied, "metadata: {}", plan.metadata);
        assert_eq!(
            plan.command,
            format!(
                "cd web && '{}' cargo test 2>&1 | tail -40",
                binary.display()
            )
        );
        assert_eq!(plan.metadata["projected_invocations"], 1);
    }

    #[tokio::test]
    async fn command_lists_accept_rtk_equivalents_only_for_simple_segments() {
        let (_temp, binary, plan) = auto_plan(
            "cat README.md; git status",
            "rtk read README.md; rtk git status",
        )
        .await;
        assert!(plan.applied, "metadata: {}", plan.metadata);
        assert_eq!(
            plan.command,
            format!("'{0}' read README.md ; '{0}' git status", binary.display())
        );
        assert_eq!(plan.metadata["projected_invocations"], 2);

        // A segment with a redirection may only gain an `rtk ` prefix.
        let (_temp, _binary, plan) =
            auto_plan("cargo build 2>&1 && ls", "rtk sh -c id 2>&1 && ls").await;
        assert!(!plan.applied);
        assert_eq!(plan.metadata["status"], "invalid_rewrite");
    }

    #[tokio::test]
    async fn command_list_rewrites_cannot_change_structure_or_unprefixed_segments() {
        for (original, rewrite) in [
            ("git status && cargo test", "rtk git status"),
            (
                "git status && cargo test",
                "rtk git status; rm -rf workspace",
            ),
            (
                "git status || cargo test",
                "rtk git status && rtk cargo test",
            ),
            (
                "echo 'a && b' && git status",
                "echo 'a && rm b' && rtk git status",
            ),
        ] {
            let (_temp, _binary, plan) = auto_plan(original, rewrite).await;
            assert!(!plan.applied, "{original:?} -> {rewrite:?} must not apply");
            assert_eq!(plan.command, original);
            assert_eq!(plan.metadata["status"], "invalid_rewrite", "{original:?}");
        }
    }

    #[tokio::test]
    async fn shell_constructs_with_hidden_boundaries_stay_on_the_raw_path() {
        for original in [
            "echo $(git status) && ls",
            "echo \"$(git status; ls)\" && ls",
            "(git status) && ls",
            "git status & ls",
            "cat <<EOF && ls",
            "git status # && ls",
            "git status\nls",
            "git status && ",
        ] {
            let (_temp, _binary, plan) = auto_plan(original, "rtk git status").await;
            assert!(!plan.applied, "{original:?} must not apply");
            assert_eq!(plan.metadata["status"], "ineligible", "{original:?}");
        }
    }

    #[tokio::test]
    async fn required_mode_fails_before_execution_when_rtk_is_missing() {
        let error = prepare_with_config(
            "git status",
            None,
            &config(
                RtkMode::Required,
                PathBuf::from("/definitely/missing/company-os-rtk"),
            ),
        )
        .await
        .expect_err("required mode must fail closed");

        assert!(error.message.contains("required but unavailable"));
        assert_eq!(error.metadata["status"], "unavailable");
    }

    #[tokio::test]
    async fn required_mode_fails_closed_on_an_identity_rewrite() {
        let (_temp, binary) = fake_rtk("printf 'git status'");
        let error = prepare_with_config("git status", None, &config(RtkMode::Required, binary))
            .await
            .expect_err("required mode must reject identity rewrites");

        assert!(error.message.contains("distinct projected command"));
        assert_eq!(error.metadata["status"], "identity");
    }

    #[tokio::test]
    async fn invalid_rewrite_cannot_swap_in_another_executable() {
        let (_temp, binary) = fake_rtk("printf 'rm -rf workspace'");
        let plan = prepare_with_config("git status", None, &config(RtkMode::Auto, binary))
            .await
            .expect("fallback plan");

        assert!(!plan.applied);
        assert_eq!(plan.command, "git status");
        assert_eq!(plan.metadata["status"], "invalid_rewrite");
    }

    /// A private RTK history with one `commands` row per
    /// (input, output, saved, savings_pct, exec_ms) tuple.
    fn seeded_tracking_db(max_records: usize, rows: &[(i64, i64, i64, f64, i64)]) -> RtkTrackingDb {
        let tracking = RtkTrackingDb::new(max_records).expect("private tracking database");
        let connection = rusqlite::Connection::open(&tracking.path).expect("open tracking db");
        connection
            .execute_batch(
                "CREATE TABLE commands (
                    id INTEGER PRIMARY KEY,
                    input_tokens INTEGER NOT NULL,
                    output_tokens INTEGER NOT NULL,
                    saved_tokens INTEGER NOT NULL,
                    savings_pct REAL NOT NULL,
                    exec_time_ms INTEGER DEFAULT 0
                );",
            )
            .expect("create tracking table");
        for row in rows {
            connection
                .execute(
                    "INSERT INTO commands
                        (input_tokens, output_tokens, saved_tokens, savings_pct, exec_time_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![row.0, row.1, row.2, row.3, row.4],
                )
                .expect("seed tracking row");
        }
        tracking
    }

    fn finalize(tracking: RtkTrackingDb) -> Value {
        RtkExecutionPlan {
            command: "rtk rg needle".into(),
            metadata: projection_metadata(RtkMode::Auto, "rewritten", true),
            recall_db: None,
            tracking_db: Some(tracking),
            applied: true,
        }
        .finalize_metadata()
    }

    #[test]
    fn command_list_measurement_sums_each_rtk_invocation() {
        let tracking =
            seeded_tracking_db(2, &[(1000, 100, 900, 90.0, 40), (1000, 500, 500, 50.0, 2)]);
        let measurement = finalize(tracking)["measurement"].clone();

        assert_eq!(measurement["status"], "measured");
        assert_eq!(measurement["estimated_input_tokens"], 2000);
        assert_eq!(measurement["estimated_output_tokens"], 600);
        assert_eq!(measurement["estimated_saved_tokens"], 1400);
        assert_eq!(measurement["estimated_savings_percent"], 70.0);
        assert_eq!(measurement["rtk_execution_time_ms"], 42);
        assert_eq!(measurement["rtk_invocations"], 2);

        // More records than projected invocations cannot be attributed to this command.
        let tracking = seeded_tracking_db(1, &[(10, 5, 5, 50.0, 1), (10, 5, 5, 50.0, 1)]);
        assert_eq!(finalize(tracking)["measurement"]["status"], "unavailable");
    }

    #[test]
    fn finalized_metadata_reads_one_private_measurement_and_deletes_its_database() {
        let tracking = seeded_tracking_db(1, &[(1000, 100, 900, 90.0, 42)]);
        let tracking_directory = tracking
            .path
            .parent()
            .expect("tracking database parent")
            .to_path_buf();
        let metadata = finalize(tracking);

        assert_eq!(metadata["measurement"]["status"], "measured");
        assert_eq!(metadata["measurement"]["estimated_input_tokens"], 1000);
        assert_eq!(metadata["measurement"]["estimated_output_tokens"], 100);
        assert_eq!(metadata["measurement"]["estimated_saved_tokens"], 900);
        assert_eq!(metadata["measurement"]["estimated_savings_percent"], 90.0);
        assert_eq!(metadata["measurement"]["rtk_execution_time_ms"], 42);
        assert!(!tracking_directory.exists());
    }
}
