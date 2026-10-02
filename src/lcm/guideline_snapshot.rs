//! Versioned file bridge for company-scoped learned compaction guidelines.
//!
//! Company OS owns the Postgres lifecycle for learned rules while the LCM host
//! deliberately has no database connection. This module is the narrow process
//! boundary between them: Company OS atomically publishes a canonical snapshot
//! and the LCM host verifies the company binding and digest before accepting it.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::semantic_quality::{GuidelineRule, MarkerKind};

pub const GUIDELINE_SNAPSHOT_PATH_ENV: &str = "HSM_LCM_GUIDELINE_SNAPSHOT_PATH";
pub const GUIDELINE_COMPANY_ID_ENV: &str = "HSM_LCM_GUIDELINE_COMPANY_ID";

const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const MAX_SNAPSHOT_BYTES: u64 = 2 * 1024 * 1024;
const MIN_RULE_PATTERN_CHARS: usize = 3;

#[derive(Debug, Serialize)]
struct DigestPayload<'a> {
    schema_version: u32,
    company_id: Uuid,
    rules: &'a [GuidelineRule],
}

#[derive(Debug, Serialize, Deserialize)]
struct GuidelineSnapshot {
    schema_version: u32,
    company_id: Uuid,
    rules: Vec<GuidelineRule>,
    sha256: String,
}

/// Configured snapshot target. Both variables are required together; a
/// half-configured bridge is an error rather than a silent empty-rule fallback.
pub fn configured_target() -> anyhow::Result<Option<(PathBuf, Uuid)>> {
    let path = std::env::var_os(GUIDELINE_SNAPSHOT_PATH_ENV);
    let company = std::env::var_os(GUIDELINE_COMPANY_ID_ENV);
    match (path, company) {
        (None, None) => Ok(None),
        (Some(path), Some(company)) => {
            let path = PathBuf::from(path);
            if path.as_os_str().is_empty() {
                anyhow::bail!("{GUIDELINE_SNAPSHOT_PATH_ENV} must not be empty");
            }
            let company = company
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("{GUIDELINE_COMPANY_ID_ENV} is not UTF-8"))?
                .parse::<Uuid>()
                .map_err(|error| anyhow::anyhow!("invalid {GUIDELINE_COMPANY_ID_ENV}: {error}"))?;
            Ok(Some((path, company)))
        }
        (Some(_), None) => anyhow::bail!(
            "{GUIDELINE_COMPANY_ID_ENV} is required with {GUIDELINE_SNAPSHOT_PATH_ENV}"
        ),
        (None, Some(_)) => anyhow::bail!(
            "{GUIDELINE_SNAPSHOT_PATH_ENV} is required with {GUIDELINE_COMPANY_ID_ENV}"
        ),
    }
}

/// Load the configured company snapshot for the LCM host. `None` means the
/// bridge is deliberately disabled; configured-but-invalid snapshots error.
pub fn load_configured_rules() -> anyhow::Result<Option<Vec<GuidelineRule>>> {
    let Some((path, company_id)) = configured_target()? else {
        return Ok(None);
    };
    load_snapshot(&path, company_id).map(Some)
}

/// Read and verify a snapshot for one expected company.
pub fn load_snapshot(path: &Path, expected_company_id: Uuid) -> anyhow::Result<Vec<GuidelineRule>> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| anyhow::anyhow!("read guideline snapshot {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        anyhow::bail!(
            "guideline snapshot {} is not a regular file",
            path.display()
        );
    }
    if metadata.len() > MAX_SNAPSHOT_BYTES {
        anyhow::bail!(
            "guideline snapshot {} exceeds {MAX_SNAPSHOT_BYTES} bytes",
            path.display()
        );
    }
    let bytes = fs::read(path)?;
    let snapshot: GuidelineSnapshot = serde_json::from_slice(&bytes)
        .map_err(|error| anyhow::anyhow!("parse guideline snapshot {}: {error}", path.display()))?;
    if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
        anyhow::bail!(
            "unsupported guideline snapshot schema version {}",
            snapshot.schema_version
        );
    }
    if snapshot.company_id != expected_company_id {
        anyhow::bail!(
            "guideline snapshot company {} does not match configured company {}",
            snapshot.company_id,
            expected_company_id
        );
    }
    validate_rules(&snapshot.rules)?;
    let canonical = canonical_rules(snapshot.rules.clone())?;
    if canonical != snapshot.rules {
        anyhow::bail!("guideline snapshot rules are not canonically ordered and unique");
    }
    let expected_digest = digest(
        snapshot.schema_version,
        snapshot.company_id,
        &snapshot.rules,
    )?;
    if snapshot.sha256.len() != 64
        || !snapshot.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !snapshot.sha256.eq_ignore_ascii_case(&expected_digest)
    {
        anyhow::bail!("guideline snapshot digest mismatch");
    }
    Ok(snapshot.rules)
}

/// Atomically publish a canonical snapshot for one company.
pub fn write_snapshot(
    path: &Path,
    company_id: Uuid,
    rules: &[GuidelineRule],
) -> anyhow::Result<()> {
    let rules = canonical_rules(rules.to_vec())?;
    let snapshot = GuidelineSnapshot {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        company_id,
        sha256: digest(SNAPSHOT_SCHEMA_VERSION, company_id, &rules)?,
        rules,
    };
    let bytes = serde_json::to_vec_pretty(&snapshot)?;
    if bytes.len() as u64 > MAX_SNAPSHOT_BYTES {
        anyhow::bail!("serialized guideline snapshot exceeds {MAX_SNAPSHOT_BYTES} bytes");
    }

    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            anyhow::bail!(
                "guideline snapshot {} is not a regular file",
                path.display()
            );
        }
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let parent_metadata = fs::symlink_metadata(parent)?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.file_type().is_dir() {
        anyhow::bail!(
            "guideline snapshot parent {} is not a real directory",
            parent.display()
        );
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow::anyhow!("guideline snapshot path has no UTF-8 file name"))?;
    let nonce = format!(
        "{}.{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let temporary = parent.join(format!(".{file_name}.{nonce}.tmp"));
    let write_result = (|| -> anyhow::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}

fn validate_rules(rules: &[GuidelineRule]) -> anyhow::Result<()> {
    for rule in rules {
        if rule.pattern.trim() != rule.pattern
            || rule.pattern.chars().count() < MIN_RULE_PATTERN_CHARS
        {
            anyhow::bail!("guideline rule contains an invalid pattern");
        }
        if !serde_json::to_value(rule.kind)?.is_string() {
            anyhow::bail!("guideline marker kind is not string-encoded");
        }
    }
    Ok(())
}

fn canonical_rules(mut rules: Vec<GuidelineRule>) -> anyhow::Result<Vec<GuidelineRule>> {
    validate_rules(&rules)?;
    rules.sort_by(|left, right| rule_key(left).cmp(&rule_key(right)));
    rules.dedup_by(|left, right| left == right);
    Ok(rules)
}

fn rule_key(rule: &GuidelineRule) -> (String, &str) {
    let kind = match rule.kind {
        MarkerKind::TaskObjective => "task_objective",
        MarkerKind::FileReference => "file_reference",
        MarkerKind::HashlineAnchor => "hashline_anchor",
        MarkerKind::Decision => "decision",
        MarkerKind::Constraint => "constraint",
        MarkerKind::ToolResult => "tool_result",
        MarkerKind::GovernanceReceipt => "governance_receipt",
        MarkerKind::Approval => "approval",
        MarkerKind::HandoffFact => "handoff_fact",
        MarkerKind::Interruption => "interruption",
        MarkerKind::TruncationReceipt => "truncation_receipt",
    };
    (kind.to_string(), rule.pattern.as_str())
}

fn digest(
    schema_version: u32,
    company_id: Uuid,
    rules: &[GuidelineRule],
) -> anyhow::Result<String> {
    let payload = serde_json::to_vec(&DigestPayload {
        schema_version,
        company_id,
        rules,
    })?;
    Ok(format!("{:x}", Sha256::digest(payload)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str) -> GuidelineRule {
        GuidelineRule {
            kind: MarkerKind::Constraint,
            pattern: pattern.to_string(),
        }
    }

    #[test]
    fn snapshot_round_trip_is_company_bound_canonical_and_tamper_evident() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guidelines.json");
        let company_id = Uuid::new_v4();
        write_snapshot(
            &path,
            company_id,
            &[rule("postgres"), rule("broker"), rule("postgres")],
        )
        .unwrap();

        let loaded = load_snapshot(&path, company_id).unwrap();
        assert_eq!(loaded, vec![rule("broker"), rule("postgres")]);
        assert!(load_snapshot(&path, Uuid::new_v4()).is_err());

        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["rules"][0]["pattern"] = serde_json::json!("tampered");
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        assert!(load_snapshot(&path, company_id).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_reader_and_writer_refuse_symlink_targets() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.json");
        let link = dir.path().join("link.json");
        std::fs::write(&real, b"{}").unwrap();
        symlink(&real, &link).unwrap();
        let company_id = Uuid::new_v4();
        assert!(write_snapshot(&link, company_id, &[rule("postgres")]).is_err());
        assert!(load_snapshot(&link, company_id).is_err());
    }
}
