//! Governed hashline editing over leased workspace files (bead `hsm-io9`
//! integration half; protocol core lives in `crates/hsm-hashline`).
//!
//! Binds the pure hashline protocol to real authority:
//! - `generation` and `fence` come from an active file lease
//!   (`agent_file_leases`), never from the caller's claims;
//! - reads and writes reopen the file under the governed workspace root with
//!   symlink-safe containment (a path that escapes the root after
//!   canonicalization is refused — this is the layer where symlink/rename
//!   evasion dies, per the lease module's documented split);
//! - publishes are atomic (same-directory temp file + rename) and receipted
//!   with the [`hsm_hashline::ChangedFileProof`];
//! - pre-publication refusals leave file contents unchanged and are receipted
//!   as `edit_refused`; a receipt failure after publication explicitly reports
//!   `file_publication_completed_receipt_failed` and requires reconciliation.
//!
//! PROMOTION (bead `hsm-io9`, 2026-07-20): WIRED. The governed coding-worker
//! lane's `edit` and `write` tools now route through [`governed_edit`] /
//! [`governed_write`] at the RLM tools bridge choke point
//! (`rlm_tools_bridge::call_rlm_tool`). Both the in-process RLM REPL worker and
//! the external TypeScript executor reach that one HTTP endpoint, so both use
//! THIS implementation and the direct `str_replace` / `fs::write` handlers are
//! unreachable for edit/write on that lane. Each governed edit auto-acquires a
//! short-lived exclusive lease, applies the anchored hashline op, and releases.
//! (Other in-process `ToolRegistry` consumers — coder_assistant, personal
//! agent, console — are NOT this lane and still dispatch the direct handlers;
//! io9 scopes to the coding-worker lane, per the bead.)
//!
//! Governed size ceiling: `write`/`edit` go through the snapshot (2 MiB) and
//! edit-op (10 000 inserted lines) policies. `edit` builds a MINIMAL op over
//! only the changed line span, so a small edit to a large file is cheap; a
//! whole-file `write` above the ceiling is refused with an explicit error
//! rather than silently truncating.
//!
//! The executor worker's default kernel profile is workspace-read-only, so its
//! only sanctioned publication path is this governed tool bridge. Residual
//! migration work remains outside this lane: other in-process `ToolRegistry`
//! consumers and the optional `claude-harness` Claude-CLI driver's builtin
//! Edit/Write must still converge on the same workspace-effect boundary.

use std::path::{Path, PathBuf};

use crate::tools::file_revision::{require_revision, PublicationGuard, RevisionError};
use anyhow::{anyhow, Context, Result};
use hsm_hashline::{
    apply_edit_for_publish, take_snapshot, AnchorRef, ChangedFileProof, EditOp, EditPolicy,
    EditRequest, Snapshot, SnapshotPolicy,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::agent_file_leases::{
    acquire, active_lease, release, AcquireOutcome, AcquireRequest, Lease, LeaseMode,
};

/// Resolves `rel` under `root` with containment: the final canonical path
/// must stay inside the canonical root. Missing files resolve their parent.
fn resolve_contained(root: &Path, rel: &str) -> Result<PathBuf> {
    hsm_hashline::validate_path(rel).map_err(|error| anyhow!("{error}"))?;
    let root_canon = std::fs::canonicalize(root)
        .with_context(|| format!("workspace root {} must exist", root.display()))?;
    let joined = root_canon.join(rel);
    let check = if joined.exists() {
        std::fs::canonicalize(&joined)?
    } else {
        let parent = joined
            .parent()
            .ok_or_else(|| anyhow!("path has no parent"))?;
        let parent_canon = std::fs::canonicalize(parent)
            .with_context(|| "parent directory must exist inside the workspace")?;
        parent_canon.join(joined.file_name().ok_or_else(|| anyhow!("no file name"))?)
    };
    if !check.starts_with(&root_canon) {
        return Err(anyhow!(
            "path escapes the governed workspace root after resolution"
        ));
    }
    Ok(check)
}

/// Resolve a transport-neutral workspace path for sibling governed effects.
///
/// Hashline remains the containment authority; non-text effects use this same
/// symlink-safe resolution instead of joining paths independently.
pub(crate) fn resolve_workspace_path(root: &Path, rel: &str) -> Result<PathBuf> {
    resolve_contained(root, rel)
}

async fn require_lease(
    pool: &PgPool,
    company_id: Uuid,
    agent_id: &str,
    path: &str,
) -> Result<Lease> {
    active_lease(pool, company_id, agent_id, path)
        .await?
        .ok_or_else(|| anyhow!("no active lease held by {agent_id:?} on {path:?}"))
}

async fn edit_receipt(
    pool: &PgPool,
    company_id: Uuid,
    lease: Option<&Lease>,
    path: &str,
    agent_id: &str,
    event: &str,
    detail: serde_json::Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO company_os_agent_file_lease_events
             (company_id, lease_id, path, agent_id, event, detail)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(company_id)
    .bind(lease.map(|lease| lease.id))
    .bind(path)
    .bind(agent_id)
    .bind(event)
    .bind(&detail)
    .execute(pool)
    .await?;
    // Canonical governance projection, consistent with lease transitions: a
    // refused edit is a warning, a publish is info.
    let severity = if event == "edit_refused" {
        "warning"
    } else {
        "info"
    };
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity)
         VALUES ($1, $2, $3, 'agent_file_lease', $4, $5, $6)",
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(format!("hashline_{event}"))
    .bind(path)
    .bind(sqlx::types::Json(detail))
    .bind(severity)
    .execute(pool)
    .await?;
    Ok(())
}

/// Reads a versioned snapshot of a leased file. Any active lease mode
/// suffices to read; the snapshot carries the lease's generation and fence,
/// so edits computed from it are bound to that exact lease.
pub async fn snapshot_for_edit(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    agent_id: &str,
    path: &str,
) -> Result<Snapshot> {
    let lease = require_lease(pool, company_id, agent_id, path).await?;
    let file = resolve_contained(workspace_root, path)?;
    let bytes = std::fs::read(&file)
        .with_context(|| format!("reading {} through the workspace boundary", file.display()))?;
    take_snapshot(
        path,
        &bytes,
        u64::try_from(lease.generation).unwrap_or(0),
        &lease.fence,
        &SnapshotPolicy::default(),
    )
    .map_err(|error| anyhow!("{error}"))
}

/// Applies a hashline edit under an exclusive lease, atomically, receipted.
///
/// Authority chain: exclusive lease held by this agent → request fence must
/// equal the lease fence → the protocol core revalidates generation, fence,
/// digest, and anchors → atomic same-directory rename publish. Every refusal
/// leaves the file untouched and an `edit_refused` receipt.
pub async fn apply_hashline_edit(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    agent_id: &str,
    request: &EditRequest,
) -> Result<hsm_hashline::ChangedFileProof> {
    apply_hashline_edit_guarded(
        pool,
        workspace_root,
        company_id,
        agent_id,
        request,
        None,
        false,
    )
    .await
}

async fn apply_hashline_edit_guarded(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    agent_id: &str,
    request: &EditRequest,
    held_guard: Option<&PublicationGuard>,
    allow_create: bool,
) -> Result<ChangedFileProof> {
    let refused = |reason: String| json!({ "reason": reason });
    let lease = match require_lease(pool, company_id, agent_id, &request.path).await {
        Ok(lease) => lease,
        Err(error) => {
            edit_receipt(
                pool,
                company_id,
                None,
                &request.path,
                agent_id,
                "edit_refused",
                refused(format!("{error:#}")),
            )
            .await?;
            return Err(error);
        }
    };
    let refuse = |reason: String| async {
        edit_receipt(
            pool,
            company_id,
            Some(&lease),
            &request.path,
            agent_id,
            "edit_refused",
            refused(reason.clone()),
        )
        .await
        .ok();
        Err(anyhow!(reason))
    };
    if lease.mode != LeaseMode::Exclusive {
        return refuse(format!(
            "writes require an exclusive lease; held mode is {:?}",
            lease.mode
        ))
        .await;
    }
    if request.fence != lease.fence {
        return refuse("request fence does not match the active lease fence".to_owned()).await;
    }

    let file = resolve_contained(workspace_root, &request.path)?;
    let acquired_guard;
    let guard = match held_guard {
        Some(guard) => guard,
        None => {
            acquired_guard = match PublicationGuard::acquire(&file) {
                Ok(guard) => guard,
                Err(error) => return refuse(error.to_string()).await,
            };
            &acquired_guard
        }
    };
    if guard.path() != file {
        return refuse("file_revision_conflict: resolved publication path changed".into()).await;
    }
    let current = match guard.read(2 * 1024 * 1024) {
        Ok(current) => current,
        Err(error) => return refuse(error.to_string()).await,
    };
    if current.is_none() && !allow_create {
        return refuse("file_revision_conflict: document no longer exists".into()).await;
    }
    let created = current.is_none();
    let current = current.unwrap_or_default();
    let outcome = match apply_edit_for_publish(
        &current,
        u64::try_from(lease.generation).unwrap_or(0),
        &lease.fence,
        request,
        &EditPolicy::default(),
    ) {
        Ok(outcome) => outcome,
        Err(error) => return refuse(format!("protocol rejection: {error}")).await,
    };

    // Atomic publish: same-directory temp + rename, so readers see either
    // the old bytes or the new bytes, never a torn write.
    publish_guarded(guard, &outcome.new_bytes, created)?;

    edit_receipt(
        pool,
        company_id,
        Some(&lease),
        &request.path,
        agent_id,
        "edit_publish",
        serde_json::to_value(&outcome.proof)?,
    )
    .await
    .context("file_publication_completed_receipt_failed: content was published; reconcile evidence before retrying")?;
    Ok(outcome.proof)
}

fn publish_guarded(guard: &PublicationGuard, bytes: &[u8], created: bool) -> Result<()> {
    use std::io::Write;
    guard.verify_path()?;
    let file = guard.path();
    let directory = file.parent().ok_or_else(|| anyhow!("file has no parent"))?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    if !created {
        temp.as_file()
            .set_permissions(std::fs::metadata(file)?.permissions())?;
    }
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if created {
        temp.persist_noclobber(file)
            .map_err(|error| anyhow!("atomic create failed: {error}"))?;
    } else {
        temp.persist(file)
            .map_err(|error| anyhow!("atomic publish failed: {error}"))?;
    }
    Ok(())
}

/// TTL for the short-lived exclusive lease auto-acquired around a single
/// governed tool edit. Long enough to snapshot + apply, short enough that a
/// crashed edit self-heals through `reap_expired` on the next acquire.
const GOVERNED_EDIT_LEASE_TTL_SECONDS: i64 = 60;

/// Outcome of a governed whole-file write routed through hashline.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GovernedFileLeaseReceipt {
    /// Portable workspace path covered by this lease.
    pub path: String,
    /// The exclusive per-path lease generation that fenced this publication.
    pub generation: i64,
    /// Domain-separated digest of the opaque lease fence. The fence itself is
    /// never returned to an untrusted caller after the lease is released.
    pub fence_digest: String,
}

pub(crate) fn lease_receipt(lease: &Lease) -> GovernedFileLeaseReceipt {
    let mut hasher = Sha256::new();
    hasher.update(b"hsm-file-lease-fence-v1:");
    hasher.update(lease.fence.as_bytes());
    GovernedFileLeaseReceipt {
        path: lease.path.clone(),
        generation: lease.generation,
        fence_digest: format!("sha256:{:x}", hasher.finalize()),
    }
}

pub struct GovernedEditResult {
    pub proof: ChangedFileProof,
    /// The target file did not exist and was created by this write.
    pub created: bool,
    /// Lease authority that fenced the published proof.
    pub lease: GovernedFileLeaseReceipt,
}

/// Splits caller content into terminator-free hashline lines.
///
/// A trailing `\n` is the file's EOF terminator (preserved by the protocol),
/// not a final empty line. A per-line trailing `\r` folds a CRLF pair into a
/// content-only line; any other bare `\r`/`\n` is left in place so the
/// protocol's `validate_inserted_lines` rejects it rather than this layer
/// silently normalizing it.
fn split_content_lines(content: &str) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = content
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect();
    if content.ends_with('\n') {
        // The final split element is the empty string after the EOF newline.
        lines.pop();
    }
    lines
}

/// Builds the single anchored op that replaces the whole file's content with
/// `new_lines`, using the first and last snapshot anchors. This is the exact
/// collision-safe form of "overwrite this file": if the file changed since the
/// snapshot, the digest/anchor checks in [`apply_edit_for_publish`] refuse the whole edit.
fn whole_file_ops(snapshot: &Snapshot, new_lines: Vec<String>) -> Vec<EditOp> {
    let count = snapshot.lines.len();
    if count == 0 {
        if new_lines.is_empty() {
            return Vec::new();
        }
        // `Append` is the only anchor-free op; it is what makes an empty file
        // writable at all.
        return vec![EditOp::Append { lines: new_lines }];
    }
    let start = AnchorRef {
        line: snapshot.lines[0].number,
        anchor: snapshot.lines[0].anchor.clone(),
    };
    let end = AnchorRef {
        line: snapshot.lines[count - 1].number,
        anchor: snapshot.lines[count - 1].anchor.clone(),
    };
    if new_lines.is_empty() {
        return vec![EditOp::DeleteRange { start, end }];
    }
    vec![EditOp::ReplaceRange {
        start,
        end,
        lines: new_lines,
    }]
}

/// Acquires an exclusive lease for a single governed edit, mapping a lease
/// conflict to a hard refusal. The acquire path already receipts both the
/// grant and any conflict, so callers do not double-receipt acquisition.
async fn acquire_governed_lease(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
) -> Result<Lease> {
    // Fail path containment BEFORE taking a lease, so a traversal attempt never
    // even mints a fence. `resolve_contained` is also enforced again at apply.
    // A containment refusal is receipted like any other refused edit (no lease,
    // no mutation) so a traversal attempt leaves a governance trail.
    if let Err(error) = resolve_contained(workspace_root, path) {
        edit_receipt(
            pool,
            company_id,
            None,
            path,
            agent_id,
            "edit_refused",
            json!({ "reason": format!("path containment: {error:#}") }),
        )
        .await
        .ok();
        return Err(error);
    }
    match acquire(
        pool,
        AcquireRequest {
            company_id,
            task_id,
            run_id,
            agent_id,
            path,
            mode: LeaseMode::Exclusive,
            ttl_seconds: GOVERNED_EDIT_LEASE_TTL_SECONDS,
        },
    )
    .await?
    {
        AcquireOutcome::Acquired(lease) => Ok(lease),
        AcquireOutcome::Conflict {
            holder_agent_id,
            holder_mode,
            ..
        } => Err(anyhow!(
            "path {path:?} is leased by {holder_agent_id:?} ({holder_mode:?}); governed edit refused"
        )),
    }
}

/// Governed whole-file write: overwrite (or create) `path` with `content`,
/// routed through the hashline protocol under an auto-acquired exclusive
/// lease. This is the governed replacement for the tool layer's direct
/// `fs::write` path — every write is now lease-gated, collision-checked, and
/// receipted, and newline convention / EOF-newline are preserved by the
/// protocol rather than by verbatim bytes.
pub async fn governed_write(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    content: &str,
    expected_file_digest: Option<&str>,
) -> Result<GovernedEditResult> {
    governed_write_for_run(
        pool,
        workspace_root,
        company_id,
        task_id,
        None,
        agent_id,
        path,
        content,
        expected_file_digest,
    )
    .await
}

/// Run-scoped governed whole-file write used by the canonical worker bridge.
/// The run identity is persisted on the short-lived lease before the edit is
/// published, so a later broker review can prove historical edit authority
/// after the lease has been intentionally released.
#[allow(clippy::too_many_arguments)]
pub async fn governed_write_for_run(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    content: &str,
    expected_file_digest: Option<&str>,
) -> Result<GovernedEditResult> {
    governed_write_for_run_with_parent_creation(
        pool,
        workspace_root,
        company_id,
        task_id,
        run_id,
        agent_id,
        path,
        content,
        expected_file_digest,
        true,
    )
    .await
}

/// Run-scoped whole-file write for a caller that already admitted an explicit
/// directory effect. Unlike [`governed_write_for_run`], this never calls
/// `create_dir_all`; a disappeared parent is refused by containment before a
/// lease or publication can occur.
#[allow(clippy::too_many_arguments)]
pub async fn governed_write_existing_parent_for_run(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    content: &str,
    expected_file_digest: Option<&str>,
) -> Result<GovernedEditResult> {
    governed_write_for_run_with_parent_creation(
        pool,
        workspace_root,
        company_id,
        task_id,
        run_id,
        agent_id,
        path,
        content,
        expected_file_digest,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn governed_write_for_run_with_parent_creation(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    content: &str,
    expected_file_digest: Option<&str>,
    create_missing_parents: bool,
) -> Result<GovernedEditResult> {
    // Create any missing parent directories BEFORE acquiring the lease: a new
    // file in a new subtree cannot be leased otherwise, because containment
    // resolution requires the parent to exist. This matches the retired
    // `WriteTool`, which created parent dirs unconditionally. A bad path is
    // refused and receipted here, mirroring the containment refusal below.
    if create_missing_parents {
        if let Err(error) = ensure_workspace_parent_dirs(workspace_root, path) {
            edit_receipt(
                pool,
                company_id,
                None,
                path,
                agent_id,
                "edit_refused",
                json!({ "reason": format!("path containment: {error:#}") }),
            )
            .await
            .ok();
            return Err(error);
        }
    }
    let lease = acquire_governed_lease(
        pool,
        workspace_root,
        company_id,
        task_id,
        run_id,
        agent_id,
        path,
    )
    .await?;
    let outcome = governed_write_locked(
        pool,
        workspace_root,
        company_id,
        agent_id,
        &lease,
        run_id,
        path,
        content,
        expected_file_digest,
    )
    .await;
    if let Some(error) = outcome
        .as_ref()
        .err()
        .and_then(|error| error.downcast_ref::<RevisionError>())
    {
        if task_id.is_some() {
            super::pre_write_guardrails::record_revision_refusal(
                pool,
                company_id,
                task_id,
                run_id,
                error.code,
                &error.message,
            )
            .await;
        }
        edit_receipt(pool, company_id, Some(&lease), path, agent_id, "edit_refused",
            json!({"reason": error.to_string(), "code": error.code, "file_publication_started": false})).await.ok();
    }
    // Release regardless of outcome; a leaked lease would block the next edit
    // until TTL expiry. Release failure must not mask the edit result.
    let _ = release(pool, company_id, &lease.fence).await;
    outcome
}

/// Creates any missing parent directories for `path` under the workspace root,
/// matching the retired `WriteTool`. `path` carries no traversal component
/// (hashline `validate_path` rejects `..`/`.`) so the lexical join stays under
/// the canonical root; `resolve_contained` remains the containment authority
/// afterward and rejects symlink escapes.
fn ensure_workspace_parent_dirs(workspace_root: &Path, path: &str) -> Result<()> {
    hsm_hashline::validate_path(path).map_err(|error| anyhow!("{error}"))?;
    let root_canon = std::fs::canonicalize(workspace_root)
        .with_context(|| format!("workspace root {} must exist", workspace_root.display()))?;
    if let Some(parent) = root_canon.join(path).parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| "creating parent directories inside the workspace")?;
    }
    Ok(())
}

async fn governed_write_locked(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    agent_id: &str,
    lease: &Lease,
    run_id: Option<Uuid>,
    path: &str,
    content: &str,
    expected_file_digest: Option<&str>,
) -> Result<GovernedEditResult> {
    let file = resolve_contained(workspace_root, path)?;
    let guard = PublicationGuard::acquire(&file)?;
    let current = guard.read(2 * 1024 * 1024)?;
    require_revision(current.as_deref(), expected_file_digest)?;
    let created = current.is_none();
    let current = current.unwrap_or_default();
    let snapshot = take_snapshot(
        path,
        &current,
        u64::try_from(lease.generation).unwrap_or(0),
        &lease.fence,
        &SnapshotPolicy::default(),
    )
    .map_err(|error| anyhow!("{error}"))?;
    if let Some(run_id) = run_id {
        super::pre_write_guardrails::validate_run_pre_write(
            pool,
            company_id,
            run_id,
            &file,
            (!created).then_some(current.as_slice()),
            expected_file_digest,
        )
        .await
        .map_err(|message| RevisionError {
            code: "pre_write_guard_refused",
            message,
        })?;
    }
    let ops = whole_file_ops(&snapshot, split_content_lines(content));
    if ops.is_empty() {
        // No protocol operations for empty content. A new file is published only
        // after validation, with no intermediate empty placeholder to roll back.
        let proof = ChangedFileProof {
            path: path.to_owned(),
            old_file_digest: snapshot.file_digest.clone(),
            new_file_digest: snapshot.file_digest,
            old_line_count: 0,
            new_line_count: 0,
            ops_applied: 0,
        };
        if created {
            publish_guarded(&guard, b"", true)?;
        }
        edit_receipt(
            pool,
            company_id,
            Some(lease),
            path,
            agent_id,
            "edit_publish",
            serde_json::to_value(&proof)?,
        )
        .await
        .context("file_publication_completed_receipt_failed: content is current; reconcile evidence before retrying")?;
        return Ok(GovernedEditResult {
            proof,
            created,
            lease: lease_receipt(lease),
        });
    }

    let request = EditRequest {
        path: path.to_owned(),
        expected_file_digest: snapshot.file_digest,
        expected_generation: snapshot.generation,
        fence: snapshot.fence,
        ops,
    };
    let proof = apply_hashline_edit_guarded(
        pool,
        workspace_root,
        company_id,
        agent_id,
        &request,
        Some(&guard),
        created,
    )
    .await?;
    Ok(GovernedEditResult {
        proof,
        created,
        lease: lease_receipt(lease),
    })
}

/// Governed substring edit: replace the first occurrence of `old_string` with
/// `new_string`, routed through hashline under an auto-acquired exclusive
/// lease. This is the governed replacement for the tool layer's direct
/// `content.replacen(..)` + `fs::write` path — the literal `str_replace` the
/// bead forbids on this surface. The substitution itself is byte-identical to
/// the old handler; it is then published as a collision-checked, receipted,
/// whole-file anchored replacement.
pub async fn governed_edit(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    old_string: &str,
    new_string: &str,
    expected_file_digest: Option<&str>,
) -> Result<ChangedFileProof> {
    governed_edit_for_run(
        pool,
        workspace_root,
        company_id,
        task_id,
        None,
        agent_id,
        path,
        old_string,
        new_string,
        expected_file_digest,
    )
    .await
}

/// Run-scoped governed substring edit used by the canonical worker bridge.
#[allow(clippy::too_many_arguments)]
pub async fn governed_edit_for_run(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    old_string: &str,
    new_string: &str,
    expected_file_digest: Option<&str>,
) -> Result<ChangedFileProof> {
    governed_edit_receipted_for_run(
        pool,
        workspace_root,
        company_id,
        task_id,
        run_id,
        agent_id,
        path,
        old_string,
        new_string,
        expected_file_digest,
    )
    .await
    .map(|outcome| outcome.proof)
}

/// Receipted variant of [`governed_edit_for_run`] for callers that need the
/// lease authority alongside the changed-file proof. The legacy wrapper above
/// retains the narrow proof-only API for existing callers.
#[allow(clippy::too_many_arguments)]
pub async fn governed_edit_receipted_for_run(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    agent_id: &str,
    path: &str,
    old_string: &str,
    new_string: &str,
    expected_file_digest: Option<&str>,
) -> Result<GovernedEditResult> {
    let lease = acquire_governed_lease(
        pool,
        workspace_root,
        company_id,
        task_id,
        run_id,
        agent_id,
        path,
    )
    .await?;
    let outcome = governed_edit_locked(
        pool,
        workspace_root,
        company_id,
        agent_id,
        &lease,
        run_id,
        path,
        old_string,
        new_string,
        expected_file_digest,
    )
    .await;
    if let Some(error) = outcome
        .as_ref()
        .err()
        .and_then(|error| error.downcast_ref::<RevisionError>())
    {
        if task_id.is_some() {
            super::pre_write_guardrails::record_revision_refusal(
                pool,
                company_id,
                task_id,
                run_id,
                error.code,
                &error.message,
            )
            .await;
        }
        edit_receipt(pool, company_id, Some(&lease), path, agent_id, "edit_refused",
            json!({"reason": error.to_string(), "code": error.code, "file_publication_started": false})).await.ok();
    }
    let _ = release(pool, company_id, &lease.fence).await;
    outcome.map(|proof| GovernedEditResult {
        proof,
        created: false,
        lease: lease_receipt(&lease),
    })
}

/// Builds the MINIMAL anchored op for replacing the first occurrence of
/// `old_string` with `new_string`: only the line span the occurrence touches is
/// replaced, using that span's snapshot anchors. This keeps a small edit cheap
/// (few inserted lines) rather than expanding it to a whole-file `ReplaceRange`
/// that would hit the edit-op line cap on a large file.
///
/// `current` is the exact bytes the snapshot was taken from (same exclusive
/// lease), so byte offsets map to snapshot line numbers 1:1. The caller has
/// already confirmed `old_string` is present.
fn minimal_replace_op(
    snapshot: &Snapshot,
    current: &str,
    old_string: &str,
    new_string: &str,
) -> Result<Vec<EditOp>> {
    let bytes = current.as_bytes();
    let idx = current
        .find(old_string)
        .ok_or_else(|| anyhow!("old string not found in file"))?;
    // `old_string` is non-empty (guaranteed by the caller), so `last` is a valid
    // byte index of its final byte.
    let last = idx + old_string.len() - 1;
    let count_newlines = |upto: usize| bytes[..upto].iter().filter(|&&b| b == b'\n').count();
    // 1-based line numbers of the first and last bytes of the occurrence.
    let start_line = count_newlines(idx) + 1;
    let end_line = count_newlines(last) + 1;

    // Byte offset where each 1-based line begins (a line starts at 0 or right
    // after a '\n', both UTF-8 char boundaries).
    let mut line_starts = vec![0usize];
    for (offset, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            line_starts.push(offset + 1);
        }
    }
    let span_start = line_starts[start_line - 1];
    let span_end = line_starts.get(end_line).copied().unwrap_or(bytes.len());
    // Replace the occurrence only within its own line span, then re-split that
    // span into terminator-free lines for the anchored op.
    let new_span = current[span_start..span_end].replacen(old_string, new_string, 1);
    let new_lines = split_content_lines(&new_span);

    let start_anchor = snapshot
        .lines
        .get(start_line - 1)
        .ok_or_else(|| anyhow!("snapshot missing line {start_line}"))?;
    let end_anchor = snapshot
        .lines
        .get(end_line - 1)
        .ok_or_else(|| anyhow!("snapshot missing line {end_line}"))?;
    let start = AnchorRef {
        line: start_anchor.number,
        anchor: start_anchor.anchor.clone(),
    };
    let end = AnchorRef {
        line: end_anchor.number,
        anchor: end_anchor.anchor.clone(),
    };
    if new_lines.is_empty() {
        Ok(vec![EditOp::DeleteRange { start, end }])
    } else {
        Ok(vec![EditOp::ReplaceRange {
            start,
            end,
            lines: new_lines,
        }])
    }
}

#[allow(clippy::too_many_arguments)]
async fn governed_edit_locked(
    pool: &PgPool,
    workspace_root: &Path,
    company_id: Uuid,
    agent_id: &str,
    lease: &Lease,
    run_id: Option<Uuid>,
    path: &str,
    old_string: &str,
    new_string: &str,
    expected_file_digest: Option<&str>,
) -> Result<ChangedFileProof> {
    let file = resolve_contained(workspace_root, path)?;
    let guard = PublicationGuard::acquire(&file)?;
    let bytes = guard.read(2 * 1024 * 1024)?;
    require_revision(bytes.as_deref(), expected_file_digest)?;
    let current = String::from_utf8(
        bytes.ok_or_else(|| anyhow!("file_revision_conflict: document no longer exists"))?,
    )?;
    if !current.contains(old_string) {
        let preview: String = old_string.chars().take(50).collect();
        if let Err(receipt_error) = edit_receipt(
            pool,
            company_id,
            Some(lease),
            path,
            agent_id,
            "edit_refused",
            json!({ "reason": format!("old string not found: {preview:?}") }),
        )
        .await
        {
            tracing::warn!(
                target: "hsm.workspace_hashline",
                company_id = %company_id,
                run_id = ?run_id,
                path = %path,
                error = %receipt_error,
                "failed to record old-string-missing workspace edit refusal"
            );
        }
        return Err(anyhow!("old string not found in file: {preview:?}"));
    }

    let snapshot = take_snapshot(
        path,
        current.as_bytes(),
        u64::try_from(lease.generation).unwrap_or(0),
        &lease.fence,
        &SnapshotPolicy::default(),
    )
    .map_err(|error| anyhow!("{error}"))?;
    if let Some(run_id) = run_id {
        super::pre_write_guardrails::validate_run_pre_write(
            pool,
            company_id,
            run_id,
            &file,
            Some(current.as_bytes()),
            expected_file_digest,
        )
        .await
        .map_err(|message| RevisionError {
            code: "pre_write_guard_refused",
            message,
        })?;
    }
    let ops = minimal_replace_op(&snapshot, &current, old_string, new_string)?;
    let request = EditRequest {
        path: path.to_owned(),
        expected_file_digest: snapshot.file_digest,
        expected_generation: snapshot.generation,
        fence: snapshot.fence,
        ops,
    };
    apply_hashline_edit_guarded(
        pool,
        workspace_root,
        company_id,
        agent_id,
        &request,
        Some(&guard),
        false,
    )
    .await
}

#[cfg(test)]
mod tests {
    use hsm_hashline::{AnchorRef, EditOp};

    use super::*;
    use crate::company_os::agent_file_leases::{acquire, release, AcquireOutcome, AcquireRequest};

    async fn lease_for(
        pool: &PgPool,
        company_id: Uuid,
        agent: &str,
        path: &str,
        mode: LeaseMode,
    ) -> Lease {
        match acquire(
            pool,
            AcquireRequest {
                company_id,
                task_id: None,
                run_id: None,
                agent_id: agent,
                path,
                mode,
                ttl_seconds: 600,
            },
        )
        .await
        .unwrap()
        {
            AcquireOutcome::Acquired(lease) => lease,
            AcquireOutcome::Conflict { .. } => panic!("unexpected conflict"),
        }
    }

    fn edit_from(snapshot: &Snapshot, line: u32, replacement: &str) -> EditRequest {
        let entry = &snapshot.lines[line as usize - 1];
        EditRequest {
            path: snapshot.path.clone(),
            expected_file_digest: snapshot.file_digest.clone(),
            expected_generation: snapshot.generation,
            fence: snapshot.fence.clone(),
            ops: vec![EditOp::ReplaceRange {
                start: AnchorRef {
                    line: entry.number,
                    anchor: entry.anchor.clone(),
                },
                end: AnchorRef {
                    line: entry.number,
                    anchor: entry.anchor.clone(),
                },
                lines: vec![replacement.to_owned()],
            }],
        }
    }

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Hashline Co', '/tmp/workspace-hashline', '{}')
               RETURNING id"#,
        )
        .bind(format!("hashline-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn receipts(pool: &PgPool, company_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT event FROM company_os_agent_file_lease_events
             WHERE company_id = $1 ORDER BY id",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn leased_edit_round_trip_publishes_atomically_with_proof(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/f.rs"), "fn a() {}\nfn b() {}\n").unwrap();

        let lease = lease_for(
            &pool,
            company_id,
            "coder-1",
            "src/f.rs",
            LeaseMode::Exclusive,
        )
        .await;
        let snapshot = snapshot_for_edit(&pool, root.path(), company_id, "coder-1", "src/f.rs")
            .await
            .unwrap();
        assert_eq!(
            snapshot.generation,
            u64::try_from(lease.generation).unwrap()
        );
        assert_eq!(snapshot.fence, lease.fence);

        let request = edit_from(&snapshot, 2, "fn b_new() { real(); }");
        let proof = apply_hashline_edit(&pool, root.path(), company_id, "coder-1", &request)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("src/f.rs")).unwrap(),
            "fn a() {}\nfn b_new() { real(); }\n"
        );
        assert_eq!(proof.old_file_digest, snapshot.file_digest);
        assert!(receipts(&pool, company_id)
            .await
            .contains(&"edit_publish".to_owned()));
        release(&pool, company_id, &lease.fence).await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_writer_from_old_snapshot_is_refused_and_receipted(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f.rs"), "one\ntwo\n").unwrap();
        let _lease = lease_for(&pool, company_id, "coder-1", "f.rs", LeaseMode::Exclusive).await;

        let snapshot = snapshot_for_edit(&pool, root.path(), company_id, "coder-1", "f.rs")
            .await
            .unwrap();
        // First edit lands.
        let first = edit_from(&snapshot, 1, "ONE");
        apply_hashline_edit(&pool, root.path(), company_id, "coder-1", &first)
            .await
            .unwrap();
        // Second edit from the SAME (now stale) snapshot must be refused whole.
        let second = edit_from(&snapshot, 2, "TWO");
        let refused = apply_hashline_edit(&pool, root.path(), company_id, "coder-1", &second).await;
        assert!(refused.is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("f.rs")).unwrap(),
            "ONE\ntwo\n",
            "refused edit must leave the published file untouched"
        );
        assert!(receipts(&pool, company_id)
            .await
            .contains(&"edit_refused".to_owned()));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn successor_lease_invalidates_predecessor_snapshots(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f.rs"), "same\n").unwrap();

        let first = lease_for(&pool, company_id, "coder-1", "f.rs", LeaseMode::Exclusive).await;
        let old_snapshot = snapshot_for_edit(&pool, root.path(), company_id, "coder-1", "f.rs")
            .await
            .unwrap();
        release(&pool, company_id, &first.fence).await.unwrap();
        let _second = lease_for(&pool, company_id, "coder-2", "f.rs", LeaseMode::Exclusive).await;

        // coder-1 replays its old snapshot: content identical (ABA), but the
        // lease is gone → no active lease, refused before any file access.
        let replay = edit_from(&old_snapshot, 1, "EVIL");
        let outcome = apply_hashline_edit(&pool, root.path(), company_id, "coder-1", &replay).await;
        assert!(outcome.is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("f.rs")).unwrap(),
            "same\n"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn shared_lease_can_snapshot_but_not_write(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f.rs"), "read only\n").unwrap();
        let _lease = lease_for(&pool, company_id, "reader-1", "f.rs", LeaseMode::Shared).await;

        let snapshot = snapshot_for_edit(&pool, root.path(), company_id, "reader-1", "f.rs")
            .await
            .unwrap();
        let write = edit_from(&snapshot, 1, "sneaky write");
        let outcome = apply_hashline_edit(&pool, root.path(), company_id, "reader-1", &write).await;
        assert!(outcome.is_err());
        assert!(receipts(&pool, company_id)
            .await
            .contains(&"edit_refused".to_owned()));
    }

    /// Acceptance: lease expiry/revocation must stop an in-flight editor. A
    /// snapshot taken under a live lease becomes unusable the moment the lease
    /// expires — the edit is refused before any byte is written.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_lease_cannot_publish_an_edit(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f.rs"), "before\n").unwrap();
        let lease = lease_for(&pool, company_id, "coder-1", "f.rs", LeaseMode::Exclusive).await;
        let snapshot = snapshot_for_edit(&pool, root.path(), company_id, "coder-1", "f.rs")
            .await
            .unwrap();
        let request = edit_from(&snapshot, 1, "after");

        // Lease expires between snapshot and publish (TTL elapsed).
        sqlx::query(
            "UPDATE company_os_agent_file_leases
             SET expires_at = now() - interval '1 second' WHERE id = $1",
        )
        .bind(lease.id)
        .execute(&pool)
        .await
        .unwrap();

        let outcome =
            apply_hashline_edit(&pool, root.path(), company_id, "coder-1", &request).await;
        assert!(outcome.is_err(), "expired lease must not publish");
        assert_eq!(
            std::fs::read_to_string(root.path().join("f.rs")).unwrap(),
            "before\n",
            "refused edit must leave the file byte-identical"
        );
        assert!(receipts(&pool, company_id)
            .await
            .contains(&"edit_refused".to_owned()));
    }

    /// Acceptance: crash boundary. The publish is a same-directory temp +
    /// rename, so a reader concurrent with the write sees either the whole old
    /// file or the whole new one — never a truncated/torn intermediate. This
    /// asserts the invariant that makes that true: no partial content is ever
    /// observable at the published path, and no temp residue is left behind.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn publish_is_atomic_and_leaves_no_temp_residue(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("f.rs");
        std::fs::write(&target, "old-content\n").unwrap();
        let _lease = lease_for(&pool, company_id, "coder-1", "f.rs", LeaseMode::Exclusive).await;
        let snapshot = snapshot_for_edit(&pool, root.path(), company_id, "coder-1", "f.rs")
            .await
            .unwrap();
        let big = "x".repeat(4096);
        let request = edit_from(&snapshot, 1, &big);
        apply_hashline_edit(&pool, root.path(), company_id, "coder-1", &request)
            .await
            .unwrap();

        // Post-publish the file is exactly the new content — never a prefix of
        // it (which is what a torn write would leave).
        let published = std::fs::read_to_string(&target).unwrap();
        assert_eq!(published, format!("{big}\n"));

        // The temp file used for the atomic swap must not survive: a leftover
        // would be an unreferenced partial write inside the governed tree.
        let residue: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "f.rs")
            .collect();
        assert!(residue.is_empty(), "temp residue left behind: {residue:?}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn symlink_escape_is_refused_at_the_boundary(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "outside\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            root.path().join("link.txt"),
        )
        .unwrap();
        let _lease = lease_for(
            &pool,
            company_id,
            "coder-1",
            "link.txt",
            LeaseMode::Exclusive,
        )
        .await;
        let outcome =
            snapshot_for_edit(&pool, root.path(), company_id, "coder-1", "link.txt").await;
        assert!(outcome.is_err(), "symlink out of the root must be refused");
        assert_eq!(
            std::fs::read_to_string(outside.path().join("secret.txt")).unwrap(),
            "outside\n"
        );
    }

    // ---- Governed tool surface (bead hsm-io9): the edit/write path the
    // ToolRegistry and external coding-worker lane now share. These prove the
    // direct str_replace / fs::write path is retired in favor of the hashline
    // protocol, under an auto-acquired-and-released exclusive lease.

    async fn active_lease_count(pool: &PgPool, company_id: Uuid, path: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_agent_file_leases
             WHERE company_id = $1 AND path_key = LOWER($2) AND released_at IS NULL",
        )
        .bind(company_id)
        .bind(path)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn governance_actions(pool: &PgPool, company_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM governance_events
             WHERE company_id = $1 AND subject_type = 'agent_file_lease' ORDER BY id",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_write_creates_file_and_auto_releases_lease(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();

        let outcome = governed_write(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "src/new.rs",
            "fn a() {}\nfn b() {}\n",
            None,
        )
        .await
        .unwrap();

        assert!(outcome.created, "a fresh path must report created=true");
        assert_eq!(
            std::fs::read_to_string(root.path().join("src/new.rs")).unwrap(),
            "fn a() {}\nfn b() {}\n"
        );
        // The write is receipted through the hashline governance projection —
        // evidence a raw fs::write never produced.
        assert!(governance_actions(&pool, company_id)
            .await
            .contains(&"hashline_edit_publish".to_owned()));
        // The short-lived lease is released, so the path is immediately editable.
        assert_eq!(active_lease_count(&pool, company_id, "src/new.rs").await, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_write_overwrites_and_preserves_crlf_convention(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        // Existing file uses CRLF; the governed write supplies LF content.
        std::fs::write(root.path().join("f.txt"), "a\r\nb\r\n").unwrap();

        let outcome = governed_write(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "f.txt",
            "x\ny\nz\n",
            Some(&hsm_hashline::file_digest(b"a\r\nb\r\n")),
        )
        .await
        .unwrap();

        assert!(!outcome.created, "existing path must report created=false");
        // The protocol preserves the file's newline convention rather than
        // writing the caller's bytes verbatim: CRLF stays CRLF.
        assert_eq!(
            std::fs::read_to_string(root.path().join("f.txt")).unwrap(),
            "x\r\ny\r\nz\r\n"
        );
        assert_eq!(active_lease_count(&pool, company_id, "f.txt").await, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_is_str_replace_equivalent_but_receipted(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("m.rs"), "let x = 1;\nlet y = 2;\n").unwrap();

        let proof = governed_edit(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "m.rs",
            "let y = 2;",
            "let y = 42;",
            Some(&hsm_hashline::file_digest(b"let x = 1;\nlet y = 2;\n")),
        )
        .await
        .unwrap();

        // Byte-identical to the old EditTool's replacen on the same inputs.
        assert_eq!(
            std::fs::read_to_string(root.path().join("m.rs")).unwrap(),
            "let x = 1;\nlet y = 42;\n"
        );
        assert_eq!(proof.ops_applied, 1);
        assert!(receipts(&pool, company_id)
            .await
            .contains(&"edit_publish".to_owned()));
        assert_eq!(active_lease_count(&pool, company_id, "m.rs").await, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_missing_old_string_is_refused_and_leaves_file_untouched(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("m.rs"), "let x = 1;\n").unwrap();

        let outcome = governed_edit(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "m.rs",
            "not present",
            "whatever",
            Some(&hsm_hashline::file_digest(b"let x = 1;\n")),
        )
        .await;

        assert!(outcome.is_err(), "absent old_string must refuse");
        assert_eq!(
            std::fs::read_to_string(root.path().join("m.rs")).unwrap(),
            "let x = 1;\n",
            "a refused edit must leave the file byte-identical"
        );
        assert!(receipts(&pool, company_id)
            .await
            .contains(&"edit_refused".to_owned()));
        // Even a refused edit releases its lease.
        assert_eq!(active_lease_count(&pool, company_id, "m.rs").await, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_is_refused_when_another_agent_holds_the_lease(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("shared.rs"), "fn keep() {}\n").unwrap();

        // A different agent holds an exclusive lease on the same path.
        let held = lease_for(
            &pool,
            company_id,
            "other-agent",
            "shared.rs",
            LeaseMode::Exclusive,
        )
        .await;

        let outcome = governed_edit(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "shared.rs",
            "fn keep() {}",
            "fn changed() {}",
            Some(&hsm_hashline::file_digest(b"fn keep() {}\n")),
        )
        .await;

        assert!(
            outcome.is_err(),
            "a governed edit must fail closed on a lease conflict — the collision \
             safety a direct fs::write would have silently ignored"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("shared.rs")).unwrap(),
            "fn keep() {}\n"
        );
        release(&pool, company_id, &held.fence).await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_write_creates_missing_parent_directories(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        // Neither `a` nor `a/b` exists yet — the retired WriteTool created them,
        // and the governed path must too.
        let outcome = governed_write(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "a/b/c.rs",
            "fn deep() {}\n",
            None,
        )
        .await
        .unwrap();
        assert!(outcome.created);
        assert_eq!(
            std::fs::read_to_string(root.path().join("a/b/c.rs")).unwrap(),
            "fn deep() {}\n"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn explicit_parent_variant_refuses_missing_parent_without_creating_it(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();

        let error = governed_write_existing_parent_for_run(
            &pool,
            root.path(),
            company_id,
            None,
            None,
            "rlm_repl",
            "a/b/c.rs",
            "fn deep() {}\n",
            None,
        )
        .await
        .err()
        .expect("an explicit workspace effect may not create its parent directory");

        assert!(
            error.to_string().contains("parent directory must exist"),
            "unexpected refusal: {error:#}"
        );
        assert!(
            !root.path().join("a").exists(),
            "the explicit-parent path must not leave an undeclared directory"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_of_one_line_in_a_large_file_uses_a_minimal_op(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        // A file large enough that a whole-file replace would be wasteful; the
        // edit must touch only the changed span, and every other line survives.
        let original: String = (0..500).map(|n| format!("line {n}\n")).collect();
        std::fs::write(root.path().join("big.txt"), &original).unwrap();

        let proof = governed_edit(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "big.txt",
            "line 250",
            "line 250 CHANGED",
            Some(&hsm_hashline::file_digest(original.as_bytes())),
        )
        .await
        .unwrap();

        assert_eq!(proof.ops_applied, 1);
        // Line count is unchanged: a single in-place line replacement.
        assert_eq!(proof.old_line_count, 500);
        assert_eq!(proof.new_line_count, 500);
        let result = std::fs::read_to_string(root.path().join("big.txt")).unwrap();
        assert!(result.contains("line 250 CHANGED\n"));
        assert!(result.starts_with("line 0\n"));
        assert!(result.ends_with("line 499\n"));
        // Untouched neighbors are intact.
        assert!(result.contains("line 249\nline 250 CHANGED\nline 251\n"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_spanning_two_lines_replaces_only_that_span(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("s.rs"), "one\ntwo\nthree\nfour\n").unwrap();

        governed_edit(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "s.rs",
            "two\nthree",
            "TWO_AND_THREE",
            Some(&hsm_hashline::file_digest(b"one\ntwo\nthree\nfour\n")),
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(root.path().join("s.rs")).unwrap(),
            "one\nTWO_AND_THREE\nfour\n"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refused_write_to_new_path_leaves_no_residual_file(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        // A lone CR is rejected by the protocol's inserted-line validation, so
        // the apply fails after the empty file was created — the cleanup must
        // remove that residue so a refused write leaves the tree untouched.
        let outcome = governed_write(
            &pool,
            root.path(),
            company_id,
            None,
            "rlm_repl",
            "bad.txt",
            "a\rb",
            None,
        )
        .await;
        assert!(outcome.is_err(), "lone CR content must be refused");
        assert!(
            !root.path().join("bad.txt").exists(),
            "a refused create must not leave a residual empty file"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_stale_revision_is_refused_even_without_a_run_contract(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id: Uuid = sqlx::query_scalar("INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Revision task',1) RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("handbook.md");
        std::fs::write(&path, "instructions\nreviewed addition\n").unwrap();
        let stale = hsm_hashline::file_digest(b"instructions\n");
        let result = governed_edit_for_run(
            &pool,
            root.path(),
            company_id,
            Some(task_id),
            None,
            "reviewer",
            "handbook.md",
            "instructions",
            "rules",
            Some(&stale),
        )
        .await;
        assert!(
            result.is_err(),
            "stale edit must refuse without a sealed contract too"
        );
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "instructions\nreviewed addition\n"
        );
        let code: String = sqlx::query_scalar("SELECT detail->>'code' FROM company_os_agent_file_lease_events WHERE company_id=$1 AND event='edit_refused' ORDER BY id DESC LIMIT 1")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(code, "file_revision_conflict");
        let task_code: String = sqlx::query_scalar("SELECT payload->>'code' FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused' ORDER BY seq DESC LIMIT 1")
            .bind(task_id).bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(task_code, "file_revision_conflict");
        assert_eq!(
            active_lease_count(&pool, company_id, "handbook.md").await,
            0
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_write_respects_native_publication_guard(pool: PgPool) {
        let company_id = company(&pool).await;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("handbook.md");
        std::fs::write(&path, "instructions").unwrap();
        let guard = PublicationGuard::acquire(&path).unwrap();
        let result = governed_write_for_run(
            &pool,
            root.path(),
            company_id,
            None,
            None,
            "reviewer",
            "handbook.md",
            "changed",
            Some(&hsm_hashline::file_digest(b"instructions")),
        )
        .await;
        assert!(
            result.is_err(),
            "DB lease must not bypass a native publication guard"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "instructions");
        let code: String = sqlx::query_scalar("SELECT detail->>'code' FROM company_os_agent_file_lease_events WHERE company_id=$1 AND event='edit_refused' ORDER BY id DESC LIMIT 1")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(code, "file_revision_busy");
        assert_eq!(
            active_lease_count(&pool, company_id, "handbook.md").await,
            0
        );
        drop(guard);
    }
}
