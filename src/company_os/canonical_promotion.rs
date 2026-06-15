//! Canonical promotion pipeline: Postgres shared memory → versioned docs in git.
//!
//! This is the missing third leg of the storage-roles contract: Company OS
//! already promotes RooDB → Postgres and Ladybug → Postgres. This module adds
//! the Postgres → git path so that decisions, process changes, and ownership
//! updates become versioned, reviewable artifacts, not just database rows.
//!
//! ## How it fits the operating loop
//!
//! Compound phase (post-Gate):
//!   `agent_run.outcome = success`
//!     → trace2skill (skills-lock.json, existing)
//!     → write_and_commit_decision (docs/company-os/decisions/, this module)
//!
//! Intake gate (shared memory → canonical):
//!   `POST .../memory/{entry_id}/promote-to-canonical`
//!     → checks governance_event exists for this entry
//!     → writes markdown to docs/company-os/decisions/
//!     → git-commits the file
//!     → stamps canonical_at + canonical_doc_path on the row
//!
//! ## Repo root resolution
//!
//! `HSM_REPO_ROOT` env var (absolute path) if set; otherwise the directory
//! returned by `git rev-parse --show-toplevel` from the process cwd.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::path::{Path as StdPath, PathBuf};
use std::process::Command;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

// ── Router ───────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/memory/:entry_id/promote-to-canonical",
            post(promote_memory_to_canonical),
        )
        .route(
            "/api/company/companies/:company_id/canonical-promotions",
            axum::routing::get(list_canonical_promotions),
        )
}

// ── Repo root ─────────────────────────────────────────────────────────────────

/// Resolve the git repo root. Prefers `HSM_REPO_ROOT`; falls back to
/// `git rev-parse --show-toplevel` from the process working directory.
pub fn repo_root() -> anyhow::Result<PathBuf> {
    if let Ok(r) = std::env::var("HSM_REPO_ROOT") {
        let p = r.trim();
        if !p.is_empty() {
            return Ok(PathBuf::from(p));
        }
    }
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| anyhow::anyhow!("git not found: {e}"))?;
    if !out.status.success() {
        return Err(anyhow::anyhow!(
            "git rev-parse failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(PathBuf::from(root))
}

// ── Core: write + commit ──────────────────────────────────────────────────────

/// Slugify a title for use as a filename component.
fn slugify(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Decision document kinds — controls which subdirectory and front-matter label
/// the file lands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Decision,
    ProcessChange,
    OwnershipChange,
    SelfImprovement,
}

impl DocKind {
    fn subdir(self) -> &'static str {
        match self {
            Self::Decision => "decisions",
            Self::ProcessChange => "process-changes",
            Self::OwnershipChange => "ownership",
            Self::SelfImprovement => "decisions",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::ProcessChange => "process-change",
            Self::OwnershipChange => "ownership-change",
            Self::SelfImprovement => "self-improvement",
        }
    }
}

impl std::str::FromStr for DocKind {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        match s.trim().to_ascii_lowercase().as_str() {
            "decision" => Ok(Self::Decision),
            "process" | "process_change" | "process-change" => Ok(Self::ProcessChange),
            "ownership" | "ownership_change" | "ownership-change" => Ok(Self::OwnershipChange),
            "self_improvement" | "self-improvement" => Ok(Self::SelfImprovement),
            _ => Ok(Self::Decision),
        }
    }
}

pub struct WriteDecisionInput<'a> {
    pub company_id: Uuid,
    pub entry_id: Uuid,
    pub slug: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub kind: DocKind,
    pub promoted_by: &'a str,
}

/// Write a decision doc to `docs/company-os/{kind.subdir()}/` and create a
/// git commit. Returns the repo-relative path of the file written.
///
/// Idempotent: if the file already exists at that path it is overwritten and
/// a new commit is created, which preserves the audit trail in git log.
pub fn write_and_commit_decision(
    repo_root: &StdPath,
    input: &WriteDecisionInput<'_>,
) -> anyhow::Result<PathBuf> {
    let date = Utc::now().format("%Y-%m-%d");
    let clean_slug = slugify(input.slug);
    let filename = format!("{date}-{clean_slug}.md");
    let rel_dir = format!("docs/company-os/{}", input.kind.subdir());
    let abs_dir = repo_root.join(&rel_dir);

    std::fs::create_dir_all(&abs_dir)
        .map_err(|e| anyhow::anyhow!("create_dir_all {}: {e}", abs_dir.display()))?;

    let abs_path = abs_dir.join(&filename);
    let rel_path = PathBuf::from(format!("{rel_dir}/{filename}"));

    let doc = format!(
        "---\nkind: {}\nentry_id: {}\ncompany_id: {}\npromoted_by: {}\ndate: {}\n---\n\n# {}\n\n{}\n",
        input.kind.label(),
        input.entry_id,
        input.company_id,
        input.promoted_by,
        date,
        input.title,
        input.body.trim(),
    );

    std::fs::write(&abs_path, &doc)
        .map_err(|e| anyhow::anyhow!("write {}: {e}", abs_path.display()))?;

    let staged_before = Command::new("git")
        .args(["diff", "--cached", "--name-only"])
        .current_dir(repo_root)
        .output()
        .map_err(|e| anyhow::anyhow!("git diff --cached: {e}"))?;
    if !staged_before.status.success() {
        return Err(anyhow::anyhow!(
            "git diff --cached failed: {}",
            String::from_utf8_lossy(&staged_before.stderr)
        ));
    }
    let staged_before = String::from_utf8_lossy(&staged_before.stdout);
    let preexisting: Vec<&str> = staged_before
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if !preexisting.is_empty() {
        return Err(anyhow::anyhow!(
            "refusing canonical promotion commit because git index already has staged files: {}",
            preexisting.join(", ")
        ));
    }

    // Stage the file.
    let add = Command::new("git")
        .args(["add", rel_path.to_str().unwrap_or("")])
        .current_dir(repo_root)
        .output()
        .map_err(|e| anyhow::anyhow!("git add: {e}"))?;
    if !add.status.success() {
        return Err(anyhow::anyhow!(
            "git add failed: {}",
            String::from_utf8_lossy(&add.stderr)
        ));
    }
    let staged_after = Command::new("git")
        .args(["diff", "--cached", "--name-only"])
        .current_dir(repo_root)
        .output()
        .map_err(|e| anyhow::anyhow!("git diff --cached after add: {e}"))?;
    if !staged_after.status.success() {
        return Err(anyhow::anyhow!(
            "git diff --cached after add failed: {}",
            String::from_utf8_lossy(&staged_after.stderr)
        ));
    }
    let rel_path_string = rel_path.to_string_lossy().to_string();
    let staged_after: Vec<String> = String::from_utf8_lossy(&staged_after.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if staged_after.is_empty() {
        return Ok(rel_path);
    }
    if staged_after != vec![rel_path_string.clone()] {
        return Err(anyhow::anyhow!(
            "refusing canonical promotion commit because staged files are not limited to {}: {}",
            rel_path_string,
            staged_after.join(", ")
        ));
    }

    // Commit. If nothing changed (already identical content), git will exit 1
    // with "nothing to commit" — treat that as success since the file is right.
    let commit_msg = format!(
        "canonical({kind}): {title}\n\nentry_id: {entry_id}\ncompany_id: {company_id}\npromoted_by: {promoted_by}",
        kind = input.kind.label(),
        title = input.title,
        entry_id = input.entry_id,
        company_id = input.company_id,
        promoted_by = input.promoted_by,
    );
    let commit = Command::new("git")
        .args(["commit", "-m", &commit_msg])
        .current_dir(repo_root)
        .output()
        .map_err(|e| anyhow::anyhow!("git commit: {e}"))?;
    if !commit.status.success() {
        let stderr = String::from_utf8_lossy(&commit.stderr);
        // "nothing to commit" is not an error for our purposes.
        if !stderr.contains("nothing to commit") && !stderr.contains("nothing added") {
            return Err(anyhow::anyhow!("git commit failed: {stderr}"));
        }
    }

    Ok(rel_path)
}

// ── API: promote_memory_to_canonical ─────────────────────────────────────────

#[derive(Deserialize)]
struct PromoteToCanonicalBody {
    #[serde(default = "default_promoted_by")]
    promoted_by: String,
    #[serde(default)]
    kind: Option<String>,
    /// If true, skip governance gate check (operator override).
    #[serde(default)]
    force: bool,
}

fn default_promoted_by() -> String {
    "operator".into()
}

/// `POST /api/company/companies/{company_id}/memory/{entry_id}/promote-to-canonical`
///
/// Gate: requires at least one `governance_events` row referencing this entry,
/// or `force: true` from a human operator. On success, writes the entry to
/// `docs/company-os/decisions/` and stamps `canonical_at` + `canonical_doc_path`.
async fn promote_memory_to_canonical(
    State(st): State<ConsoleState>,
    Path((company_id, entry_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<PromoteToCanonicalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Load the memory entry.
    let row: Option<(String, String, String, Option<String>)> = sqlx::query_as(
        r#"SELECT title, body, scope, canonical_doc_path
           FROM company_memory_entries
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(entry_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    let Some((title, body_text, scope, existing_path)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "memory entry not found" })),
        ));
    };

    if scope != "shared" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "only shared-scope entries can be promoted to canonical" })),
        ));
    }

    // Governance gate: require a governance_event referencing this entry unless forced.
    if body.force
        && std::env::var("HSM_ALLOW_CANONICAL_FORCE_PROMOTION")
            .map(|v| {
                let s = v.trim();
                s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
            })
            .unwrap_or(false)
            == false
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "force promotion requires HSM_ALLOW_CANONICAL_FORCE_PROMOTION=1"
            })),
        ));
    }

    if body.force
        && !matches!(
            body.promoted_by.as_str(),
            "operator" | "operator-ui" | "admin"
        )
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "force promotion requires operator/admin promoted_by" })),
        ));
    }

    if !body.force {
        let has_event: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
               SELECT 1 FROM governance_events
               WHERE company_id = $1
                 AND subject_type = 'memory_entry'
                 AND subject_id = $2::text
            )"#,
        )
        .bind(company_id)
        .bind(entry_id.to_string())
        .fetch_one(pool)
        .await
        .map_err(db_err)?;

        if !has_event {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "promote_to_canonical requires a governance_event for this entry; \
                              use force:true for operator override",
                    "hint": "POST /api/company/companies/{id}/governance-events with \
                             subject_type=memory_entry and subject_id={entry_id}"
                })),
            ));
        }
    }

    let kind: DocKind = body
        .kind
        .as_deref()
        .unwrap_or("decision")
        .parse()
        .unwrap_or(DocKind::Decision);

    // Write and commit.
    let root = repo_root().map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("repo root: {e}") })),
        )
    })?;

    let slug = slugify(&title);
    let input = WriteDecisionInput {
        company_id,
        entry_id,
        slug: &slug,
        title: &title,
        body: &body_text,
        kind,
        promoted_by: &body.promoted_by,
    };

    let rel_path = write_and_commit_decision(&root, &input).map_err(|e| {
        tracing::error!(
            target: "hsm.canonical_promotion",
            entry_id = %entry_id,
            error = %e,
            "write_and_commit_decision failed"
        );
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("git write failed: {e}") })),
        )
    })?;

    let doc_path = rel_path.to_string_lossy().to_string();

    // Stamp canonical_at and canonical_doc_path on the row.
    sqlx::query(
        r#"UPDATE company_memory_entries
           SET canonical_at = now(),
               canonical_doc_path = $3,
               updated_at = now()
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(entry_id)
    .bind(company_id)
    .bind(&doc_path)
    .execute(pool)
    .await
    .map_err(db_err)?;

    // Write a governance event recording the promotion.
    let _ = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'promote_to_canonical', 'memory_entry', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&body.promoted_by)
    .bind(entry_id.to_string())
    .bind(sqlx::types::Json(json!({
        "doc_path": &doc_path,
        "kind": kind.label(),
        "entry_id": entry_id,
        "was_already_canonical": existing_path.is_some(),
    })))
    .execute(pool)
    .await;

    tracing::info!(
        target: "hsm.canonical_promotion",
        entry_id = %entry_id,
        company_id = %company_id,
        doc_path = %doc_path,
        promoted_by = %body.promoted_by,
        "memory entry promoted to canonical"
    );

    Ok(Json(json!({
        "entry_id": entry_id,
        "canonical_doc_path": doc_path,
        "status": "promoted",
    })))
}

// ── API: list canonical promotions ───────────────────────────────────────────

async fn list_canonical_promotions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows: Vec<(Uuid, String, String, Option<String>)> = sqlx::query_as(
        r#"SELECT id, title, canonical_at::text, canonical_doc_path
           FROM company_memory_entries
           WHERE company_id = $1 AND canonical_at IS NOT NULL
           ORDER BY canonical_at DESC
           LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let entries: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, at, path)| {
            json!({
                "entry_id": id,
                "title": title,
                "canonical_at": at,
                "canonical_doc_path": path,
            })
        })
        .collect();

    Ok(Json(json!({ "canonical_promotions": entries })))
}

// ── Called from compound phase (self_improvement) ─────────────────────────────

/// Attempt to write a decision doc as part of the Compound phase when a
/// self-improvement proposal is applied. Non-fatal: logs on failure rather
/// than rolling back the apply transaction (the Postgres record is the
/// authoritative artifact; git is the review surface).
pub async fn try_compound_to_git(
    pool: &PgPool,
    company_id: Uuid,
    proposal_id: Uuid,
    patch_kind: &str,
    rationale: &str,
) {
    let root = match repo_root() {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(
                target: "hsm.canonical_promotion",
                error = %e,
                "compound_to_git: repo_root unavailable, skipping git write"
            );
            return;
        }
    };

    // Create a synthetic memory entry id from the proposal id for the doc.
    let slug = format!(
        "si-{}",
        proposal_id.to_string().split('-').next().unwrap_or("fix")
    );
    let title = format!("Self-improvement patch: {patch_kind}");
    let body = format!(
        "## Rationale\n\n{rationale}\n\n## Source\n\nproposal_id: `{proposal_id}`\npatch_kind: `{patch_kind}`\n"
    );

    let input = WriteDecisionInput {
        company_id,
        entry_id: proposal_id,
        slug: &slug,
        title: &title,
        body: &body,
        kind: DocKind::SelfImprovement,
        promoted_by: "self_improvement",
    };

    match write_and_commit_decision(&root, &input) {
        Ok(path) => {
            tracing::info!(
                target: "hsm.canonical_promotion",
                proposal_id = %proposal_id,
                doc_path = %path.display(),
                "compound phase: decision committed to git"
            );
            // Best-effort: stamp canonical_doc_path on the self_improvement_skills row.
            let doc_path = path.to_string_lossy().to_string();
            let _ = sqlx::query(
                r#"UPDATE self_improvement_skills
                   SET canonical_doc_path = $3, updated_at = now()
                   WHERE company_id = $1 AND proposal_id = $2"#,
            )
            .bind(company_id)
            .bind(proposal_id)
            .bind(&doc_path)
            .execute(pool)
            .await;
        }
        Err(e) => {
            tracing::warn!(
                target: "hsm.canonical_promotion",
                proposal_id = %proposal_id,
                error = %e,
                "compound phase: git write failed (Postgres record is still authoritative)"
            );
        }
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.canonical_promotion", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "internal database error" })),
    )
}
