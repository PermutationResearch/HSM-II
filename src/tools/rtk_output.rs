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
}

impl RtkTrackingDb {
    fn new() -> Result<Self, std::io::Error> {
        let directory = tempfile::Builder::new()
            .prefix("company-os-rtk-measurement-")
            .tempdir()?;
        let path = directory.path().join("history.db");
        Ok(Self {
            _directory: directory,
            path,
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
        if record_count != 1 {
            return unavailable();
        }
        let Ok((input_tokens, output_tokens, saved_tokens, savings_percent, execution_time_ms)) =
            connection.query_row(
                "SELECT input_tokens, output_tokens, saved_tokens, savings_pct, exec_time_ms FROM commands LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, f64>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
        else {
            return unavailable();
        };
        if input_tokens < 0
            || output_tokens < 0
            || saved_tokens < 0
            || execution_time_ms < 0
            || !savings_percent.is_finite()
            || !(0.0..=100.0).contains(&savings_percent)
        {
            return unavailable();
        }
        json!({
            "status": "measured",
            "source": "rtk_private_history",
            "estimated_input_tokens": input_tokens,
            "estimated_output_tokens": output_tokens,
            "estimated_saved_tokens": saved_tokens,
            "estimated_savings_percent": savings_percent,
            "rtk_execution_time_ms": execution_time_ms,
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
    if let Err(error) = validate_bash_command(original, BashPolicy::Strict) {
        if config.mode == RtkMode::Required {
            return Err(required_error(config, "ineligible", error));
        }
        return Ok(RtkExecutionPlan::original(original, config, "ineligible"));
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

    let (stdout, stderr, exit_code) =
        match crate::harness::run_owned_command(rewrite, REWRITE_TIMEOUT, REWRITE_OUTPUT_LIMIT)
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
    let command = match bind_configured_binary(rewritten, &config.binary) {
        Ok(command) => command,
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

    let tracking_db = match RtkTrackingDb::new() {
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

    Ok(RtkExecutionPlan {
        command,
        metadata: projection_metadata(config.mode, "rewritten", true),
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

    #[tokio::test]
    async fn projection_never_rewrites_compound_shell_commands() {
        let (_temp, binary) = fake_rtk("printf 'rtk git status'");
        let plan = prepare_with_config(
            "git status && cargo test",
            None,
            &config(RtkMode::Auto, binary),
        )
        .await
        .expect("fallback plan");

        assert!(!plan.applied);
        assert_eq!(plan.metadata["status"], "ineligible");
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

    #[test]
    fn finalized_metadata_reads_one_private_measurement_and_deletes_its_database() {
        let tracking = RtkTrackingDb::new().expect("private tracking database");
        let tracking_directory = tracking
            .path
            .parent()
            .expect("tracking database parent")
            .to_path_buf();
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
                );
                INSERT INTO commands
                    (input_tokens, output_tokens, saved_tokens, savings_pct, exec_time_ms)
                VALUES (1000, 100, 900, 90.0, 42);",
            )
            .expect("seed tracking db");
        drop(connection);

        let plan = RtkExecutionPlan {
            command: "rtk rg needle".into(),
            metadata: projection_metadata(RtkMode::Auto, "rewritten", true),
            recall_db: None,
            tracking_db: Some(tracking),
            applied: true,
        };
        let metadata = plan.finalize_metadata();

        assert_eq!(metadata["measurement"]["status"], "measured");
        assert_eq!(metadata["measurement"]["estimated_input_tokens"], 1000);
        assert_eq!(metadata["measurement"]["estimated_output_tokens"], 100);
        assert_eq!(metadata["measurement"]["estimated_saved_tokens"], 900);
        assert_eq!(metadata["measurement"]["estimated_savings_percent"], 90.0);
        assert_eq!(metadata["measurement"]["rtk_execution_time_ms"], 42);
        assert!(!tracking_directory.exists());
    }
}
