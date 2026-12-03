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
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::path::{Path as StdPath, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{
    no_db,
    work_package_governance::{
        governance_context_tx, redact_secret_text, resolve_principal_tx, with_governance,
        SCOPE_MEMORY,
    },
};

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
            _ => Err(()),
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

fn restore_failed_decision_path(
    repo_root: &StdPath,
    rel_path: &StdPath,
    abs_path: &StdPath,
    previous_contents: Option<&[u8]>,
) -> anyhow::Result<()> {
    let head_exists = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(repo_root)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    let rel = rel_path.to_str().ok_or_else(|| {
        anyhow::anyhow!(
            "canonical promotion path is not valid UTF-8: {}",
            rel_path.display()
        )
    })?;
    let unstage = if head_exists {
        Command::new("git")
            .args(["restore", "--staged", "--source=HEAD", "--", rel])
            .current_dir(repo_root)
            .output()
    } else {
        Command::new("git")
            .args(["rm", "--cached", "--ignore-unmatch", "--", rel])
            .current_dir(repo_root)
            .output()
    }
    .map_err(|error| anyhow::anyhow!("unstage failed canonical path: {error}"))?;
    if !unstage.status.success() {
        return Err(anyhow::anyhow!(
            "unstage failed canonical path: {}",
            String::from_utf8_lossy(&unstage.stderr)
        ));
    }

    if let Some(contents) = previous_contents {
        std::fs::write(abs_path, contents)
            .map_err(|error| anyhow::anyhow!("restore {}: {error}", abs_path.display()))?;
    } else if abs_path.exists() {
        std::fs::remove_file(abs_path)
            .map_err(|error| anyhow::anyhow!("remove {}: {error}", abs_path.display()))?;
    }
    Ok(())
}

fn promotion_process_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct PromotionFileLock(PathBuf);

impl Drop for PromotionFileLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn acquire_promotion_file_lock(repo_root: &StdPath) -> anyhow::Result<PromotionFileLock> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-path", "hsm-canonical-promotion.lock"])
        .current_dir(repo_root)
        .output()?;
    if !output.status.success() {
        return Err(anyhow::anyhow!(
            "git lock path resolution failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let raw = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let path = if raw.is_absolute() {
        raw
    } else {
        repo_root.join(raw)
    };
    let started = Instant::now();
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(PromotionFileLock(path)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&path)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(600));
                if stale {
                    // Age alone cannot prove the owner is dead (a git hook or
                    // subprocess can run longer than this threshold), and a
                    // check-then-remove/rename can delete a new owner's lock.
                    // Fail closed and require operator cleanup after checking
                    // that no promotion process still owns the index.
                    return Err(anyhow::anyhow!(
                        "stale canonical promotion git lock detected; verify no promotion is active before removing it"
                    ));
                }
                if started.elapsed() > Duration::from_secs(30) {
                    return Err(anyhow::anyhow!(
                        "timed out waiting for canonical promotion git lock"
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Write a decision doc to `docs/company-os/{kind.subdir()}/` and create a
/// git commit. Returns the repo-relative path of the file written.
///
/// The filename embeds `entry_id` and today's UTC date, so re-promoting the
/// same entry on a later day writes a new file rather than overwriting the
/// previous one. Re-promoting the same entry on the same day with identical
/// content is a no-op commit-wise: the write and `git add` succeed but the
/// resulting diff is empty, so no new commit is created ("nothing to
/// commit" is treated as success, not a failure).
pub fn write_and_commit_decision(
    repo_root: &StdPath,
    input: &WriteDecisionInput<'_>,
) -> anyhow::Result<PathBuf> {
    let _process_guard = promotion_process_lock()
        .lock()
        .map_err(|_| anyhow::anyhow!("canonical promotion process lock poisoned"))?;
    let _file_guard = acquire_promotion_file_lock(repo_root)?;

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

    let date = Utc::now().format("%Y-%m-%d");
    let clean_slug = slugify(input.slug);
    let filename = format!("{date}-{clean_slug}-{}.md", input.entry_id);
    let rel_dir = format!("docs/company-os/{}", input.kind.subdir());
    let abs_dir = repo_root.join(&rel_dir);

    std::fs::create_dir_all(&abs_dir)
        .map_err(|e| anyhow::anyhow!("create_dir_all {}: {e}", abs_dir.display()))?;

    let abs_path = abs_dir.join(&filename);
    let rel_path = PathBuf::from(format!("{rel_dir}/{filename}"));
    let previous_contents = if abs_path.exists() {
        Some(
            std::fs::read(&abs_path)
                .map_err(|e| anyhow::anyhow!("read existing {}: {e}", abs_path.display()))?,
        )
    } else {
        None
    };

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

    let attempt = (|| -> anyhow::Result<PathBuf> {
        std::fs::write(&abs_path, &doc)
            .map_err(|e| anyhow::anyhow!("write {}: {e}", abs_path.display()))?;

        // Stage the file.
        let rel = rel_path.to_str().ok_or_else(|| {
            anyhow::anyhow!(
                "canonical promotion path is not valid UTF-8: {}",
                rel_path.display()
            )
        })?;
        let add = Command::new("git")
            .args(["add", "--", rel])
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
            return Ok(rel_path.clone());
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
            .args([
                "commit",
                "--no-verify",
                "--only",
                "-m",
                &commit_msg,
                "--",
                rel,
            ])
            .current_dir(repo_root)
            .output()
            .map_err(|e| anyhow::anyhow!("git commit: {e}"))?;
        if !commit.status.success() {
            // `staged_after` above already proved the index has a pending
            // diff limited to exactly `rel`, so `git commit --only -- rel`
            // always has something to commit at this point; there is no
            // "nothing to commit" case to tolerate here. Treat any failure
            // as a hard error instead of pattern-matching locale-dependent
            // git stderr text.
            return Err(anyhow::anyhow!(
                "git commit failed: {}",
                String::from_utf8_lossy(&commit.stderr)
            ));
        }

        Ok(rel_path.clone())
    })();

    match attempt {
        Ok(path) => Ok(path),
        Err(error) => {
            if let Err(cleanup) = restore_failed_decision_path(
                repo_root,
                &rel_path,
                &abs_path,
                previous_contents.as_deref(),
            ) {
                return Err(anyhow::anyhow!(
                    "{error}; scoped canonical cleanup also failed: {cleanup}"
                ));
            }
            Err(error)
        }
    }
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
/// hsm-i8b4: handler-owned admission, in the durable-claim shape the registry's
/// contract allows for external effects. This route cannot put everything in one
/// transaction — it writes a file and commits it to git between the claim and the
/// settle, and a database transaction must not be held across that I/O. So the
/// authority lock and the revalidation go on the transaction that commits the
/// CLAIM, exactly as `HANDLER_OWNED_ADMISSION_ROUTES` documents: the claim is the
/// serialized mutation, and `finish_tx` only settles a claim this worker already
/// proved it owns. Previously the central guard held a connection across all of
/// it — including the git I/O — while this handler took two more from the same
/// bounded pool.
async fn promote_memory_to_canonical(
    State(st): State<ConsoleState>,
    Path((company_id, entry_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PromoteToCanonicalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_MEMORY).await?;
    // Deliberately NOT `revalidate_mutation_admission_tx` on top of what follows.
    // That helper requires a delegation for the scope, but this route is
    // admin-OR-delegated by design, and it already revalidates identity, scope
    // and delegation in this same transaction three statements down:
    // `resolve_principal_tx`, the `auth.is_none()` refusal, `governance_context_tx`
    // on SCOPE_MEMORY, and the owner/admin-or-delegated check. Adding the helper
    // imposed a stricter rule than the route intends and refused an owner with
    // 403 before the promotion could run. Per hsm-5w6j the handler-owned
    // criterion is lock ownership, which the line above satisfies.
    let (actor, auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.promoted_by.trim(),
        "operator",
    )
    .await?;
    if auth.is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({ "error": "authenticated principal token required for canonical promotion" }),
            ),
        ));
    }
    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_MEMORY, auth.as_ref())
            .await
            .map_err(db_err)?;
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    let is_delegated = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("delegated");
    if !is_admin && !is_delegated {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "active owner/admin or company_os:memory delegation required",
                "code": "owner_admin_or_memory_delegation_required",
            })),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %entry_id, %error, "canonical promotion refusal rollback failed");
        }
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "canonical_promotion_refused",
            "company_memory_entry",
            entry_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }

    // Lock only while validating and claiming the durable operation. Git I/O
    // happens after this transaction commits, so no database lock spans an
    // external process call.
    let row: Option<(String, String, String, Option<String>)> = sqlx::query_as(
        r#"SELECT title, body, scope, canonical_doc_path
           FROM company_memory_entries
           WHERE id = $1 AND company_id = $2
           FOR UPDATE"#,
    )
    .bind(entry_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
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
        && !std::env::var("HSM_ALLOW_CANONICAL_FORCE_PROMOTION")
            .map(|v| {
                let s = v.trim();
                s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
            })
            .unwrap_or(false)
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "force promotion requires HSM_ALLOW_CANONICAL_FORCE_PROMOTION=1"
            })),
        ));
    }

    if body.force && !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "force promotion requires an authenticated owner/admin" })),
        ));
    }

    if !body.force {
        let has_event: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
               SELECT 1 FROM governance_events
               WHERE company_id = $1
                 AND subject_type = 'company_memory_entry'
                 AND subject_id = $2::text
                 AND origin = 'system'
                 AND action IN ('memory_created', 'memory_updated')
            )"#,
        )
        .bind(company_id)
        .bind(entry_id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;

        if !has_event {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "promote_to_canonical requires a governance_event for this entry; \
                              use force:true for operator override",
                    "hint": "create or update the memory through a governed Company OS memory route first"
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

    let promotion_claim = Uuid::new_v4();
    let claimed = sqlx::query(
        r#"UPDATE company_memory_entries
           SET canonical_promotion_state='running',
               canonical_promotion_claim=$3,
               canonical_promotion_started_at=now(),
               canonical_promotion_error=NULL,
               updated_at=now()
           WHERE id=$1 AND company_id=$2
             AND (canonical_promotion_state <> 'running'
                  OR canonical_promotion_started_at < now()-interval '10 minutes')"#,
    )
    .bind(entry_id)
    .bind(company_id)
    .bind(promotion_claim)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    if claimed.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"canonical promotion is already running",
                "hint":"retry after the active operation completes or its recovery lease expires"
            })),
        ));
    }
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,'canonical_promotion_started','company_memory_entry',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(entry_id.to_string())
    .bind(sqlx::types::Json(with_governance(
        json!({"claim_id":promotion_claim,"kind":kind.label()}),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;

    // Write and commit.
    let root = match repo_root() {
        Ok(root) => root,
        Err(error) => {
            record_canonical_promotion_failure(
                pool,
                company_id,
                entry_id,
                promotion_claim,
                &actor,
                &governance,
                &format!("repo root: {error}"),
            )
            .await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("repo root: {error}") })),
            ));
        }
    };

    let (title, body_text) = canonical_memory_content(&title, &body_text);
    let slug = slugify(&title);
    let promoted_by = actor.clone();
    // write_and_commit_decision is synchronous I/O (file writes, git
    // subprocesses, and a lock loop that can `thread::sleep` for up to 30s),
    // so it must not run directly on this async handler's tokio worker
    // thread.
    let write_result = tokio::task::spawn_blocking(move || {
        let input = WriteDecisionInput {
            company_id,
            entry_id,
            slug: &slug,
            title: &title,
            body: &body_text,
            kind,
            promoted_by: &promoted_by,
        };
        write_and_commit_decision(&root, &input)
    })
    .await;

    let rel_path = match write_result {
        Ok(Ok(path)) => path,
        Ok(Err(error)) => {
            tracing::error!(
                target: "hsm.canonical_promotion",
                entry_id = %entry_id,
                error = %error,
                "write_and_commit_decision failed"
            );
            record_canonical_promotion_failure(
                pool,
                company_id,
                entry_id,
                promotion_claim,
                &actor,
                &governance,
                &format!("git write failed: {error}"),
            )
            .await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("git write failed: {error}") })),
            ));
        }
        Err(join_error) => {
            tracing::error!(
                target: "hsm.canonical_promotion",
                entry_id = %entry_id,
                error = %join_error,
                "write_and_commit_decision blocking task panicked"
            );
            record_canonical_promotion_failure(
                pool,
                company_id,
                entry_id,
                promotion_claim,
                &actor,
                &governance,
                &format!("git write task panicked: {join_error}"),
            )
            .await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "git write task panicked" })),
            ));
        }
    };

    let doc_path = rel_path.to_string_lossy().to_string();

    let mut finish_tx = pool.begin().await.map_err(db_err)?;
    // Stamp canonical state only if this worker still owns the durable claim.
    let finished = sqlx::query(
        r#"UPDATE company_memory_entries
           SET canonical_at = now(),
               canonical_doc_path = $3,
               canonical_promotion_state = 'promoted',
               canonical_promotion_claim = NULL,
               canonical_promotion_error = NULL,
               updated_at = now()
           WHERE id = $1 AND company_id = $2
             AND canonical_promotion_state='running'
             AND canonical_promotion_claim=$4"#,
    )
    .bind(entry_id)
    .bind(company_id)
    .bind(&doc_path)
    .bind(promotion_claim)
    .execute(&mut *finish_tx)
    .await
    .map_err(db_err)?;
    if finished.rows_affected() != 1 {
        // The git commit already landed at `doc_path` (see above), but this
        // worker no longer owns the durable claim, so it must not stamp the
        // row. That would otherwise leave a committed canonical document
        // with no DB stamp and no governance event pointing at it. Record a
        // high-severity receipt so the orphaned commit is reconcilable
        // instead of silently disappearing behind a plain 409.
        tracing::error!(
            target: "hsm.canonical_promotion",
            entry_id = %entry_id,
            company_id = %company_id,
            doc_path = %doc_path,
            "canonical promotion claim was superseded after git commit succeeded; doc committed with no DB stamp"
        );
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
               VALUES ($1, $2, 'canonical_promotion_orphaned_commit', 'company_memory_entry', $3, $4, 'high', 'system')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(entry_id.to_string())
        .bind(sqlx::types::Json(with_governance(
            json!({
                "doc_path": &doc_path,
                "kind": kind.label(),
                "claim_id": promotion_claim,
                "reason": "claim_superseded_after_git_commit",
            }),
            &governance,
        )))
        .execute(&mut *finish_tx)
        .await
        .map_err(db_err)?;
        finish_tx.commit().await.map_err(db_err)?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"canonical promotion claim was superseded before finalization",
                "doc_path": doc_path,
                "hint": "the document was already committed to git but not stamped on the row; reconcile canonical_doc_path or re-run promotion",
            })),
        ));
    }

    // The database stamp and receipt are one transaction. The git commit is an
    // external side effect, but a DB failure can no longer silently discard
    // its receipt while claiming success.
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'promote_to_canonical', 'company_memory_entry', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(entry_id.to_string())
    .bind(sqlx::types::Json(with_governance(
        json!({
            "doc_path": &doc_path,
            "kind": kind.label(),
            "entry_id": entry_id,
            "was_already_canonical": existing_path.is_some(),
        }),
        &governance,
    )))
    .execute(&mut *finish_tx)
    .await
    .map_err(db_err)?;
    finish_tx.commit().await.map_err(db_err)?;

    tracing::info!(
        target: "hsm.canonical_promotion",
        entry_id = %entry_id,
        company_id = %company_id,
        doc_path = %doc_path,
        promoted_by = %actor,
        "memory entry promoted to canonical"
    );

    Ok(Json(json!({
        "entry_id": entry_id,
        "canonical_doc_path": doc_path,
        "status": "promoted",
        "governance": governance,
    })))
}

async fn record_canonical_promotion_failure(
    pool: &PgPool,
    company_id: Uuid,
    entry_id: Uuid,
    claim_id: Uuid,
    actor: &str,
    governance: &Value,
    error: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let safe_error = redact_secret_text(error);
    let mut tx = pool.begin().await.map_err(db_err)?;
    let updated = sqlx::query(
        r#"UPDATE company_memory_entries
           SET canonical_promotion_state='failed', canonical_promotion_claim=NULL,
               canonical_promotion_error=$4, updated_at=now()
           WHERE id=$1 AND company_id=$2 AND canonical_promotion_claim=$3"#,
    )
    .bind(entry_id)
    .bind(company_id)
    .bind(claim_id)
    .bind(&safe_error)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"canonical promotion claim was superseded while recording failure"}),
            ),
        ));
    }
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,'canonical_promotion_git_failed','company_memory_entry',$3,$4,'high','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(entry_id.to_string())
    .bind(sqlx::types::Json(with_governance(
        json!({"claim_id":claim_id,"error":safe_error}),
        governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)
}

// ── API: list canonical promotions ───────────────────────────────────────────

async fn list_canonical_promotions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;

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

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "governance tests stay beside the canonical-promotion route while supporting production helpers follow"
)]
mod governance_tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    async fn repo_env_lock() -> tokio::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await
    }

    #[test]
    fn legacy_memory_is_redacted_before_becoming_a_git_document() {
        let secret = "sk_live_canonical_secret_123456789";
        let (title, body) = canonical_memory_content(
            &format!("Decision containing {secret}"),
            &format!("Never commit {secret} to Git"),
        );
        assert!(!title.contains(secret));
        assert!(!body.contains(secret));
        assert!(title.contains("Decision containing"));
    }

    fn init_git_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp repo");
        for args in [
            vec!["init"],
            vec!["config", "user.email", "canonical-tests@example.invalid"],
            vec!["config", "user.name", "Canonical Tests"],
        ] {
            let output = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .expect("git command");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        dir
    }

    #[test]
    fn canonical_paths_are_unique_for_same_day_same_slug_promotions() {
        let repo = init_git_repo();
        let company_id = Uuid::new_v4();
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();
        let first = write_and_commit_decision(
            repo.path(),
            &WriteDecisionInput {
                company_id,
                entry_id: first_id,
                slug: "same title",
                title: "Same title",
                body: "First",
                kind: DocKind::Decision,
                promoted_by: "owner",
            },
        )
        .expect("first promotion");
        let second = write_and_commit_decision(
            repo.path(),
            &WriteDecisionInput {
                company_id,
                entry_id: second_id,
                slug: "same title",
                title: "Same title",
                body: "Second",
                kind: DocKind::Decision,
                promoted_by: "owner",
            },
        )
        .expect("second promotion");
        assert_ne!(
            first, second,
            "distinct entries must never share a canonical path"
        );
        assert!(repo.path().join(first).is_file());
        assert!(repo.path().join(second).is_file());
    }

    #[test]
    fn dirty_index_is_rejected_before_any_canonical_file_is_written() {
        let repo = init_git_repo();
        std::fs::write(repo.path().join("operator.txt"), "operator work").unwrap();
        let added = Command::new("git")
            .args(["add", "operator.txt"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(added.status.success());
        let result = write_and_commit_decision(
            repo.path(),
            &WriteDecisionInput {
                company_id: Uuid::new_v4(),
                entry_id: Uuid::new_v4(),
                slug: "must not appear",
                title: "Must not appear",
                body: "Body",
                kind: DocKind::Decision,
                promoted_by: "owner",
            },
        );
        assert!(result.is_err());
        assert!(
            !repo.path().join("docs/company-os/decisions").exists(),
            "a refused promotion must leave no workspace artifact"
        );
    }

    #[test]
    fn failed_commit_cleans_only_its_path_and_can_be_retried() {
        let repo = init_git_repo();
        for key in ["user.name", "user.email"] {
            let unset = Command::new("git")
                .args(["config", "--local", "--unset-all", key])
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(unset.status.success());
        }
        let use_config_only = Command::new("git")
            .args(["config", "--local", "user.useConfigOnly", "true"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(use_config_only.status.success());
        // Empty local values override any developer-global identity, keeping the
        // commit failure deterministic on machines that have ~/.gitconfig set.
        for key in ["user.name", "user.email"] {
            let empty = Command::new("git")
                .args(["config", "--local", key, ""])
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(empty.status.success());
        }

        let entry_id = Uuid::new_v4();
        let input = WriteDecisionInput {
            company_id: Uuid::new_v4(),
            entry_id,
            slug: "retry after hook failure",
            title: "Retry after hook failure",
            body: "Body",
            kind: DocKind::Decision,
            promoted_by: "owner",
        };
        let expected = PathBuf::from(format!(
            "docs/company-os/decisions/{}-retry-after-hook-failure-{entry_id}.md",
            Utc::now().format("%Y-%m-%d")
        ));

        let failed = write_and_commit_decision(repo.path(), &input);
        assert!(
            failed.is_err(),
            "missing repository identity must fail the commit"
        );
        assert!(
            !repo.path().join(&expected).exists(),
            "failed promotion must restore its pre-call worktree state"
        );
        let staged = Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(staged.status.success());
        assert!(
            String::from_utf8_lossy(&staged.stdout).trim().is_empty(),
            "failed promotion must unstage its own path"
        );

        for (key, value) in [
            ("user.name", "Canonical Tests"),
            ("user.email", "canonical-tests@example.invalid"),
        ] {
            let restored = Command::new("git")
                .args(["config", "--local", key, value])
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(restored.status.success());
        }
        let retried = write_and_commit_decision(repo.path(), &input)
            .expect("retry should succeed without manual Git cleanup");
        assert_eq!(retried, expected);
    }

    #[cfg(unix)]
    #[test]
    fn commit_hook_cannot_sweep_an_unrelated_staged_file_into_canonical_commit() {
        use std::os::unix::fs::PermissionsExt;

        let repo = init_git_repo();
        let hook = repo.path().join(".git/hooks/pre-commit");
        std::fs::write(
            &hook,
            "#!/bin/sh\nprintf 'hook output' > hook-output.txt\ngit add hook-output.txt\n",
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&hook).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&hook, permissions).unwrap();

        let entry_id = Uuid::new_v4();
        let committed_path = write_and_commit_decision(
            repo.path(),
            &WriteDecisionInput {
                company_id: Uuid::new_v4(),
                entry_id,
                slug: "hook isolation",
                title: "Hook isolation",
                body: "Body",
                kind: DocKind::Decision,
                promoted_by: "owner",
            },
        )
        .expect("canonical commit");

        let committed = Command::new("git")
            .args(["show", "--pretty=format:", "--name-only", "HEAD"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(committed.status.success());
        let committed: Vec<String> = String::from_utf8_lossy(&committed.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        assert_eq!(
            committed,
            vec![committed_path.to_string_lossy().to_string()],
            "canonical commit must contain only its generated path"
        );
        assert!(
            !repo.path().join("hook-output.txt").exists(),
            "automated canonical commits must not execute repository hooks"
        );
    }

    #[test]
    fn concurrent_promotions_are_serialized_across_the_git_index() {
        let repo = init_git_repo();
        let root = Arc::new(repo.path().to_path_buf());
        let barrier = Arc::new(Barrier::new(6));
        let company_id = Uuid::new_v4();
        let handles: Vec<_> = (0..6)
            .map(|i| {
                let root = Arc::clone(&root);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let slug = format!("parallel-{i}");
                    let title = format!("Parallel {i}");
                    let entry_id = Uuid::new_v4();
                    barrier.wait();
                    write_and_commit_decision(
                        &root,
                        &WriteDecisionInput {
                            company_id,
                            entry_id,
                            slug: &slug,
                            title: &title,
                            body: "Body",
                            kind: DocKind::Decision,
                            promoted_by: "owner",
                        },
                    )
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(results.iter().all(Result::is_ok), "{results:?}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn canonical_promotion_rejects_an_unauthenticated_actor_before_git_side_effects(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('canonical-auth','Canonical auth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let entry_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries
               (company_id,scope,title,body,source)
               VALUES ($1,'shared','Decision','Body','test') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-canonical-auth"),
            Some(pool),
        );

        let denied = promote_memory_to_canonical(
            State(state),
            Path((company_id, entry_id)),
            HeaderMap::new(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "test-admission".to_string(),
                platform_authority: false,
            }),
            Json(PromoteToCanonicalBody {
                promoted_by: "attacker".into(),
                kind: None,
                force: false,
            }),
        )
        .await;

        assert_eq!(
            denied.expect_err("authentication required").0,
            StatusCode::UNAUTHORIZED
        );
    }

    /// AG-3: `role` on a model-backed agent is a job title, not authority.
    /// An authenticated `admin`-titled agent wired to a model adapter, and
    /// holding no `company_os:memory` delegation, is refused with the
    /// admin-or-delegated message before any git side effect -- the same
    /// shape as the unauthenticated case above, but past authentication and
    /// at the authority check itself.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_promote_without_delegation(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('canonical-model-admin','Canonical model admin') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let admin_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'model-admin','admin') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsm_canonical_model_admin";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES ($1,'model-admin',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_agents SET adapter_type='claude_code' WHERE id=$1")
            .bind(admin_id)
            .execute(&pool)
            .await
            .unwrap();
        let entry_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries
               (company_id,scope,title,body,source)
               VALUES ($1,'shared','Decision','Body','test') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-canonical-model-admin"),
            Some(pool.clone()),
        );

        let refused = promote_memory_to_canonical(
            State(state.clone()),
            Path((company_id, entry_id)),
            headers.clone(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "model-admin".to_string(),
                platform_authority: false,
            }),
            Json(PromoteToCanonicalBody {
                promoted_by: "model-admin".into(),
                kind: None,
                force: false,
            }),
        )
        .await
        .expect_err(
            "a model-backed agent carries no admin authority and holds no memory delegation",
        );
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        assert_eq!(
            refused.1 .0["error"],
            "active owner/admin or company_os:memory delegation required"
        );
        let reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events
             WHERE company_id=$1 AND action='canonical_promotion_refused'
               AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(entry_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("canonical promotion refusal receipt");
        assert_eq!(reason, "owner_admin_or_memory_delegation_required");

        // Positive control: stripping the adapter binding passes this exact
        // gate. The call still fails downstream -- no governance_event exists
        // yet for this entry -- but with a different, later-stage refusal
        // text, proving the AG-3 gate specifically no longer blocks this
        // identity once `adapter_type` is cleared.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(admin_id)
            .execute(&pool)
            .await
            .unwrap();
        let past_the_gate = promote_memory_to_canonical(
            State(state),
            Path((company_id, entry_id)),
            headers,
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "model-admin".to_string(),
                platform_authority: false,
            }),
            Json(PromoteToCanonicalBody {
                promoted_by: "model-admin".into(),
                kind: None,
                force: false,
            }),
        )
        .await
        .expect_err("no governance_event exists for this entry yet");
        assert_eq!(past_the_gate.0, StatusCode::FORBIDDEN);
        assert_eq!(
            past_the_gate.1.0["error"],
            "promote_to_canonical requires a governance_event for this entry; use force:true for operator override"
        );

        // The refused model-backed call never claimed the promotion.
        let promotion_state: String = sqlx::query_scalar(
            "SELECT canonical_promotion_state FROM company_memory_entries WHERE id=$1",
        )
        .bind(entry_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_ne!(promotion_state, "running");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn git_failure_leaves_a_durable_reconcilable_promotion_state(pool: sqlx::PgPool) {
        let _env = repo_env_lock().await;
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('canonical-reconcile','Canonical reconcile') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsm_canonical_reconcile_owner";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES ($1,'owner',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(owner_id)
        .execute(&pool)
        .await
        .unwrap();
        let entry_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries
               (company_id,scope,title,body,source)
               VALUES ($1,'shared','Reconcile me','Durable body','test') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES ($1,'owner','memory_created','company_memory_entry',$2,'{}','info','system')"#,
        )
        .bind(company_id)
        .bind(entry_id.to_string())
        .execute(&pool)
        .await
        .unwrap();

        let bad_repo = std::env::temp_dir().join(format!("hsm-not-a-git-repo-{entry_id}"));
        std::fs::create_dir_all(&bad_repo).unwrap();
        let previous = std::env::var_os("HSM_REPO_ROOT");
        std::env::set_var("HSM_REPO_ROOT", &bad_repo);
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(bad_repo.clone(), Some(pool.clone()));
        let result = promote_memory_to_canonical(
            State(state),
            Path((company_id, entry_id)),
            headers,
            // The actor credited for this promotion comes from
            // `resolve_principal_tx`, which derives it from the token in
            // `headers` — the handler deliberately does not call
            // `revalidate_mutation_admission_tx` (see the comment above the
            // handler) and never compares this extension's `actor` field
            // against the header-derived principal; `admission.require_company`
            // only checks `company_id`. "owner" is used here because it is
            // what the token in `headers` actually resolves to, so the test
            // reaches the git failure below instead of an unrelated
            // authentication refusal.
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".to_string(),
                platform_authority: false,
            }),
            Json(PromoteToCanonicalBody {
                promoted_by: "owner".into(),
                kind: None,
                force: false,
            }),
        )
        .await;
        match previous {
            Some(value) => std::env::set_var("HSM_REPO_ROOT", value),
            None => std::env::remove_var("HSM_REPO_ROOT"),
        }
        let _ = std::fs::remove_dir_all(&bad_repo);

        assert_eq!(
            result.expect_err("git must fail").0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let state: String = sqlx::query_scalar(
            "SELECT canonical_promotion_state FROM company_memory_entries WHERE id=$1",
        )
        .bind(entry_id)
        .fetch_one(&pool)
        .await
        .expect("promotion operation state must survive the git failure");
        assert_eq!(state, "failed");
        let failure_receipt: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM governance_events
               WHERE company_id=$1 AND subject_type='company_memory_entry'
                 AND subject_id=$2 AND action='canonical_promotion_git_failed' AND origin='system')"#,
        )
        .bind(company_id)
        .bind(entry_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(failure_receipt);
    }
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
    // Redact before this rationale becomes a committed git document, exactly
    // like the HTTP promotion path (`canonical_memory_content`): an
    // LLM-produced self-improvement rationale can otherwise carry a secret
    // straight into git history.
    let (title, body) = canonical_memory_content(
        &format!("Self-improvement patch: {patch_kind}"),
        &format!(
            "## Rationale\n\n{rationale}\n\n## Source\n\nproposal_id: `{proposal_id}`\npatch_kind: `{patch_kind}`\n"
        ),
    );

    // write_and_commit_decision is synchronous I/O (file writes, git
    // subprocesses, and a lock loop that can `thread::sleep` for up to 30s);
    // this async fn is called from async handlers, so it must not run
    // directly on a tokio worker thread.
    let write_result = tokio::task::spawn_blocking(move || {
        let input = WriteDecisionInput {
            company_id,
            entry_id: proposal_id,
            slug: &slug,
            title: &title,
            body: &body,
            kind: DocKind::SelfImprovement,
            promoted_by: "self_improvement",
        };
        write_and_commit_decision(&root, &input)
    })
    .await;

    match write_result {
        Ok(Ok(path)) => {
            tracing::info!(
                target: "hsm.canonical_promotion",
                proposal_id = %proposal_id,
                doc_path = %path.display(),
                "compound phase: decision committed to git"
            );
            // Best-effort: stamp canonical_doc_path on the self_improvement_skills row.
            let doc_path = path.to_string_lossy().to_string();
            if let Err(error) = sqlx::query(
                r#"UPDATE self_improvement_skills
                   SET canonical_doc_path = $3, updated_at = now()
                   WHERE company_id = $1 AND proposal_id = $2"#,
            )
            .bind(company_id)
            .bind(proposal_id)
            .bind(&doc_path)
            .execute(pool)
            .await
            {
                tracing::warn!(
                    target: "hsm.canonical_promotion",
                    proposal_id = %proposal_id,
                    doc_path = %doc_path,
                    error = %error,
                    "compound phase: git commit succeeded but failed to stamp canonical_doc_path"
                );
            }
        }
        Ok(Err(e)) => {
            tracing::warn!(
                target: "hsm.canonical_promotion",
                proposal_id = %proposal_id,
                error = %e,
                "compound phase: git write failed (Postgres record is still authoritative)"
            );
        }
        Err(join_error) => {
            tracing::warn!(
                target: "hsm.canonical_promotion",
                proposal_id = %proposal_id,
                error = %join_error,
                "compound phase: git write task panicked (Postgres record is still authoritative)"
            );
        }
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn canonical_memory_content(title: &str, body: &str) -> (String, String) {
    (redact_secret_text(title), redact_secret_text(body))
}

fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.canonical_promotion", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "internal database error" })),
    )
}
