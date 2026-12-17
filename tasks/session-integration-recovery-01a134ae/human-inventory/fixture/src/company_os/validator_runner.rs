use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const VALIDATOR_INVOCATION_SCHEMA: &str = "hsm.company_os.validator_invocation.v1";
pub const VALIDATOR_RECEIPT_SCHEMA: &str = "hsm.company_os.validator_receipt.v1";
const MAX_LABEL_BYTES: usize = 256;
const MAX_ARG_BYTES: usize = 8 * 1024;
const MAX_ARGS: usize = 256;
const MAX_CWD_BYTES: usize = 4096;
const MAX_ENV_KEYS: usize = 128;
const MAX_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ValidatorInvocation {
    pub schema: String,
    pub label: String,
    pub argv: Vec<String>,
    pub cwd: String,
    /// Values are used only by the process adapter. The canonical identity
    /// intentionally fingerprints environment names, never their values.
    pub environment: BTreeMap<String, String>,
    pub timeout_ms: u64,
    pub output_limit_bytes: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ValidatorOutcome {
    Passed,
    Failed,
    TimedOut,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ValidatorExecutionReceipt {
    pub schema: String,
    pub invocation_digest: String,
    pub outcome: ValidatorOutcome,
    pub exit_code: Option<i32>,
    pub output_digest: String,
    pub output_bytes: usize,
    pub process_group_reaped: bool,
}

#[derive(Debug)]
pub enum ValidatorRunnerError {
    InvalidInvocation(String),
}

impl std::fmt::Display for ValidatorRunnerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInvocation(error) => {
                write!(formatter, "invalid validator invocation: {error}")
            }
        }
    }
}

impl std::error::Error for ValidatorRunnerError {}

impl ValidatorInvocation {
    pub fn validate(&self) -> Result<(), ValidatorRunnerError> {
        if self.schema != VALIDATOR_INVOCATION_SCHEMA {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "unsupported schema".into(),
            ));
        }
        if self.label.trim().is_empty() || self.label.len() > MAX_LABEL_BYTES {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "label must be non-empty and bounded".into(),
            ));
        }
        if self.argv.is_empty() || self.argv.len() > MAX_ARGS {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "argv must contain between one and 256 arguments".into(),
            ));
        }
        for argument in &self.argv {
            if argument.is_empty() || argument.len() > MAX_ARG_BYTES {
                return Err(ValidatorRunnerError::InvalidInvocation(
                    "argv arguments must be non-empty and bounded".into(),
                ));
            }
            if argument.chars().any(char::is_control)
                || ["|", "||", "&", "&&", ";", ">", "<", "\n"].contains(&argument.as_str())
            {
                return Err(ValidatorRunnerError::InvalidInvocation(
                    "argv contains a shell operator".into(),
                ));
            }
        }
        let executable = std::path::Path::new(&self.argv[0])
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if ["sh", "bash", "zsh", "fish", "cmd", "powershell"].contains(&executable) {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "shell interpreters are not canonical validators".into(),
            ));
        }
        if self.cwd.trim().is_empty() || self.cwd.len() > MAX_CWD_BYTES {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "cwd must be non-empty and bounded".into(),
            ));
        }
        if self.environment.len() > MAX_ENV_KEYS
            || self.environment.keys().any(|key| {
                key.is_empty()
                    || key.len() > 128
                    || key.chars().any(char::is_control)
                    || !key.bytes().enumerate().all(|(index, byte)| {
                        byte == b'_'
                            || byte.is_ascii_alphanumeric() && index > 0
                            || byte.is_ascii_alphabetic() && index == 0
                    })
            })
        {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "environment keys are invalid or unbounded".into(),
            ));
        }
        if self.timeout_ms == 0 || self.timeout_ms > MAX_TIMEOUT_MS {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "timeout_ms is outside the allowed range".into(),
            ));
        }
        if self.output_limit_bytes == 0 || self.output_limit_bytes > MAX_OUTPUT_BYTES {
            return Err(ValidatorRunnerError::InvalidInvocation(
                "output_limit_bytes is outside the allowed range".into(),
            ));
        }
        Ok(())
    }

    // No caller or test computes an invocation digest yet.
    #[allow(dead_code)]
    pub fn digest(&self) -> Result<String, ValidatorRunnerError> {
        self.validate()?;
        let canonical = serde_json::json!({
            "schema": self.schema,
            "label": self.label,
            "argv": self.argv,
            "cwd": self.cwd,
            "environment_keys": canonical_environment_keys(&self.environment),
            "timeout_ms": self.timeout_ms,
            "output_limit_bytes": self.output_limit_bytes,
        });
        let bytes = serde_json::to_vec(&canonical).map_err(|error| {
            ValidatorRunnerError::InvalidInvocation(format!("cannot serialize identity: {error}"))
        })?;
        Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
    }
}

/// Return a canonical, secret-free environment identity.
pub fn canonical_environment_keys(environment: &BTreeMap<String, String>) -> String {
    serde_json::to_string(&environment.keys().collect::<Vec<_>>())
        .expect("environment keys serialize")
}

// Process execution deliberately does not live in this module. A validator
// must be a fixed, named ToolRegistry operation so sandboxing, approval,
// cancellation, and refusal receipts are enforced at the canonical boundary.
// This module only defines the invocation identity and durable receipt shape.

/// Persist the typed execution receipt in the caller's already-authorized
/// transaction. The event is intentionally separate from reusable proof
/// publication: proof reuse remains owned by `validation_broker`, while this
/// receipt records the process-level evidence and its exact invocation.
/// No ToolRegistry operation records receipts yet, so nothing calls this.
#[allow(dead_code)]
pub async fn record_validator_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Option<Uuid>,
    actor: &str,
    receipt: &ValidatorExecutionReceipt,
    governance: serde_json::Value,
) -> Result<Uuid, sqlx::Error> {
    let payload = serde_json::json!({
        "schema": VALIDATOR_RECEIPT_SCHEMA,
        "receipt": receipt,
        "governance": governance,
    });
    sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, 'validator.execution.receipt', $3, $4, $5, 'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(if task_id.is_some() {
        "task"
    } else {
        "validator"
    })
    .bind(task_id.map_or_else(|| receipt.invocation_digest.clone(), |id| id.to_string()))
    .bind(SqlxJson(payload))
    .fetch_one(&mut **tx)
    .await
}

#[cfg(test)]
mod tests {
    use super::{
        canonical_environment_keys, ValidatorExecutionReceipt, ValidatorInvocation,
        ValidatorOutcome,
    };
    use std::collections::BTreeMap;

    fn invocation() -> ValidatorInvocation {
        ValidatorInvocation {
            schema: "hsm.company_os.validator_invocation.v1".into(),
            label: "unit-test".into(),
            argv: vec!["sh".into(), "-c".into(), "printf ok".into()],
            cwd: "/tmp/company-os-test".into(),
            environment: BTreeMap::from([
                ("DATABASE_URL".into(), "secret-a".into()),
                ("RUST_BACKTRACE".into(), "1".into()),
            ]),
            timeout_ms: 5_000,
            output_limit_bytes: 4_096,
        }
    }

    #[test]
    fn invocation_rejects_shell_composition_tokens() {
        let mut value = invocation();
        value.argv = vec!["cargo".into(), "test".into(), "&&".into(), "rm".into()];

        let error = value
            .validate()
            .expect_err("shell composition must be refused");

        assert!(error.to_string().contains("shell operator"));
    }

    #[test]
    fn canonical_environment_digest_contains_keys_but_not_values() {
        let first = canonical_environment_keys(&invocation().environment);
        let mut changed = invocation();
        changed
            .environment
            .insert("DATABASE_URL".into(), "secret-b".into());
        let second = canonical_environment_keys(&changed.environment);

        assert_eq!(first, second);
        assert!(!first.contains("secret-a"));
        assert!(!first.contains("secret-b"));
    }

    #[test]
    fn receipt_is_typed_and_serializable() {
        let receipt = ValidatorExecutionReceipt {
            schema: "hsm.company_os.validator_receipt.v1".into(),
            invocation_digest: "sha256:abc".into(),
            outcome: ValidatorOutcome::Passed,
            exit_code: Some(0),
            output_digest: "sha256:def".into(),
            output_bytes: 2,
            process_group_reaped: true,
        };

        let json = serde_json::to_value(&receipt).expect("receipt serializes");

        assert_eq!(json["schema"], "hsm.company_os.validator_receipt.v1");
        assert_eq!(json["outcome"], "passed");
        assert_eq!(json["process_group_reaped"], true);
    }
}
