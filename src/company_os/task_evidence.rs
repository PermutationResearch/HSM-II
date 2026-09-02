//! Typed evidence classes for task evidence notes.
//!
//! Bead hsm-doctrine-evidence-classes-0act: a stigmergic note that declares a
//! `meta.verification` block gets a class discriminator, and `repo_grounded`
//! citations are validated against the company workspace (`hsmii_home`) at
//! record time — tracked in git when the workspace is a work tree, existing on
//! disk otherwise. Validation failures are refusals with machine reason codes
//! (receipted by the caller per hsm-refusal-receipts-g3ki), never silent
//! accepts. Notes without a `verification` block are untouched legacy prose.

use serde_json::{json, Map, Value};
use sqlx::{Postgres, Transaction};
use std::path::{Component, Path};
use uuid::Uuid;

/// What a piece of task evidence is allowed to count as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceClass {
    /// Output of a check a machine ran (tests, lint, build, eval score).
    MachineCheckable,
    /// A citation into the company workspace: file paths and git refs.
    RepoGrounded,
    /// An operational pointer (CI run URL, trace id, run id).
    Operational,
    /// An explicit human decision, carried with the note's actor.
    Human,
    /// Declared verification with no class claim; accepted but counts for nothing.
    Unclassified,
}

impl EvidenceClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MachineCheckable => "machine_checkable",
            Self::RepoGrounded => "repo_grounded",
            Self::Operational => "operational",
            Self::Human => "human",
            Self::Unclassified => "unclassified",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "machine_checkable" => Some(Self::MachineCheckable),
            "repo_grounded" => Some(Self::RepoGrounded),
            "operational" => Some(Self::Operational),
            "human" => Some(Self::Human),
            "unclassified" => Some(Self::Unclassified),
            _ => None,
        }
    }
}

/// A reason-coded evidence refusal. The `code` is the machine string; `detail`
/// is operator-facing.
#[derive(Debug)]
pub struct EvidenceRefusal {
    pub code: &'static str,
    pub detail: String,
}

impl EvidenceRefusal {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

const MAX_CITATIONS: usize = 16;

/// Whether this note meta opts into evidence validation at all.
pub fn meta_declares_verification(meta: &Value) -> bool {
    meta.get("verification").is_some_and(Value::is_object)
}

/// Validate and stamp a note's `meta.verification` block in place.
///
/// Returns the resolved class, or `None` when the meta carries no
/// `verification` object (legacy note, untouched). On success the block gains
/// a normalized `class` and a `validation` stamp so downstream gates can
/// distinguish "went through the typed path" from "claims a class string".
pub async fn validate_evidence_meta(
    meta: &mut Value,
    hsmii_home: Option<&Path>,
) -> Result<Option<EvidenceClass>, EvidenceRefusal> {
    let Some(meta_obj) = meta.as_object_mut() else {
        return Ok(None);
    };
    let Some(verification) = meta_obj
        .get_mut("verification")
        .and_then(Value::as_object_mut)
    else {
        return Ok(None);
    };

    let class = match verification.get("class") {
        None => {
            verification.insert("class".into(), json!(EvidenceClass::Unclassified.as_str()));
            return Ok(Some(EvidenceClass::Unclassified));
        }
        Some(Value::String(raw)) => EvidenceClass::parse(raw).ok_or_else(|| {
            EvidenceRefusal::new(
                "evidence_class_unknown",
                format!("unknown evidence class {raw:?}"),
            )
        })?,
        Some(other) => {
            return Err(EvidenceRefusal::new(
                "evidence_class_unknown",
                format!("evidence class must be a string, got {other}"),
            ));
        }
    };

    let checks = match class {
        EvidenceClass::Unclassified => Vec::new(),
        // v1: tag-only classes. The class is recorded and gate-visible, but no
        // structural validation is claimed for them — the stamp says so.
        EvidenceClass::MachineCheckable | EvidenceClass::Operational => Vec::new(),
        EvidenceClass::Human => {
            let decision_present = verification
                .get("decision")
                .and_then(Value::as_str)
                .is_some_and(|d| !d.trim().is_empty());
            if !decision_present {
                return Err(EvidenceRefusal::new(
                    "evidence_decision_missing",
                    "human evidence requires a non-empty verification.decision",
                ));
            }
            Vec::new()
        }
        EvidenceClass::RepoGrounded => validate_repo_grounded(verification, hsmii_home).await?,
    };

    let mode = match class {
        EvidenceClass::RepoGrounded => "citations_checked",
        EvidenceClass::Human => "decision_present",
        _ => "tag_only",
    };
    verification.insert(
        "validation".into(),
        json!({
            "validated_at": chrono::Utc::now().to_rfc3339(),
            "mode": mode,
            "checks": checks,
        }),
    );
    Ok(Some(class))
}

async fn validate_repo_grounded(
    verification: &mut Map<String, Value>,
    hsmii_home: Option<&Path>,
) -> Result<Vec<Value>, EvidenceRefusal> {
    let citations = verification
        .get("citations")
        .and_then(Value::as_array)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| {
            EvidenceRefusal::new(
                "evidence_citations_missing",
                "repo_grounded evidence requires a non-empty verification.citations array",
            )
        })?
        .clone();
    if citations.len() > MAX_CITATIONS {
        return Err(EvidenceRefusal::new(
            "evidence_citation_invalid",
            format!("at most {MAX_CITATIONS} citations per note"),
        ));
    }
    let Some(home) = hsmii_home else {
        return Err(EvidenceRefusal::new(
            "evidence_workspace_unconfigured",
            "repo_grounded evidence needs a configured company workspace (hsmii_home)",
        ));
    };
    let canonical_home = tokio::fs::canonicalize(home).await.map_err(|_| {
        EvidenceRefusal::new(
            "evidence_workspace_unconfigured",
            "the configured company workspace (hsmii_home) does not resolve on disk",
        )
    })?;
    let in_work_tree = git_ok(&canonical_home, &["rev-parse", "--is-inside-work-tree"]).await;

    let mut checks = Vec::with_capacity(citations.len());
    for citation in &citations {
        let Some(cite) = citation.as_object() else {
            return Err(EvidenceRefusal::new(
                "evidence_citation_invalid",
                "each citation must be an object with a path and/or git_ref",
            ));
        };
        let path = cite.get("path").and_then(Value::as_str);
        let git_ref = cite.get("git_ref").and_then(Value::as_str);
        if path.is_none() && git_ref.is_none() {
            return Err(EvidenceRefusal::new(
                "evidence_citation_invalid",
                "each citation must carry a path and/or git_ref",
            ));
        }
        if let Some(rel) = path {
            let rel = rel.trim();
            check_relative_path_shape(rel)?;
            let joined = canonical_home.join(rel);
            let canonical = tokio::fs::canonicalize(&joined).await.map_err(|_| {
                EvidenceRefusal::new(
                    "evidence_path_missing",
                    format!("cited path {rel:?} does not exist in the workspace"),
                )
            })?;
            if !canonical.starts_with(&canonical_home) {
                return Err(EvidenceRefusal::new(
                    "evidence_citation_invalid",
                    format!("cited path {rel:?} escapes the workspace"),
                ));
            }
            let tracked = if in_work_tree {
                let ok = git_ok(&canonical_home, &["ls-files", "--error-unmatch", "--", rel]).await;
                if !ok {
                    return Err(EvidenceRefusal::new(
                        "evidence_path_untracked",
                        format!("cited path {rel:?} exists but is not tracked by git"),
                    ));
                }
                json!(true)
            } else {
                Value::Null
            };
            checks.push(json!({"path": rel, "exists": true, "tracked": tracked}));
        }
        if let Some(reference) = git_ref {
            let reference = reference.trim();
            if reference.is_empty() || reference.starts_with('-') {
                return Err(EvidenceRefusal::new(
                    "evidence_citation_invalid",
                    format!("git_ref {reference:?} is not a valid reference"),
                ));
            }
            if !in_work_tree {
                return Err(EvidenceRefusal::new(
                    "evidence_ref_unresolvable",
                    "git_ref citations require the workspace to be a git work tree",
                ));
            }
            let spec = format!("{reference}^{{commit}}");
            let resolved = git_ok(
                &canonical_home,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "--end-of-options",
                    &spec,
                ],
            )
            .await;
            if !resolved {
                return Err(EvidenceRefusal::new(
                    "evidence_ref_unresolvable",
                    format!("git_ref {reference:?} does not resolve to a commit"),
                ));
            }
            checks.push(json!({"git_ref": reference, "resolved": true}));
        }
    }
    Ok(checks)
}

fn check_relative_path_shape(rel: &str) -> Result<(), EvidenceRefusal> {
    let invalid = |detail: String| EvidenceRefusal::new("evidence_citation_invalid", detail);
    if rel.is_empty() {
        return Err(invalid("cited path is empty".into()));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(invalid(format!(
            "cited path {rel:?} must be relative to the workspace"
        )));
    }
    for component in p.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            _ => {
                return Err(invalid(format!(
                    "cited path {rel:?} may not traverse outside the workspace"
                )));
            }
        }
    }
    Ok(())
}

async fn git_ok(dir: &Path, args: &[&str]) -> bool {
    tokio::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// The close gate: which classes required by the task's
/// `step_policy.close_evidence.require` list have no validated note yet.
///
/// Returns `Ok(None)` when no policy is set or the gate is satisfied (today's
/// behaviour, unchanged), and `Ok(Some(missing))` when the close must be
/// refused. A malformed policy fails closed: the missing list carries the
/// [`EVIDENCE_POLICY_INVALID`] sentinel so the refusal receipt names the
/// actual problem instead of silently allowing the close.
pub async fn close_evidence_missing_classes(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<Vec<String>>, sqlx::Error> {
    let row: Option<(Option<sqlx::types::Json<Value>>, sqlx::types::Json<Value>)> = sqlx::query_as(
        r#"SELECT step_policy->'close_evidence', context_notes
                 FROM tasks WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((policy, sqlx::types::Json(notes))) = row else {
        return Ok(None);
    };
    let Some(sqlx::types::Json(policy)) = policy else {
        return Ok(None);
    };
    if policy.is_null() {
        return Ok(None);
    }
    let Some(required) = policy.get("require").and_then(Value::as_array) else {
        return Ok(invalid_policy_missing());
    };
    let mut required_classes = Vec::new();
    for entry in required {
        let Some(class) = entry.as_str().and_then(EvidenceClass::parse) else {
            return Ok(invalid_policy_missing());
        };
        required_classes.push(class);
    }
    let notes = notes.as_array().cloned().unwrap_or_default();
    let satisfied = |class: EvidenceClass| {
        notes.iter().any(|note| {
            let verification = note.get("meta").and_then(|m| m.get("verification"));
            let Some(verification) = verification else {
                return false;
            };
            verification.get("class").and_then(Value::as_str) == Some(class.as_str())
                && verification.get("validation").is_some_and(Value::is_object)
        })
    };
    let missing: Vec<String> = required_classes
        .iter()
        .filter(|class| !satisfied(**class))
        .map(|class| class.as_str().to_string())
        .collect();
    if missing.is_empty() {
        Ok(None)
    } else {
        Ok(Some(missing))
    }
}

/// Sentinel entry in the missing list when the policy document itself is
/// malformed — the close still refuses (fail closed) and the receipt says why.
pub const EVIDENCE_POLICY_INVALID: &str = "evidence_policy_invalid";

fn invalid_policy_missing() -> Option<Vec<String>> {
    Some(vec![EVIDENCE_POLICY_INVALID.to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    fn git(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn workspace_with_tracked_file() -> (tempfile::TempDir, &'static str) {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "--quiet"]);
        git(dir.path(), &["config", "user.email", "test@example.com"]);
        git(dir.path(), &["config", "user.name", "test"]);
        std::fs::write(dir.path().join("tracked.md"), "evidence").unwrap();
        std::fs::write(dir.path().join("untracked.md"), "loose").unwrap();
        git(dir.path(), &["add", "tracked.md"]);
        git(dir.path(), &["commit", "--quiet", "-m", "seed"]);
        (dir, "tracked.md")
    }

    fn repo_grounded_meta(path: &str) -> Value {
        json!({
            "kind": "mcp_operation_evidence",
            "verification": {
                "class": "repo_grounded",
                "citations": [{"path": path}],
            }
        })
    }

    #[tokio::test]
    async fn note_without_verification_is_untouched() {
        let mut meta = json!({"kind": "handoff"});
        let out = validate_evidence_meta(&mut meta, None).await.unwrap();
        assert_eq!(out, None);
        assert_eq!(meta, json!({"kind": "handoff"}));
    }

    #[tokio::test]
    async fn missing_class_is_stamped_unclassified() {
        let mut meta = json!({"verification": {"note": "ran it"}});
        let out = validate_evidence_meta(&mut meta, None).await.unwrap();
        assert_eq!(out, Some(EvidenceClass::Unclassified));
        assert_eq!(meta["verification"]["class"], "unclassified");
    }

    #[tokio::test]
    async fn unknown_class_is_refused() {
        let mut meta = json!({"verification": {"class": "vibes"}});
        let err = validate_evidence_meta(&mut meta, None).await.unwrap_err();
        assert_eq!(err.code, "evidence_class_unknown");
    }

    #[tokio::test]
    async fn tracked_path_passes_and_is_stamped() {
        let (dir, tracked) = workspace_with_tracked_file();
        let mut meta = repo_grounded_meta(tracked);
        let out = validate_evidence_meta(&mut meta, Some(dir.path()))
            .await
            .unwrap();
        assert_eq!(out, Some(EvidenceClass::RepoGrounded));
        let validation = &meta["verification"]["validation"];
        assert_eq!(validation["mode"], "citations_checked");
        assert_eq!(validation["checks"][0]["tracked"], json!(true));
    }

    #[tokio::test]
    async fn untracked_path_is_refused() {
        let (dir, _) = workspace_with_tracked_file();
        let mut meta = repo_grounded_meta("untracked.md");
        let err = validate_evidence_meta(&mut meta, Some(dir.path()))
            .await
            .unwrap_err();
        assert_eq!(err.code, "evidence_path_untracked");
    }

    #[tokio::test]
    async fn missing_path_is_refused() {
        let (dir, _) = workspace_with_tracked_file();
        let mut meta = repo_grounded_meta("no-such-file.md");
        let err = validate_evidence_meta(&mut meta, Some(dir.path()))
            .await
            .unwrap_err();
        assert_eq!(err.code, "evidence_path_missing");
    }

    #[tokio::test]
    async fn traversal_is_refused_before_touching_disk() {
        let (dir, _) = workspace_with_tracked_file();
        let mut meta = repo_grounded_meta("../outside.md");
        let err = validate_evidence_meta(&mut meta, Some(dir.path()))
            .await
            .unwrap_err();
        assert_eq!(err.code, "evidence_citation_invalid");
    }

    #[tokio::test]
    async fn repo_grounded_without_workspace_is_refused() {
        let mut meta = repo_grounded_meta("tracked.md");
        let err = validate_evidence_meta(&mut meta, None).await.unwrap_err();
        assert_eq!(err.code, "evidence_workspace_unconfigured");
    }

    #[tokio::test]
    async fn git_ref_resolves_and_bad_ref_is_refused() {
        let (dir, _) = workspace_with_tracked_file();
        let mut meta = json!({
            "verification": {
                "class": "repo_grounded",
                "citations": [{"git_ref": "HEAD"}],
            }
        });
        let out = validate_evidence_meta(&mut meta, Some(dir.path()))
            .await
            .unwrap();
        assert_eq!(out, Some(EvidenceClass::RepoGrounded));

        let mut bad = json!({
            "verification": {
                "class": "repo_grounded",
                "citations": [{"git_ref": "no-such-branch"}],
            }
        });
        let err = validate_evidence_meta(&mut bad, Some(dir.path()))
            .await
            .unwrap_err();
        assert_eq!(err.code, "evidence_ref_unresolvable");
    }

    #[tokio::test]
    async fn human_class_requires_decision() {
        let mut meta = json!({"verification": {"class": "human"}});
        let err = validate_evidence_meta(&mut meta, None).await.unwrap_err();
        assert_eq!(err.code, "evidence_decision_missing");

        let mut ok = json!({"verification": {"class": "human", "decision": "approved"}});
        let out = validate_evidence_meta(&mut ok, None).await.unwrap();
        assert_eq!(out, Some(EvidenceClass::Human));
        assert_eq!(ok["verification"]["validation"]["mode"], "decision_present");
    }
}
