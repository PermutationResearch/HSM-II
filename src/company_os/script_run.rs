//! `company_script_run` trigger action — scheduled scripts with zero model calls.
//!
//! A trigger subscription with `action_type = "company_script_run"` runs an
//! operator-placed executable and posts its stdout to a Company OS broadcast
//! channel. No agent, no task, no model call: the script's stdout *is* the
//! message. Scheduling, manual run-now, and the watermark belong to
//! [`super::trigger_delivery`]; this module owns admission, execution, output
//! classification, delivery, and receipts.
//!
//! `action_payload`:
//! - `script` (required) — a bare file name inside `<script root>/<company_id>/`.
//! - `timeout_sec` — 1..=300, default 60. The whole process group is killed on expiry.
//! - `channel` — broadcast channel name, default `script-runs`.
//!
//! Output contract (the shape of Hermes Agent's no-agent cron):
//! - exit 0 + non-empty stdout → delivered verbatim (secret-redacted, capped);
//! - exit 0 + empty stdout → silent;
//! - exit 0 + a last line of `{"deliver": false}` (or Hermes' `{"wakeAgent": false}`)
//!   → silent; any other last-line control object is stripped before delivery;
//! - non-zero exit, timeout, or spawn failure → a failure alert in the same channel.
//!
//! Containment:
//! - Off unless the operator sets `HSM_SCRIPT_RUN_ENABLED=1`.
//! - Scripts resolve only inside `<root>/<company_id>/`, where root is
//!   `HSM_SCRIPT_RUN_DIR`, else `$HSMII_HOME/scripts`, else `~/.hsmii/scripts`.
//!   A tenant chooses among the scripts an operator placed for it; it can never
//!   name a path, an argument, or an interpreter. Symlinks are resolved before
//!   the containment check.
//! - The child gets a cleared environment (a fixed `PATH`, `HOME`, `LANG`, `TZ`,
//!   `TMPDIR`, plus `HSM_COMPANY_ID`, `HSM_TRIGGER_SUBSCRIPTION_ID`,
//!   `HSM_SCRIPT_RUN_ID`), so console credentials in the process environment do
//!   not leak into scripts. It still runs as the console's OS user: this is not
//!   a filesystem sandbox.
//! - Webhook-kind subscriptions are refused: unauthenticated ingress never runs
//!   host code.
//!
//! Receipts (`governance_events`, subject `trigger_subscription`):
//! `trigger_script_run_completed`, `trigger_script_run_failed`, and the
//! reason-coded `trigger_script_run_refused`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::agent_channel::{self, ChannelSpec, EnvelopeScope};
use super::work_package_governance::{redact_secret_text, with_governance};
use crate::harness::{run_owned_command, OwnedProcessError};

pub(crate) const ACTION_TYPE: &str = "company_script_run";
pub(crate) const COMPLETED_ACTION: &str = "trigger_script_run_completed";
pub(crate) const FAILED_ACTION: &str = "trigger_script_run_failed";
pub(crate) const REFUSED_ACTION: &str = "trigger_script_run_refused";

const ENABLE_ENV: &str = "HSM_SCRIPT_RUN_ENABLED";
const ROOT_ENV: &str = "HSM_SCRIPT_RUN_DIR";
const DEFAULT_TIMEOUT_SECS: u64 = 60;
const MAX_TIMEOUT_SECS: u64 = 300;
const OUTPUT_LIMIT_BYTES: usize = 64 * 1024;
/// Below the channel's 16 KiB body bound, leaving room for the alert framing.
const MAX_DELIVERED_CHARS: usize = 12_000;
const MAX_STDERR_CHARS: usize = 2_000;
const MAX_SCRIPT_NAME_CHARS: usize = 128;
const MAX_CHANNEL_NAME_CHARS: usize = 64;
const DEFAULT_CHANNEL: &str = "script-runs";
const SCRIPT_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin";
const PASSTHROUGH_ENV: [&str; 4] = ["HOME", "LANG", "TZ", "TMPDIR"];

pub(crate) fn is_script_run(action_type: &str) -> bool {
    action_type.trim().eq_ignore_ascii_case(ACTION_TYPE)
}

/// Operator-level switches, read from the environment in production and
/// passed explicitly by tests (process-global `setenv` races other threads).
#[derive(Clone, Debug, Default)]
pub(crate) struct ScriptRunConfig {
    pub enabled: bool,
    pub root: Option<PathBuf>,
}

impl ScriptRunConfig {
    pub(crate) fn from_env() -> Self {
        let enabled = std::env::var(ENABLE_ENV).is_ok_and(|v| v.trim() == "1");
        let non_empty = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let root = non_empty(ROOT_ENV)
            .map(PathBuf::from)
            .or_else(|| non_empty("HSMII_HOME").map(|home| PathBuf::from(home).join("scripts")))
            .or_else(|| dirs::home_dir().map(|home| home.join(".hsmii").join("scripts")));
        Self { enabled, root }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScriptRunSpec {
    pub script: String,
    pub timeout: Duration,
    pub channel: String,
}

/// Parse and validate `action_payload`. Shared by subscription creation (so a
/// bad spec is a 400, not a silent schedule of refusals) and by every run.
pub(crate) fn parse_spec(action_payload: &Value) -> Result<ScriptRunSpec, String> {
    let script = action_payload
        .get("script")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    validate_script_name(script)?;
    let timeout_secs = match action_payload.get("timeout_sec") {
        None | Some(Value::Null) => DEFAULT_TIMEOUT_SECS,
        Some(value) => value
            .as_u64()
            .filter(|secs| (1..=MAX_TIMEOUT_SECS).contains(secs))
            .ok_or_else(|| {
                format!(
                    "action_payload.timeout_sec must be an integer from 1 to {MAX_TIMEOUT_SECS}"
                )
            })?,
    };
    let channel = match action_payload.get("channel") {
        None | Some(Value::Null) => DEFAULT_CHANNEL.to_string(),
        Some(value) => {
            let channel = value.as_str().map(str::trim).unwrap_or("");
            validate_channel_name(channel)?;
            channel.to_string()
        }
    };
    Ok(ScriptRunSpec {
        script: script.to_string(),
        timeout: Duration::from_secs(timeout_secs),
        channel,
    })
}

/// A script is a bare file name: no separators, no arguments, no dot-files
/// (which also excludes `.` and `..`).
pub(crate) fn validate_script_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("action_payload.script is required".into());
    }
    if name.chars().count() > MAX_SCRIPT_NAME_CHARS {
        return Err(format!(
            "action_payload.script exceeds {MAX_SCRIPT_NAME_CHARS} characters"
        ));
    }
    if name.starts_with('.') {
        return Err("action_payload.script must not start with '.'".into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(
            "action_payload.script must be a bare file name of ASCII letters, digits, '_', '-', '.' (no paths or arguments)"
                .into(),
        );
    }
    Ok(())
}

fn validate_channel_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > MAX_CHANNEL_NAME_CHARS {
        return Err(format!(
            "action_payload.channel must be 1 to {MAX_CHANNEL_NAME_CHARS} characters"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(
            "action_payload.channel may contain only ASCII letters, digits, '_', '-', '.'".into(),
        );
    }
    Ok(())
}

static IN_FLIGHT: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Per-subscription in-process run lock: a slow script is never started a
/// second time while its previous run is still executing. Cross-process
/// double-fire is prevented separately by the scheduled watermark claim.
pub(crate) struct InFlight(Uuid);

impl InFlight {
    pub(crate) fn acquire(subscription_id: Uuid) -> Option<Self> {
        let mut running = IN_FLIGHT.lock().unwrap_or_else(|p| p.into_inner());
        running
            .insert(subscription_id)
            .then_some(Self(subscription_id))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut running = IN_FLIGHT.lock().unwrap_or_else(|p| p.into_inner());
        running.remove(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub reason_code: &'static str,
    pub detail: String,
}

fn refusal(reason_code: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal {
        reason_code,
        detail: detail.into(),
    }
}

/// Resolve `script` inside the company's directory. Returns
/// `(company_dir, script_path)`, both canonical. Refusal details never carry
/// absolute host paths; those go to the operator log only.
pub(crate) fn resolve_script(
    root: &Path,
    company_id: Uuid,
    script: &str,
) -> Result<(PathBuf, PathBuf), Refusal> {
    let company_dir = root.join(company_id.to_string());
    let company_dir = std::fs::canonicalize(&company_dir).map_err(|error| {
        tracing::warn!(
            target: "hsm_script_run",
            dir = %company_dir.display(),
            %error,
            "company script directory is unavailable"
        );
        refusal(
            "script_dir_missing",
            "the operator has not provisioned a script directory for this company",
        )
    })?;
    let script_path = std::fs::canonicalize(company_dir.join(script)).map_err(|_| {
        refusal(
            "script_not_found",
            format!("script {script:?} was not found"),
        )
    })?;
    if !script_path.starts_with(&company_dir) {
        return Err(refusal(
            "script_outside_company_dir",
            format!("script {script:?} resolves outside this company's script directory"),
        ));
    }
    let metadata = std::fs::metadata(&script_path).map_err(|_| {
        refusal(
            "script_not_found",
            format!("script {script:?} was not found"),
        )
    })?;
    if !metadata.is_file() {
        return Err(refusal(
            "script_not_a_file",
            format!("script {script:?} is not a regular file"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(refusal(
                "script_not_executable",
                format!("script {script:?} is not executable"),
            ));
        }
    }
    Ok((company_dir, script_path))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ScriptOutcome {
    Deliver {
        text: String,
        truncated: bool,
    },
    Silent {
        reason: &'static str,
    },
    Failed {
        reason_code: &'static str,
        detail: String,
    },
}

/// Map a finished process to the output contract. Pure, so the contract is
/// testable without spawning anything.
pub(crate) fn classify(
    result: &Result<(String, String, i32), OwnedProcessError>,
    timeout: Duration,
) -> ScriptOutcome {
    match result {
        Err(OwnedProcessError::TimedOut) => ScriptOutcome::Failed {
            reason_code: "timeout",
            detail: format!(
                "script exceeded its {}s timeout and was killed",
                timeout.as_secs()
            ),
        },
        Err(OwnedProcessError::Spawn(error)) => ScriptOutcome::Failed {
            reason_code: "spawn_failed",
            detail: error.clone(),
        },
        Err(other) => ScriptOutcome::Failed {
            reason_code: "process_error",
            detail: other.to_string(),
        },
        Ok((_, stderr, code)) if *code != 0 => {
            let mut detail = if *code < 0 {
                "script was killed by a signal".to_string()
            } else {
                format!("script exited with code {code}")
            };
            let tail = tail_chars(stderr.trim(), MAX_STDERR_CHARS);
            if !tail.is_empty() {
                detail.push_str("\n\nstderr (tail):\n");
                detail.push_str(&tail);
            }
            ScriptOutcome::Failed {
                reason_code: "nonzero_exit",
                detail,
            }
        }
        Ok((stdout, _, _)) => classify_stdout(stdout),
    }
}

fn classify_stdout(stdout: &str) -> ScriptOutcome {
    let limit_hit = stdout.len() >= OUTPUT_LIMIT_BYTES;
    let (body, control) = split_control_line(stdout.trim_end());
    if let Some(control) = control {
        let opted_out = ["deliver", "wakeAgent"]
            .iter()
            .any(|key| control.get(*key) == Some(&Value::Bool(false)));
        if opted_out {
            return ScriptOutcome::Silent {
                reason: "script_opted_out",
            };
        }
    }
    let body = body.trim();
    if body.is_empty() {
        return ScriptOutcome::Silent {
            reason: "empty_stdout",
        };
    }
    let char_count = body.chars().count();
    ScriptOutcome::Deliver {
        text: body.chars().take(MAX_DELIVERED_CHARS).collect(),
        truncated: limit_hit || char_count > MAX_DELIVERED_CHARS,
    }
}

/// Split off a last line that is a JSON control object (`deliver` or
/// `wakeAgent` key). Anything else on the last line is ordinary output.
fn split_control_line(text: &str) -> (&str, Option<Value>) {
    let (head, last) = match text.rfind('\n') {
        Some(index) => (&text[..index], &text[index + 1..]),
        None => ("", text),
    };
    let control = serde_json::from_str::<Value>(last.trim())
        .ok()
        .filter(|value| {
            value
                .as_object()
                .is_some_and(|o| o.contains_key("deliver") || o.contains_key("wakeAgent"))
        });
    match control {
        Some(control) => (head, Some(control)),
        None => (text, None),
    }
}

fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(max)).collect()
}

/// Who asked for this run: the scheduler (`trigger_worker`, no governance
/// context) or an authenticated manual caller.
pub(crate) struct ScriptRunRequest<'a> {
    pub company_id: Uuid,
    pub subscription_id: Uuid,
    pub trigger_kind: &'a str,
    pub action_payload: &'a Value,
    pub previous_error: Option<&'a str>,
    pub actor: &'a str,
    pub governance: Option<&'a Value>,
}

/// `outcome` uses the delivery-log vocabulary: `success`, `error`, `skipped`.
#[derive(Debug)]
pub(crate) struct ScriptRunResult {
    pub outcome: &'static str,
    pub detail: Value,
}

/// Admit, execute, deliver, and receipt one run. The caller holds the
/// [`InFlight`] guard and has already claimed the watermark.
pub(crate) async fn run(
    pool: &PgPool,
    config: &ScriptRunConfig,
    request: &ScriptRunRequest<'_>,
) -> ScriptRunResult {
    let admitted = admit(config, request);
    let (spec, company_dir, script_path) = match admitted {
        Ok(admitted) => admitted,
        Err(refused) => return refuse(pool, request, refused).await,
    };

    let run_id = Uuid::new_v4();
    let mut command = tokio::process::Command::new(&script_path);
    command
        .current_dir(&company_dir)
        .env_clear()
        .env("PATH", SCRIPT_PATH)
        .env("HSM_COMPANY_ID", request.company_id.to_string())
        .env(
            "HSM_TRIGGER_SUBSCRIPTION_ID",
            request.subscription_id.to_string(),
        )
        .env("HSM_SCRIPT_RUN_ID", run_id.to_string());
    for key in PASSTHROUGH_ENV {
        if let Ok(value) = std::env::var(key) {
            command.env(key, value);
        }
    }

    let started = Instant::now();
    let result = run_owned_command(command, spec.timeout, OUTPUT_LIMIT_BYTES).await;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let stdout_bytes = result.as_ref().map(|(out, _, _)| out.len()).unwrap_or(0);
    let exit_code = result.as_ref().ok().map(|(_, _, code)| *code);
    let outcome = classify(&result, spec.timeout);

    let sender = format!("script-run:{}", spec.script);
    let idempotency_key = format!("script-run:{}:{run_id}", request.subscription_id);
    let mut detail = json!({
        "run_id": run_id,
        "script": spec.script,
        "channel": spec.channel,
        "trigger_kind": request.trigger_kind,
        "exit_code": exit_code,
        "duration_ms": duration_ms,
        "stdout_bytes": stdout_bytes,
    });

    let (receipt_action, severity, result_outcome, last_error) = match outcome {
        ScriptOutcome::Deliver { text, truncated } => {
            let mut body = redact_secret_text(&text);
            if truncated {
                body.push_str("\n\n[output truncated]");
            }
            detail["truncated"] = json!(truncated);
            match post_to_channel(
                pool,
                request.company_id,
                &spec.channel,
                &sender,
                &idempotency_key,
                &body,
            )
            .await
            {
                Ok((channel_id, message_id)) => {
                    detail["delivered"] = json!(true);
                    detail["channel_id"] = json!(channel_id);
                    detail["message_id"] = json!(message_id);
                    (COMPLETED_ACTION, "info", "success", None)
                }
                Err(error) => {
                    detail["delivered"] = json!(false);
                    detail["reason_code"] = json!("delivery_failed");
                    detail["error"] = json!(error);
                    (
                        FAILED_ACTION,
                        "warn",
                        "error",
                        Some(format!("script output delivery failed: {error}")),
                    )
                }
            }
        }
        ScriptOutcome::Silent { reason } => {
            detail["delivered"] = json!(false);
            detail["silent_reason"] = json!(reason);
            (COMPLETED_ACTION, "info", "success", None)
        }
        ScriptOutcome::Failed {
            reason_code,
            detail: failure,
        } => {
            let failure = redact_secret_text(&failure);
            let alert = format!("Script `{}` failed ({reason_code}): {failure}", spec.script);
            let alert: String = alert.chars().take(MAX_DELIVERED_CHARS).collect();
            detail["reason_code"] = json!(reason_code);
            detail["error"] = json!(failure);
            match post_to_channel(
                pool,
                request.company_id,
                &spec.channel,
                &sender,
                &idempotency_key,
                &alert,
            )
            .await
            {
                Ok((channel_id, message_id)) => {
                    detail["alert_delivered"] = json!(true);
                    detail["channel_id"] = json!(channel_id);
                    detail["message_id"] = json!(message_id);
                }
                Err(error) => {
                    detail["alert_delivered"] = json!(false);
                    detail["alert_error"] = json!(error);
                }
            }
            let summary = failure.lines().next().unwrap_or("").to_string();
            (
                FAILED_ACTION,
                "warn",
                "error",
                Some(format!("script run failed ({reason_code}): {summary}")),
            )
        }
    };

    record_receipt(pool, request, receipt_action, severity, detail.clone()).await;
    record_last_error(pool, request.subscription_id, last_error.as_deref()).await;
    tracing::info!(
        target: "hsm_script_run",
        subscription_id = %request.subscription_id,
        company_id = %request.company_id,
        %run_id,
        outcome = result_outcome,
        duration_ms,
        "script run finished"
    );
    ScriptRunResult {
        outcome: result_outcome,
        detail,
    }
}

fn admit(
    config: &ScriptRunConfig,
    request: &ScriptRunRequest<'_>,
) -> Result<(ScriptRunSpec, PathBuf, PathBuf), Refusal> {
    if !config.enabled {
        return Err(refusal(
            "script_runs_disabled",
            format!("script runs are disabled on this host; the operator must set {ENABLE_ENV}=1"),
        ));
    }
    if request.trigger_kind == "webhook" {
        return Err(refusal(
            "webhook_trigger_not_allowed",
            "script runs cannot be started from webhook ingress",
        ));
    }
    let spec = parse_spec(request.action_payload)
        .map_err(|error| refusal("invalid_script_spec", error))?;
    let Some(root) = config.root.as_deref() else {
        return Err(refusal(
            "script_root_unavailable",
            "no script root is configured and no home directory was found",
        ));
    };
    let (company_dir, script_path) = resolve_script(root, request.company_id, &spec.script)?;
    Ok((spec, company_dir, script_path))
}

/// Refusals are receipted, except that an unchanged refusal on a scheduled
/// row is not re-receipted every occurrence: the row's `last_error` already
/// carries it, and editing the subscription changes the fingerprint.
async fn refuse(
    pool: &PgPool,
    request: &ScriptRunRequest<'_>,
    refused: Refusal,
) -> ScriptRunResult {
    let message = format!(
        "script run refused ({}): {}",
        refused.reason_code, refused.detail
    );
    let detail = json!({
        "reason": "script_run_refused",
        "reason_code": refused.reason_code,
        "detail": refused.detail,
    });
    let repeated = request.governance.is_none() && request.previous_error == Some(message.as_str());
    if !repeated {
        record_receipt(pool, request, REFUSED_ACTION, "warn", detail.clone()).await;
        record_last_error(pool, request.subscription_id, Some(&message)).await;
    }
    tracing::warn!(
        target: "hsm_script_run",
        subscription_id = %request.subscription_id,
        company_id = %request.company_id,
        reason_code = refused.reason_code,
        "{message}"
    );
    ScriptRunResult {
        outcome: "skipped",
        detail,
    }
}

async fn post_to_channel(
    pool: &PgPool,
    company_id: Uuid,
    channel: &str,
    sender: &str,
    idempotency_key: &str,
    body: &str,
) -> Result<(Uuid, Uuid), String> {
    let channel = agent_channel::ensure_channel(
        pool,
        company_id,
        &ChannelSpec::Broadcast(channel.to_string()),
        sender,
    )
    .await
    .map_err(|error| error.to_string())?;
    let (message, _) = agent_channel::send_message(
        pool,
        company_id,
        channel.id,
        sender,
        idempotency_key,
        body,
        json!([]),
        &EnvelopeScope::default(),
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok((channel.id, message.id))
}

/// A receipt is evidence, not control flow: a failed append is logged and
/// never changes the run's outcome.
async fn record_receipt(
    pool: &PgPool,
    request: &ScriptRunRequest<'_>,
    action: &str,
    severity: &str,
    payload: Value,
) {
    let payload = match request.governance {
        Some(governance) => with_governance(payload, governance),
        None => payload,
    };
    let appended: Result<(), sqlx::Error> = async {
        let mut tx = pool.begin().await?;
        super::system_receipts::insert_tx(
            &mut tx,
            request.company_id,
            request.actor,
            action,
            "trigger_subscription",
            &request.subscription_id.to_string(),
            payload,
            severity,
        )
        .await?;
        tx.commit().await
    }
    .await;
    if let Err(error) = appended {
        tracing::warn!(
            target: "hsm_script_run",
            subscription_id = %request.subscription_id,
            %action,
            %error,
            "script run receipt append failed"
        );
    }
}

async fn record_last_error(pool: &PgPool, subscription_id: Uuid, last_error: Option<&str>) {
    let updated = sqlx::query(
        r#"UPDATE company_trigger_subscriptions
           SET last_error = $2, updated_at = now()
           WHERE id = $1"#,
    )
    .bind(subscription_id)
    .bind(last_error)
    .execute(pool)
    .await;
    if let Err(error) = updated {
        tracing::warn!(
            target: "hsm_script_run",
            %subscription_id,
            %error,
            "script run last_error update failed"
        );
    }
}

#[cfg(test)]
mod tests;
