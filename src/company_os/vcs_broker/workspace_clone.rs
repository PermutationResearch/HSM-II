//! Governed copy-on-write workspace clones.
//!
//! The y5x clone lifecycle, extracted from `vcs_broker` as one responsibility:
//! the copy-on-write primitive and its probe-and-degrade backend contract, the
//! vault-level filesystem half (prepare, digest-verify, exclusive-rename
//! promote), and the capability-scoped ledger half (register on provision, and
//! ledger-first teardown on deprovision).
//!
//! This module is a child of `vcs_broker` and deliberately reaches into its
//! private surface (`VcsBrokerVault` internals, the broker-private directory
//! and content-tree helpers) via `use super::*`. The trust boundary is
//! unchanged: everything here still runs inside the broker and validates the
//! same invariants it did in the parent file.

use super::*;

/// Evidence of a materialized copy-on-write workspace clone: its governed slug,
/// the backend that served it, the content digest (proven equal to the parent
/// snapshot), and the published clone's device/inode identity. The
/// capability-scoped ledger-registration slice consumes this to record the clone
/// lineage + backend receipt.
#[derive(Clone, Debug)]
pub struct VcsBrokerCloneReceipt {
    clone_slug: String,
    backend: WorkspaceCloneBackend,
    content_digest: String,
    device: u64,
    inode: u64,
}

impl VcsBrokerCloneReceipt {
    /// The governed published slug of the materialized clone.
    pub fn clone_slug(&self) -> &str {
        &self.clone_slug
    }

    /// The copy-on-write backend that served the clone.
    pub fn backend(&self) -> WorkspaceCloneBackend {
        self.backend
    }

    /// The clone's content digest, proven equal to the parent snapshot's.
    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    /// Device identity of the published clone (successor lineage for the ledger).
    pub fn device(&self) -> u64 {
        self.device
    }

    /// Inode identity of the published clone (successor lineage for the ledger).
    pub fn inode(&self) -> u64 {
        self.inode
    }
}

/// A governed request to provision an isolated copy-on-write clone of a parent
/// published workspace. The identity fields are the CLONE's own scope — its
/// agent, generation, and slug — under which the caller (the orchestrator
/// forking the subagent) has already issued a capability; the ledger
/// registration asserts it and never creates it.
#[derive(Clone, Debug)]
pub struct VcsBrokerCloneRequest {
    pub capability_hash: String,
    pub company_id: Uuid,
    pub repository_id: Uuid,
    pub repository_generation: u64,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub agent_id: String,
    pub generation: u64,
    pub backend: VcsBackendKind,
    pub parent_slug: String,
    pub clone_slug: String,
    pub force_fallback: bool,
}

struct VcsBrokerPreparedClone {
    publication_directory: std::fs::File,
    prepared_root: PathBuf,
    clone_name: std::ffi::CString,
    prepared_name: std::ffi::CString,
    clone_slug: String,
    backend: WorkspaceCloneBackend,
    content_digest: String,
    successor_device: u64,
    successor_inode: u64,
}

impl VcsBrokerVault {
    /// Provisions an isolated copy-on-write clone of an existing published
    /// workspace under the governed `published/` root. The clone is a faithful
    /// snapshot of its parent (digest-verified), lands as a private broker
    /// directory under its own governed slug, and is promoted with the same
    /// exclusive-rename discipline as an initial publication. This is the
    /// filesystem half of governed clone provisioning; capability-scoped ledger
    /// registration of the clone lineage + backend is layered on separately.
    pub fn clone_published_workspace(
        &self,
        parent_slug: &str,
        clone_slug: &str,
        force_fallback: bool,
    ) -> Result<VcsBrokerCloneReceipt, String> {
        let prepared = self.prepare_clone_content(parent_slug, clone_slug, force_fallback)?;
        self.promote_prepared_clone(prepared)
    }

    fn prepare_clone_content(
        &self,
        parent_slug: &str,
        clone_slug: &str,
        force_fallback: bool,
    ) -> Result<VcsBrokerPreparedClone, String> {
        if !is_governed_workspace_slug(parent_slug) {
            return Err("VCS broker clone parent is not a governed workspace slug".to_string());
        }
        if !is_governed_workspace_slug(clone_slug) {
            return Err("VCS broker clone target is not a governed workspace slug".to_string());
        }
        if parent_slug == clone_slug {
            return Err("VCS broker clone slug must differ from its parent".to_string());
        }
        let parent_root = self.published.join(parent_slug);
        validate_private_broker_directory(
            &parent_root,
            self.broker_uid,
            self.broker_gid,
            "clone parent workspace",
        )?;
        let parent_digest = digest_broker_content_root(&parent_root)?;
        let clone_target = self.published.join(clone_slug);
        if std::fs::symlink_metadata(&clone_target).is_ok() {
            return Err("VCS broker clone target workspace already exists".to_string());
        }
        let prepared = self.published.join(format!(".clone-{clone_slug}"));
        if std::fs::symlink_metadata(&prepared).is_ok() {
            return Err("VCS broker prepared clone already exists".to_string());
        }
        // The primitive materializes `prepared` itself (clonefile requires a
        // non-existent destination; the fallback creates it) and re-validates it
        // as a private broker directory.
        let backend = clone_broker_content_tree_cow(
            &parent_root,
            &prepared,
            self.broker_uid,
            self.broker_gid,
            force_fallback,
        )?;
        // A clone must reproduce the parent snapshot exactly, or it is not a
        // faithful isolated copy — tear it down rather than promote a drift.
        let clone_digest = digest_broker_content_root(&prepared)?;
        if clone_digest != parent_digest {
            let _ = std::fs::remove_dir_all(&prepared);
            return Err(format!(
                "VCS broker clone content does not match its parent snapshot (parent {parent_digest}, clone {clone_digest})"
            ));
        }
        sync_directory(&prepared)?;
        let successor = std::fs::symlink_metadata(&prepared)
            .map_err(|error| format!("VCS broker clone successor identity failed: {error}"))?;
        let publication_directory =
            open_broker_directory(&self.published, "clone publication parent")?;
        let clone_name = direct_child_c_string(&clone_target, &self.published, "clone workspace")?;
        let prepared_name = direct_child_c_string(&prepared, &self.published, "prepared clone")?;
        Ok(VcsBrokerPreparedClone {
            publication_directory,
            prepared_root: prepared,
            clone_name,
            prepared_name,
            clone_slug: clone_slug.to_string(),
            backend,
            content_digest: clone_digest,
            successor_device: successor.dev(),
            successor_inode: successor.ino(),
        })
    }

    fn promote_prepared_clone(
        &self,
        prepared: VcsBrokerPreparedClone,
    ) -> Result<VcsBrokerCloneReceipt, String> {
        let VcsBrokerPreparedClone {
            publication_directory,
            prepared_root,
            clone_name,
            prepared_name,
            clone_slug,
            backend,
            content_digest,
            successor_device,
            successor_inode,
        } = prepared;
        let clone_target = self.published.join(&clone_slug);
        let visible_parent = std::fs::symlink_metadata(&self.published)
            .map_err(|error| format!("VCS broker clone parent recheck failed: {error}"))?;
        let retained_parent = publication_directory
            .metadata()
            .map_err(|error| format!("VCS broker clone parent descriptor failed: {error}"))?;
        if visible_parent.dev() != retained_parent.dev()
            || visible_parent.ino() != retained_parent.ino()
        {
            return Err("VCS broker clone parent identity changed before rename".to_string());
        }
        if std::fs::symlink_metadata(&clone_target).is_ok() {
            return Err("VCS broker clone target appeared before rename".to_string());
        }
        let successor = std::fs::symlink_metadata(&prepared_root)
            .map_err(|error| format!("VCS broker clone successor recheck failed: {error}"))?;
        if successor.dev() != successor_device || successor.ino() != successor_inode {
            return Err("VCS broker clone successor identity changed before rename".to_string());
        }
        #[cfg(target_os = "macos")]
        if unsafe {
            libc::renameatx_np(
                publication_directory.as_raw_fd(),
                prepared_name.as_ptr(),
                publication_directory.as_raw_fd(),
                clone_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0
        {
            return Err(format!(
                "VCS broker clone exclusive publication failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        #[cfg(not(target_os = "macos"))]
        return Err("VCS broker clone publication requires macOS RENAME_EXCL".to_string());
        sync_directory(&self.published)?;
        validate_private_broker_directory(
            &clone_target,
            self.broker_uid,
            self.broker_gid,
            "clone workspace",
        )?;
        let published = std::fs::symlink_metadata(&clone_target)
            .map_err(|error| format!("VCS broker published clone identity failed: {error}"))?;
        if published.dev() != successor_device || published.ino() != successor_inode {
            return Err("VCS broker published clone identity is ambiguous".to_string());
        }
        Ok(VcsBrokerCloneReceipt {
            clone_slug,
            backend,
            content_digest,
            device: successor_device,
            inode: successor_inode,
        })
    }

    /// Fast-forwards a parent published snapshot to a clone's content, atomically.
    ///
    /// This is the apply half of y5x's reconcile. It is a FAST-FORWARD, not a
    /// three-way merge: the clone's tree becomes the parent's tree wholesale.
    /// Merging divergent edits needs VCS semantics and belongs to the
    /// worktree/jj layer; the CoW layer's job is write isolation, and its honest
    /// reconciliation primitive is "adopt this isolated copy, if nothing moved
    /// underneath it".
    ///
    /// Both digests are compare-and-swap preconditions, not decoration. The
    /// recorded divergence describes one exact pair of trees; if either side has
    /// moved since, the proof no longer describes reality and applying it would
    /// silently discard whatever arrived in between.
    ///
    /// Crash-safe by digest rather than by lock: the caller performs this BEFORE
    /// the ledger write, so a crash in between leaves the parent already holding
    /// the clone's content. A retry detects exactly that — parent already equals
    /// the expected clone digest — and reports `AlreadyApplied` instead of
    /// refusing, so the ledger can still be completed.
    pub fn apply_clone_onto_parent(
        &self,
        parent_slug: &str,
        clone_slug: &str,
        expected_parent_digest: &str,
        expected_clone_digest: &str,
        force_fallback: bool,
    ) -> Result<WorkspaceCloneApplyOutcome, String> {
        if !is_governed_workspace_slug(parent_slug) || !is_governed_workspace_slug(clone_slug) {
            return Err("VCS broker clone apply slug is not governed".to_string());
        }
        if parent_slug == clone_slug {
            return Err("VCS broker clone apply requires distinct slugs".to_string());
        }
        if expected_parent_digest == expected_clone_digest {
            return Err("VCS broker clone apply requires a divergence".to_string());
        }
        let parent_root = self.published.join(parent_slug);
        let clone_root = self.published.join(clone_slug);
        validate_private_broker_directory(
            &parent_root,
            self.broker_uid,
            self.broker_gid,
            "clone apply parent",
        )?;
        validate_private_broker_directory(
            &clone_root,
            self.broker_uid,
            self.broker_gid,
            "clone apply source",
        )?;

        let live_parent_digest = digest_broker_content_root(&parent_root)?;
        if live_parent_digest == expected_clone_digest {
            // The swap already landed and the process died before the ledger
            // write. Nothing to do on disk; let the caller finish the receipt.
            return Ok(WorkspaceCloneApplyOutcome::AlreadyApplied);
        }
        if live_parent_digest != expected_parent_digest {
            return Err(
                "VCS broker clone apply refused: the parent snapshot moved since the recorded \
                 divergence"
                    .to_string(),
            );
        }
        let live_clone_digest = digest_broker_content_root(&clone_root)?;
        if live_clone_digest != expected_clone_digest {
            return Err(
                "VCS broker clone apply refused: the clone moved since the recorded divergence"
                    .to_string(),
            );
        }

        let staged = self.published.join(format!(".reconcile-{parent_slug}"));
        if std::fs::symlink_metadata(&staged).is_ok() {
            return Err("VCS broker prepared reconciliation already exists".to_string());
        }
        // Stage a copy of the CLONE rather than renaming the clone itself: the
        // clone stays a live published artifact with its own ledger row until it
        // is torn down, and the swap must not consume it.
        clone_broker_content_tree_cow(
            &clone_root,
            &staged,
            self.broker_uid,
            self.broker_gid,
            force_fallback,
        )?;
        let staged_digest = digest_broker_content_root(&staged)?;
        if staged_digest != expected_clone_digest {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(format!(
                "VCS broker staged reconciliation does not match the clone (expected \
                 {expected_clone_digest}, staged {staged_digest})"
            ));
        }
        sync_directory(&staged)?;

        let publication_directory =
            open_broker_directory(&self.published, "clone apply publication parent")?;
        let parent_name =
            direct_child_c_string(&parent_root, &self.published, "clone apply parent")?;
        let staged_name =
            direct_child_c_string(&staged, &self.published, "clone apply staged tree")?;
        let visible_parent = std::fs::symlink_metadata(&self.published)
            .map_err(|error| format!("VCS broker clone apply parent recheck failed: {error}"))?;
        let retained_parent = publication_directory
            .metadata()
            .map_err(|error| format!("VCS broker clone apply parent descriptor failed: {error}"))?;
        if visible_parent.dev() != retained_parent.dev()
            || visible_parent.ino() != retained_parent.ino()
        {
            let _ = std::fs::remove_dir_all(&staged);
            return Err("VCS broker clone apply parent identity changed before swap".to_string());
        }
        // Last-moment recheck: the digests were taken before staging, and staging
        // is not instantaneous.
        if digest_broker_content_root(&parent_root)? != expected_parent_digest {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(
                "VCS broker clone apply refused: the parent snapshot changed during staging"
                    .to_string(),
            );
        }

        #[cfg(target_os = "macos")]
        if unsafe {
            libc::renameatx_np(
                publication_directory.as_raw_fd(),
                parent_name.as_ptr(),
                publication_directory.as_raw_fd(),
                staged_name.as_ptr(),
                libc::RENAME_SWAP,
            )
        } != 0
        {
            let error = std::io::Error::last_os_error();
            let _ = std::fs::remove_dir_all(&staged);
            return Err(format!(
                "VCS broker clone apply atomic swap failed: {error}"
            ));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = std::fs::remove_dir_all(&staged);
            return Err("VCS broker clone apply requires macOS RENAME_SWAP".to_string());
        }

        // After the swap the parent path holds the clone's tree and the staged
        // path holds the superseded parent.
        sync_directory(&self.published)?;
        validate_private_broker_directory(
            &parent_root,
            self.broker_uid,
            self.broker_gid,
            "clone apply result",
        )?;
        let applied_digest = digest_broker_content_root(&parent_root)?;
        if applied_digest != expected_clone_digest {
            return Err("VCS broker clone apply result is ambiguous after swap".to_string());
        }
        // The superseded parent is discarded only after the new content is proven
        // in place, so a failure above leaves both trees recoverable.
        std::fs::remove_dir_all(&staged).map_err(|error| {
            format!("VCS broker superseded parent snapshot cleanup failed: {error}")
        })?;
        sync_directory(&self.published)?;
        Ok(WorkspaceCloneApplyOutcome::Applied {
            previous_parent_digest: expected_parent_digest.to_string(),
            applied_digest,
        })
    }

    /// Tears down a governed published workspace — e.g. a clone whose ledger
    /// registration failed — so no ungoverned artifact is left behind. Idempotent
    /// (a missing target is a no-op) and refuses a non-governed slug.
    pub fn remove_published_workspace(&self, slug: &str) -> Result<(), String> {
        if !is_governed_workspace_slug(slug) {
            return Err("VCS broker published workspace slug is not governed".to_string());
        }
        let target = self.published.join(slug);
        match std::fs::symlink_metadata(&target) {
            Ok(_) => validate_private_broker_directory(
                &target,
                self.broker_uid,
                self.broker_gid,
                "published workspace teardown",
            )?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "VCS broker published workspace teardown metadata failed: {error}"
                ));
            }
        }
        std::fs::remove_dir_all(&target)
            .map_err(|error| format!("VCS broker published workspace teardown failed: {error}"))?;
        sync_directory(&self.published)
    }

    /// Changed-file proof of a governed clone against its parent published
    /// snapshot — the y5x acceptance clause "a clone can be diffed and
    /// reconciled through the broker (changed-file proof against the source
    /// snapshot)".
    ///
    /// Both trees are enumerated with the same traversal the content digest
    /// uses: names ordered by raw bytes, `symlink_metadata` so a link is never
    /// followed, and special files refused. That is deliberate — a proof that
    /// walked the tree differently from the digest could disagree with the
    /// digest provisioning already verified.
    ///
    /// Entries compare by a per-path digest, never by mtime or size, so an
    /// in-place edit that preserves length is still a modification. The entry
    /// kind is part of that digest, so replacing a file with a symlink to
    /// identical bytes reports as modified rather than unchanged. Paths are
    /// keyed by their raw bytes, so two names that differ only outside UTF-8
    /// cannot collapse into one entry.
    ///
    /// Read-only: it inspects both trees and mutates neither, so it is safe
    /// against a live clone.
    pub fn diff_published_workspace_clone(
        &self,
        parent_slug: &str,
        clone_slug: &str,
    ) -> Result<WorkspaceCloneDiff, String> {
        if !is_governed_workspace_slug(parent_slug) || !is_governed_workspace_slug(clone_slug) {
            return Err("VCS broker workspace clone diff slug is not governed".to_string());
        }
        if parent_slug == clone_slug {
            return Err("VCS broker workspace clone diff requires distinct slugs".to_string());
        }
        let parent_root = self.published.join(parent_slug);
        let clone_root = self.published.join(clone_slug);
        validate_private_broker_directory(
            &parent_root,
            self.broker_uid,
            self.broker_gid,
            "workspace clone diff parent",
        )?;
        validate_private_broker_directory(
            &clone_root,
            self.broker_uid,
            self.broker_gid,
            "workspace clone diff clone",
        )?;

        let parent_entries = enumerate_broker_content_entries(&parent_root)?;
        let clone_entries = enumerate_broker_content_entries(&clone_root)?;
        let mut changes = Vec::new();
        for (path, parent_digest) in &parent_entries {
            match clone_entries.get(path) {
                None => changes.push(WorkspaceCloneChange {
                    path: String::from_utf8_lossy(path).into_owned(),
                    kind: WorkspaceCloneChangeKind::Removed,
                    parent_digest: Some(parent_digest.clone()),
                    clone_digest: None,
                }),
                Some(clone_digest) if clone_digest != parent_digest => {
                    changes.push(WorkspaceCloneChange {
                        path: String::from_utf8_lossy(path).into_owned(),
                        kind: WorkspaceCloneChangeKind::Modified,
                        parent_digest: Some(parent_digest.clone()),
                        clone_digest: Some(clone_digest.clone()),
                    })
                }
                Some(_) => {}
            }
        }
        for (path, clone_digest) in &clone_entries {
            if !parent_entries.contains_key(path) {
                changes.push(WorkspaceCloneChange {
                    path: String::from_utf8_lossy(path).into_owned(),
                    kind: WorkspaceCloneChangeKind::Added,
                    parent_digest: None,
                    clone_digest: Some(clone_digest.clone()),
                });
            }
        }
        changes.sort_by(|left, right| left.path.cmp(&right.path));

        Ok(WorkspaceCloneDiff {
            parent_slug: parent_slug.to_string(),
            clone_slug: clone_slug.to_string(),
            parent_digest: digest_broker_content_root(&parent_root)?,
            clone_digest: digest_broker_content_root(&clone_root)?,
            changes,
        })
    }
}

/// How one path in a clone differs from the parent snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceCloneChangeKind {
    Added,
    Modified,
    Removed,
}

impl WorkspaceCloneChangeKind {
    /// Stable wire/ledger token, so a receipt never carries a Debug rendering.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Removed => "removed",
        }
    }
}

/// One changed path in a clone, with the digests on each side. A `Removed`
/// entry has no clone digest and an `Added` entry has no parent digest; a
/// `Modified` entry carries both, which is what makes the change auditable
/// rather than merely asserted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceCloneChange {
    path: String,
    kind: WorkspaceCloneChangeKind,
    parent_digest: Option<String>,
    clone_digest: Option<String>,
}

impl WorkspaceCloneChange {
    /// Path relative to the workspace root.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether the path was added, modified, or removed in the clone.
    pub fn kind(&self) -> WorkspaceCloneChangeKind {
        self.kind
    }

    /// Entry digest on the parent side, absent when the path was added.
    pub fn parent_digest(&self) -> Option<&str> {
        self.parent_digest.as_deref()
    }

    /// Entry digest on the clone side, absent when the path was removed.
    pub fn clone_digest(&self) -> Option<&str> {
        self.clone_digest.as_deref()
    }
}

/// A clone's changed-file proof against its parent snapshot: the whole-tree
/// digest on each side plus the per-path changes between them. The two tree
/// digests are the same value provisioning verified, so a caller can bind this
/// proof to the snapshot it was taken against instead of trusting the path list
/// alone.
#[derive(Clone, Debug)]
pub struct WorkspaceCloneDiff {
    parent_slug: String,
    clone_slug: String,
    parent_digest: String,
    clone_digest: String,
    changes: Vec<WorkspaceCloneChange>,
}

impl WorkspaceCloneDiff {
    /// Governed slug of the parent snapshot the clone was compared against.
    pub fn parent_slug(&self) -> &str {
        &self.parent_slug
    }

    /// Governed slug of the clone.
    pub fn clone_slug(&self) -> &str {
        &self.clone_slug
    }

    /// Whole-tree content digest of the parent snapshot.
    pub fn parent_digest(&self) -> &str {
        &self.parent_digest
    }

    /// Whole-tree content digest of the clone.
    pub fn clone_digest(&self) -> &str {
        &self.clone_digest
    }

    /// Changed paths, ordered by path.
    pub fn changes(&self) -> &[WorkspaceCloneChange] {
        &self.changes
    }

    /// Whether the clone is byte-identical to its parent snapshot. Derived from
    /// the tree digests rather than from an empty change list, so the two can
    /// never disagree.
    pub fn is_unchanged(&self) -> bool {
        self.parent_digest == self.clone_digest
    }
}

/// What an apply actually did. `AlreadyApplied` is not a failure and not a
/// no-op the caller may ignore: it is the crash-recovery path, where the swap
/// landed but the ledger write did not, and the caller must still complete the
/// receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceCloneApplyOutcome {
    Applied {
        previous_parent_digest: String,
        applied_digest: String,
    },
    AlreadyApplied,
}

/// Per-path entry digests for a broker content tree, keyed by the path's raw
/// bytes. Mirrors `digest_broker_content_directory`'s traversal and encoding so
/// the changed-file proof and the whole-tree digest can never disagree about
/// what the tree contains.
fn enumerate_broker_content_entries(
    root: &Path,
) -> Result<std::collections::BTreeMap<Vec<u8>, String>, String> {
    let mut entries = std::collections::BTreeMap::new();
    enumerate_broker_content_directory(root, Path::new(""), &mut entries)?;
    Ok(entries)
}

fn enumerate_broker_content_directory(
    root: &Path,
    relative: &Path,
    entries: &mut std::collections::BTreeMap<Vec<u8>, String>,
) -> Result<(), String> {
    let directory = root.join(relative);
    let mut names = std::fs::read_dir(&directory)
        .map_err(|error| format!("VCS broker clone diff enumeration failed: {error}"))?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|error| format!("VCS broker clone diff entry failed: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    for name in names {
        let child_relative = relative.join(&name);
        let child = root.join(&child_relative);
        let metadata = std::fs::symlink_metadata(&child)
            .map_err(|error| format!("VCS broker clone diff identity failed: {error}"))?;
        let path_bytes = child_relative.as_os_str().as_bytes().to_vec();
        let mut hasher = Sha256::new();
        hasher.update(b"hsm-vcs-broker-clone-entry-v1\0");
        hasher.update(&path_bytes);
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            hasher.update(b"d");
            entries.insert(path_bytes, format!("{:x}", hasher.finalize()));
            enumerate_broker_content_directory(root, &child_relative, entries)?;
        } else if metadata.is_file() && !metadata.file_type().is_symlink() {
            let file = std::fs::File::open(&child)
                .map_err(|error| format!("VCS broker clone diff file failed: {error}"))?;
            let retained = file
                .metadata()
                .map_err(|error| format!("VCS broker clone diff descriptor failed: {error}"))?;
            if retained.dev() != metadata.dev() || retained.ino() != metadata.ino() {
                return Err("VCS broker content changed during clone diff".to_string());
            }
            hasher.update(b"f");
            hasher.update([u8::from(metadata.mode() & 0o111 != 0)]);
            hasher.update(digest_open_file(&file)?.as_bytes());
            entries.insert(path_bytes, format!("{:x}", hasher.finalize()));
        } else if metadata.file_type().is_symlink() {
            let target = std::fs::read_link(&child)
                .map_err(|error| format!("VCS broker clone diff symlink failed: {error}"))?;
            hasher.update(b"l");
            hasher.update(target.as_os_str().as_bytes());
            entries.insert(path_bytes, format!("{:x}", hasher.finalize()));
        } else {
            return Err("VCS broker clone diff rejects special files".to_string());
        }
    }
    Ok(())
}

/// Whether `slug` is a governed workspace slug (`workspace-<32 lowercase hex>`,
/// as produced by `WorkspaceIdentity::slug`). Clone provisioning accepts only
/// governed slugs as parent/target, so a clone can never name an arbitrary
/// `published/` child or escape via path separators.
fn is_governed_workspace_slug(slug: &str) -> bool {
    slug.strip_prefix("workspace-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Copy-on-write backend that materialized a workspace clone. The broker records
/// it so a degrade to a slower path — a cross-device destination, a non-CoW
/// filesystem, or a forced fallback — is explicit and receiptable, never silent.
/// This is the y5x "probe-and-degrade, never assume" contract made observable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceCloneBackend {
    /// APFS `clonefile(2)`: a single-syscall, O(metadata) whole-tree clone.
    AppleClonefile,
    /// Linux reflink (`FICLONE`): O(metadata) per regular file on filesystems
    /// that implement clone ioctls (including XFS and BTRFS; ext4 support is
    /// kernel/filesystem dependent).
    LinuxReflink,
    /// Universal recursive copy: the always-available fallback when no native
    /// copy-on-write primitive applies, or when one is forced for coverage.
    RecursiveCopy,
}

impl WorkspaceCloneBackend {
    /// Stable machine slug for workspace-ledger rows and governance receipts.
    pub fn slug(self) -> &'static str {
        match self {
            Self::AppleClonefile => "apple_clonefile",
            Self::LinuxReflink => "linux_reflink",
            Self::RecursiveCopy => "recursive_copy",
        }
    }

    /// Whether a native copy-on-write primitive served the clone, as opposed to
    /// the full-byte recursive fallback.
    pub fn is_copy_on_write(self) -> bool {
        matches!(self, Self::AppleClonefile | Self::LinuxReflink)
    }
}

/// Materializes `destination` as an isolated clone of the broker-owned,
/// already-validated `source` content tree, preferring a native copy-on-write
/// primitive and degrading to the validated recursive copy when none applies.
///
/// Fixed probe order ("never assume"):
///   1. APFS `clonefile(2)` on macOS — the whole tree in one syscall.
///   2. Linux `FICLONE` reflink — each regular file is cloned while the shared
///      validated traversal recreates directories and contained symlinks.
///   3. Recursive copy — the universal fallback ([`copy_broker_content_tree`]),
///      which re-applies the entry/byte budget and symlink-containment rules.
///
/// A cross-device or non-CoW source makes the native primitive report
/// `ENOTSUP`/`EXDEV`; that degrades to the recursive copy and is surfaced through
/// the returned backend so the caller can receipt it rather than assume a fast
/// clone happened. `force_fallback` takes the recursive path unconditionally,
/// giving deterministic coverage of the degrade path on any filesystem
/// (including APFS, where the native path would otherwise always win).
///
/// `source` MUST be a broker-private, already-validated tree: the native clone
/// reproduces it faithfully without re-walking, so no unvalidated content is
/// introduced. `destination` MUST NOT exist and its parent MUST be broker-owned;
/// the materialized clone is re-checked to be a private broker directory before
/// it is returned.
pub fn clone_broker_content_tree_cow(
    source: &Path,
    destination: &Path,
    broker_uid: u32,
    broker_gid: u32,
    force_fallback: bool,
) -> Result<WorkspaceCloneBackend, String> {
    if std::fs::symlink_metadata(destination).is_ok() {
        return Err("VCS broker workspace clone destination already exists".to_string());
    }
    if !force_fallback {
        if let Some(backend) = try_native_workspace_clone(source, destination)? {
            // Defense in depth: a native clone must land as a private broker
            // directory, exactly like a freshly provisioned workspace. Keep the
            // clone atomic — a rejected clone leaves no partial tree behind.
            if let Err(error) = validate_private_broker_directory(
                destination,
                broker_uid,
                broker_gid,
                "workspace clone",
            ) {
                let _ = std::fs::remove_dir_all(destination);
                return Err(error);
            }
            sync_directory(destination)?;
            return Ok(backend);
        }
    }
    create_private_broker_directory(destination, broker_uid, broker_gid, "workspace clone")?;
    let mut budget = BrokerContentBudget::default();
    if let Err(error) = copy_broker_content_tree(source, source, destination, &mut budget) {
        // Atomic fallback: a rejected copy (forbidden metadata, budget overflow,
        // uncontained symlink) leaves no partial clone for a retry to trip on.
        let _ = std::fs::remove_dir_all(destination);
        return Err(error);
    }
    sync_directory(destination)?;
    Ok(WorkspaceCloneBackend::RecursiveCopy)
}

/// Attempts the platform-native copy-on-write clone. `Ok(None)` is the only
/// non-fatal miss — a non-CoW filesystem or a cross-device source — and means
/// "degrade to the recursive copy"; `Err` is a real failure the caller must not
/// paper over.
#[cfg(target_os = "macos")]
fn try_native_workspace_clone(
    source: &Path,
    destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    let source_c = path_c_string(source, "workspace clone source")?;
    let destination_c = path_c_string(destination, "workspace clone destination")?;
    // flags 0: clone the tree as-is, preserving symlinks as symlinks and the
    // source's broker-private owner and mode.
    let result = unsafe { libc::clonefile(source_c.as_ptr(), destination_c.as_ptr(), 0) };
    if result == 0 {
        return Ok(Some(WorkspaceCloneBackend::AppleClonefile));
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        // Non-CoW filesystem or a cross-device destination: degrade, don't fail.
        // (On macOS EOPNOTSUPP == ENOTSUP, so ENOTSUP covers both.)
        Some(libc::ENOTSUP) | Some(libc::EXDEV) => Ok(None),
        _ => Err(format!("VCS broker workspace clonefile failed: {error}")),
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_reflink_errno_is_fallback(errno: libc::c_int) -> bool {
    matches!(
        errno,
        libc::EOPNOTSUPP | libc::EXDEV | libc::ENOTTY | libc::EINVAL
    )
}

#[cfg(any(target_os = "linux", test))]
fn try_linux_reflink_workspace_clone(
    source: &Path,
    destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    // Linux _IOW(0x94, 9, int), defined by linux/fs.h as FICLONE. Keep the
    // value local to this Linux-only implementation: this ioctl ABI is not a
    // portable Unix interface.
    const FICLONE_IOCTL: libc::c_ulong = 0x4004_9409;

    std::fs::create_dir(destination)
        .map_err(|error| format!("VCS broker Linux reflink root creation failed: {error}"))?;
    if let Err(error) =
        std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o700))
    {
        let _ = std::fs::remove_dir_all(destination);
        return Err(format!(
            "VCS broker Linux reflink root permissions failed: {error}"
        ));
    }

    let mut budget = BrokerContentBudget::default();
    let mut unsupported = false;
    let mut reflinked_files = 0usize;
    let copy_result = copy_broker_content_tree_with(
        source,
        source,
        destination,
        &mut budget,
        &mut |source_path, destination_path| {
            let source_file = std::fs::File::open(source_path)
                .map_err(|error| format!("VCS broker Linux reflink source open failed: {error}"))?;
            let destination_file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(destination_path)
                .map_err(|error| {
                    format!("VCS broker Linux reflink destination open failed: {error}")
                })?;
            let result = unsafe {
                libc::ioctl(
                    destination_file.as_raw_fd(),
                    FICLONE_IOCTL,
                    source_file.as_raw_fd(),
                )
            };
            if result == 0 {
                reflinked_files += 1;
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if error
                .raw_os_error()
                .is_some_and(linux_reflink_errno_is_fallback)
            {
                unsupported = true;
            }
            Err(format!("VCS broker Linux FICLONE failed: {error}"))
        },
    );

    match copy_result {
        Ok(()) if reflinked_files > 0 => Ok(Some(WorkspaceCloneBackend::LinuxReflink)),
        Ok(()) => {
            // An empty/symlink-only tree did not actually probe FICLONE. Do not
            // emit a false native-backend receipt; the ordinary copy is cheap.
            std::fs::remove_dir_all(destination).map_err(|error| {
                format!("VCS broker empty Linux reflink probe cleanup failed: {error}")
            })?;
            Ok(None)
        }
        Err(_) if unsupported => {
            std::fs::remove_dir_all(destination).map_err(|error| {
                format!("VCS broker unsupported Linux reflink cleanup failed: {error}")
            })?;
            Ok(None)
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(destination);
            Err(error)
        }
    }
}

#[cfg(target_os = "linux")]
fn try_native_workspace_clone(
    source: &Path,
    destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    try_linux_reflink_workspace_clone(source, destination)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn try_native_workspace_clone(
    _source: &Path,
    _destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    // Other Unix hosts use the universal recursive copy.
    Ok(None)
}

/// A `CString` of a full filesystem path for the raw clone syscalls, rejecting
/// an interior NUL rather than silently truncating.
fn path_c_string(path: &Path, label: &str) -> Result<std::ffi::CString, String> {
    std::ffi::CString::new(path.as_os_str().as_encoded_bytes().to_owned())
        .map_err(|error| format!("VCS broker {label} path is not valid: {error}"))
}

/// End-to-end governed clone provisioning: materializes an isolated copy-on-write
/// clone of a published parent workspace, then registers it in the durable ledger
/// under the clone's own scoped capability. If ledger registration fails, the
/// just-materialized clone is torn down so no ungoverned published workspace is
/// left behind (full concurrent clone/teardown race handling is a later slice).
/// Returns the clone receipt (slug, backend, digest, identity).
pub async fn provision_governed_workspace_clone(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<VcsBrokerCloneReceipt, String> {
    let receipt = vault.clone_published_workspace(
        &request.parent_slug,
        &request.clone_slug,
        request.force_fallback,
    )?;
    // Parent lineage for the ledger: the parent published workspace is stable
    // across the clone (cloning never mutates it).
    let parent_root = vault.published_root().join(&request.parent_slug);
    let parent = std::fs::symlink_metadata(&parent_root)
        .map_err(|error| format!("VCS broker clone parent lineage stat failed: {error}"))?;
    if let Err(error) =
        register_workspace_clone_ledger(pool, request, &receipt, parent.dev(), parent.ino()).await
    {
        // Registration was refused (e.g. missing clone capability): remove the
        // ungoverned clone so the filesystem and ledger stay consistent.
        let _ = vault.remove_published_workspace(&request.clone_slug);
        return Err(error);
    }
    Ok(receipt)
}

/// Registers a materialized clone in the durable ledger through the governed
/// broker role: SET LOCAL ROLE hsm_vcs_broker, then the capability-asserting
/// SECURITY DEFINER function. A missing or expired clone capability is refused
/// there, and the whole write rolls back.
async fn register_workspace_clone_ledger(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    receipt: &VcsBrokerCloneReceipt,
    parent_device: u64,
    parent_inode: u64,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let parent_device = i64::try_from(parent_device)
        .map_err(|_| "VCS broker clone parent device exceeds the database range".to_string())?;
    let parent_inode = i64::try_from(parent_inode)
        .map_err(|_| "VCS broker clone parent inode exceeds the database range".to_string())?;
    let clone_device = i64::try_from(receipt.device())
        .map_err(|_| "VCS broker clone device exceeds the database range".to_string())?;
    let clone_inode = i64::try_from(receipt.inode())
        .map_err(|_| "VCS broker clone inode exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker clone ledger transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_register_workspace_clone(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.parent_slug.as_str())
    .bind(request.clone_slug.as_str())
    .bind(receipt.backend().slug())
    .bind(receipt.content_digest())
    .bind(parent_device)
    .bind(parent_inode)
    .bind(clone_device)
    .bind(clone_inode)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone ledger registration failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker clone ledger commit failed: {error}"))?;
    Ok(())
}

/// Governed teardown of a provisioned clone: transitions the ledger row to
/// torn_down (recording the retirement authoritatively) and then removes the
/// published clone directory. Ledger-first, so the ledger never claims a live
/// clone that is already gone; a filesystem removal that fails after the ledger
/// transition leaves an orphan dir for a later reconciliation sweep rather than a
/// ledger that over-claims a live clone. Idempotent.
pub async fn deprovision_governed_workspace_clone(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<(), String> {
    teardown_workspace_clone_ledger(pool, request).await?;
    vault.remove_published_workspace(&request.clone_slug)?;
    Ok(())
}

/// Transitions a clone's ledger row to torn_down through the governed broker
/// role: SET LOCAL ROLE hsm_vcs_broker, then the capability-asserting SECURITY
/// DEFINER teardown function. Idempotent for an already torn-down clone.
async fn teardown_workspace_clone_ledger(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker clone teardown transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_teardown_workspace_clone(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.clone_slug.as_str())
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone ledger teardown failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker clone teardown commit failed: {error}"))?;
    Ok(())
}

/// How many changed paths a reconciliation receipt carries. The event log is
/// append-only, so an unbounded list would be permanent bloat; the digests are
/// the proof, and the paths are the human-readable summary of it. The ledger
/// function enforces its own limit rather than trusting this one.
const RECONCILE_EVIDENCE_PATH_LIMIT: usize = 200;

/// Records that a governed clone has diverged from its parent snapshot, with
/// the changed-file proof, and moves the ledger row to `reconciliation_required`.
///
/// This is the ledger half of y5x's "diffed and reconciled through the broker".
/// It states authoritatively that a named clone diverged and binds that claim to
/// the two tree digests. It deliberately does NOT merge the clone's changes back
/// into the parent: CoW addresses write collision, not merge, and applying a
/// divergence is a separate reviewed operation with its own authority.
///
/// A clone that still matches its parent is not an error and not a state
/// change — there is nothing to reconcile, so the diff is returned and the
/// ledger is left alone. Recording `reconciliation_required` for an identical
/// clone would move the state machine on no evidence, and the SQL side refuses
/// it independently.
pub async fn reconcile_governed_workspace_clone(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
) -> Result<WorkspaceCloneDiff, String> {
    let diff = vault.diff_published_workspace_clone(&request.parent_slug, &request.clone_slug)?;
    if diff.is_unchanged() {
        return Ok(diff);
    }
    record_workspace_clone_reconciliation(pool, request, &diff).await?;
    Ok(diff)
}

/// Records a clone divergence only when the live parent still equals an
/// immutable caller-supplied snapshot fingerprint. Run-fork promotion uses
/// the clone's provisioning digest here: without this comparison, a parent
/// that moved before the first diff could be silently accepted as a new base.
///
/// The comparison and the recorded proof use the same `WorkspaceCloneDiff`
/// value. If the parent moves after this read, the later apply CAS refuses it;
/// if it moved before this read, no reconciliation receipt is written.
pub async fn reconcile_governed_workspace_clone_at_parent_digest(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    expected_parent_digest: &str,
) -> Result<WorkspaceCloneDiff, String> {
    let diff = vault.diff_published_workspace_clone(&request.parent_slug, &request.clone_slug)?;
    if diff.parent_digest() != expected_parent_digest {
        return Err(
            "VCS broker clone reconciliation refused: the parent no longer equals the immutable fork-point snapshot"
                .to_owned(),
        );
    }
    if diff.is_unchanged() {
        return Ok(diff);
    }
    record_workspace_clone_reconciliation(pool, request, &diff).await?;
    Ok(diff)
}

/// Applies a recorded divergence: fast-forwards the parent snapshot to the
/// clone's content, then records the outcome as `reconciled`.
///
/// FILESYSTEM FIRST, ledger second — the opposite order from teardown, and for
/// the opposite reason. Teardown is ledger-first because the ledger must never
/// claim a clone is live when it is gone. Apply is filesystem-first because the
/// ledger must never claim content landed when it did not. A crash between the
/// two leaves the parent already holding the clone's content, which a retry
/// detects by digest and completes.
///
/// The two digests are the caller's statement of WHICH divergence is being
/// applied. They are not trusted: the filesystem half uses them as
/// compare-and-swap preconditions against the live trees, and the ledger half
/// independently refuses any pair that does not match a recorded
/// `reconciliation_required` receipt. So a caller cannot apply content that was
/// never proven, and cannot apply a stale proof to a moved tree.
pub async fn apply_governed_workspace_clone_reconciliation(
    vault: &VcsBrokerVault,
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    previous_parent_digest: &str,
    applied_digest: &str,
) -> Result<WorkspaceCloneApplyOutcome, String> {
    // Authorize BEFORE touching the filesystem. Without this the ordering has a
    // sharp edge: an apply for a divergence nobody recorded would swap the
    // parent tree and only then be refused, leaving the parent changed with no
    // receipt. The ledger answers "is this exact divergence applyable" first.
    assert_workspace_clone_divergence_ledger(pool, request, previous_parent_digest, applied_digest)
        .await?;
    let outcome = vault.apply_clone_onto_parent(
        &request.parent_slug,
        &request.clone_slug,
        previous_parent_digest,
        applied_digest,
        request.force_fallback,
    )?;
    complete_workspace_clone_reconciliation_ledger(
        pool,
        request,
        previous_parent_digest,
        applied_digest,
    )
    .await?;
    Ok(outcome)
}

/// Binding for the pre-swap authorization call.
async fn assert_workspace_clone_divergence_ledger(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    previous_parent_digest: &str,
    applied_digest: &str,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool.begin().await.map_err(|error| {
        format!("VCS broker clone apply authorization transaction failed: {error}")
    })?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_assert_workspace_clone_divergence(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.clone_slug.as_str())
    .bind(previous_parent_digest)
    .bind(applied_digest)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone apply is not authorized: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker clone apply authorization commit failed: {error}"))?;
    Ok(())
}

/// Binding for the reconciliation-completion ledger call.
async fn complete_workspace_clone_reconciliation_ledger(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    previous_parent_digest: &str,
    applied_digest: &str,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool.begin().await.map_err(|error| {
        format!("VCS broker clone reconciliation completion transaction failed: {error}")
    })?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_complete_workspace_clone_reconciliation(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.clone_slug.as_str())
    .bind(previous_parent_digest)
    .bind(applied_digest)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone reconciliation completion failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker clone reconciliation completion commit failed: {error}")
    })?;
    Ok(())
}

/// Binding for the reconciliation ledger call: `SET LOCAL ROLE` plus the
/// `SECURITY DEFINER` function in one transaction, matching
/// `teardown_workspace_clone_ledger`.
async fn record_workspace_clone_reconciliation(
    pool: &sqlx::PgPool,
    request: &VcsBrokerCloneRequest,
    diff: &WorkspaceCloneDiff,
) -> Result<(), String> {
    let repository_generation = i64::try_from(request.repository_generation).map_err(|_| {
        "VCS broker clone repository generation exceeds the database range".to_string()
    })?;
    let generation = i64::try_from(request.generation)
        .map_err(|_| "VCS broker clone generation exceeds the database range".to_string())?;
    let backend = match request.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };

    let mut added = 0usize;
    let mut modified = 0usize;
    let mut removed = 0usize;
    for change in diff.changes() {
        match change.kind() {
            WorkspaceCloneChangeKind::Added => added += 1,
            WorkspaceCloneChangeKind::Modified => modified += 1,
            WorkspaceCloneChangeKind::Removed => removed += 1,
        }
    }
    let truncated = diff.changes().len() > RECONCILE_EVIDENCE_PATH_LIMIT;
    let paths: Vec<serde_json::Value> = diff
        .changes()
        .iter()
        .take(RECONCILE_EVIDENCE_PATH_LIMIT)
        .map(|change| serde_json::json!({ "path": change.path(), "kind": change.kind().slug() }))
        .collect();
    // `truncated` is carried explicitly: a reader must be able to tell a
    // 200-path divergence from a 5000-path one that happens to show 200.
    let changes = serde_json::json!({
        "added": added,
        "modified": modified,
        "removed": removed,
        "total": diff.changes().len(),
        "truncated": truncated,
        "paths": paths,
    });

    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker clone reconciliation transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_reconcile_workspace_clone(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(request.capability_hash.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id.as_str())
    .bind(generation)
    .bind(backend)
    .bind(request.clone_slug.as_str())
    .bind(diff.parent_digest())
    .bind(diff.clone_digest())
    .bind(&changes)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker clone ledger reconciliation failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker clone reconciliation commit failed: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::vcs_broker::tests::broker_vault_fixture;
    use sqlx::PgPool;

    fn effective_broker_identity() -> (u32, u32) {
        (unsafe { libc::geteuid() }, unsafe { libc::getegid() })
    }

    #[test]
    fn linux_reflink_probe_degrades_only_for_unsupported_filesystems() {
        for errno in [libc::EOPNOTSUPP, libc::EXDEV, libc::ENOTTY, libc::EINVAL] {
            assert!(linux_reflink_errno_is_fallback(errno), "errno {errno}");
        }
        for errno in [libc::EIO, libc::EPERM, libc::ENOSPC, libc::EROFS] {
            assert!(!linux_reflink_errno_is_fallback(errno), "errno {errno}");
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn linux_reflink_probe_cleans_up_after_hard_failure_on_this_host() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);
        let destination = root.path().join("linux-probe");
        let error = try_linux_reflink_workspace_clone(&source, &destination)
            .expect_err("foreign ioctl is a hard failure on this host");
        assert!(error.contains("FICLONE failed"), "{error}");
        assert!(
            !destination.exists(),
            "hard failure must leave no partial tree"
        );
    }

    /// A broker-private source content tree: a 0700 root holding a 0600 file and
    /// a nested 0700 directory with its own 0600 file.
    fn broker_private_source_tree(root: &Path, uid: u32, gid: u32) -> PathBuf {
        let source = root.join("source");
        super::create_private_broker_directory(&source, uid, gid, "test source").unwrap();
        std::fs::write(source.join("a.txt"), "original\n").unwrap();
        std::fs::set_permissions(source.join("a.txt"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let nested = source.join("nested");
        super::create_private_broker_directory(&nested, uid, gid, "test nested").unwrap();
        std::fs::write(nested.join("b.txt"), "nested\n").unwrap();
        std::fs::set_permissions(nested.join("b.txt"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        source
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn workspace_clone_uses_native_clonefile_and_isolates_writes() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);

        let clone = root.path().join("clone");
        let backend =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap();
        assert_eq!(backend, super::WorkspaceCloneBackend::AppleClonefile);
        assert!(backend.is_copy_on_write());

        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "original\n"
        );
        assert_eq!(
            std::fs::read_to_string(clone.join("nested/b.txt")).unwrap(),
            "nested\n"
        );

        // Copy-on-write isolation: mutating or extending the clone must not reach
        // the source snapshot — the whole point of per-subagent isolation.
        std::fs::write(clone.join("a.txt"), "mutated-in-clone\n").unwrap();
        std::fs::write(clone.join("c-new.txt"), "clone-only\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(source.join("a.txt")).unwrap(),
            "original\n"
        );
        assert!(!source.join("c-new.txt").exists());
    }

    #[test]
    fn workspace_clone_forced_fallback_is_faithful_and_isolated() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);

        let clone = root.path().join("clone-fallback");
        let backend =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, true).unwrap();
        assert_eq!(backend, super::WorkspaceCloneBackend::RecursiveCopy);
        assert!(!backend.is_copy_on_write());

        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "original\n"
        );
        assert_eq!(
            std::fs::read_to_string(clone.join("nested/b.txt")).unwrap(),
            "nested\n"
        );
        // A recursive copy is inherently independent of its source.
        std::fs::write(clone.join("a.txt"), "mutated\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(source.join("a.txt")).unwrap(),
            "original\n"
        );
    }

    #[test]
    fn workspace_clone_fallback_inherits_content_validation() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);
        // Forbidden VCS metadata the recursive copy must reject, proving the
        // fallback inherits the same containment rules as initial provisioning.
        super::create_private_broker_directory(&source.join(".git"), uid, gid, "test forbidden")
            .unwrap();

        let clone = root.path().join("clone-forbidden");
        let error =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, true).unwrap_err();
        assert!(
            error.contains("forbidden VCS metadata"),
            "unexpected error: {error}"
        );
        // The rejected clone is atomic — no partial tree is left behind.
        assert!(!clone.exists());
    }

    #[test]
    fn workspace_clone_refuses_an_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let (uid, gid) = effective_broker_identity();
        let source = broker_private_source_tree(root.path(), uid, gid);
        let clone = root.path().join("clone-existing");
        super::create_private_broker_directory(&clone, uid, gid, "pre-existing").unwrap();

        let error =
            super::clone_broker_content_tree_cow(&source, &clone, uid, gid, false).unwrap_err();
        assert!(
            error.contains("already exists"),
            "unexpected error: {error}"
        );
    }

    /// Materializes a governed published parent workspace (a 0700 broker dir
    /// with a 0600 file) directly under the vault's `published/` root, without
    /// the full envelope/snapshot machinery.
    fn published_parent_workspace(
        vault: &VcsBrokerVault,
        uid: u32,
        gid: u32,
        slug: &str,
    ) -> PathBuf {
        let parent = vault.published_root().join(slug);
        super::create_private_broker_directory(&parent, uid, gid, "test parent").unwrap();
        std::fs::write(parent.join("file.txt"), "parent-content\n").unwrap();
        std::fs::set_permissions(
            parent.join("file.txt"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        parent
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn clone_published_workspace_uses_clonefile_and_isolates() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        let parent =
            published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
        let parent_digest = super::digest_broker_content_root(&parent).unwrap();

        let receipt = vault
            .clone_published_workspace(&parent_slug, &clone_slug, false)
            .unwrap();
        assert_eq!(
            receipt.backend(),
            super::WorkspaceCloneBackend::AppleClonefile
        );
        assert_eq!(receipt.clone_slug(), clone_slug);
        assert_eq!(receipt.content_digest(), parent_digest);

        let clone_root = vault.published_root().join(&clone_slug);
        assert_eq!(
            std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );
        // Isolation: mutating the clone must not reach the parent workspace.
        std::fs::write(clone_root.join("file.txt"), "mutated\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(parent.join("file.txt")).unwrap(),
            "parent-content\n"
        );
    }

    #[test]
    fn clone_published_workspace_forced_fallback_is_faithful_and_isolated() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        let parent =
            published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
        let parent_digest = super::digest_broker_content_root(&parent).unwrap();

        let receipt = vault
            .clone_published_workspace(&parent_slug, &clone_slug, true)
            .unwrap();
        assert_eq!(
            receipt.backend(),
            super::WorkspaceCloneBackend::RecursiveCopy
        );
        assert_eq!(receipt.content_digest(), parent_digest);

        let clone_root = vault.published_root().join(&clone_slug);
        assert_eq!(
            std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );
        std::fs::write(clone_root.join("file.txt"), "mutated\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(parent.join("file.txt")).unwrap(),
            "parent-content\n"
        );
    }

    #[test]
    fn clone_published_workspace_rejects_ungoverned_slugs() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);

        // An ungoverned target slug (path separator) must be refused before any
        // filesystem work — a clone can never name an arbitrary published child.
        let error = vault
            .clone_published_workspace(&parent_slug, "../escape", true)
            .unwrap_err();
        assert!(
            error.contains("governed workspace slug"),
            "unexpected error: {error}"
        );
        // An ungoverned parent slug is likewise refused.
        let error = vault
            .clone_published_workspace("not-a-workspace", &clone_slug, true)
            .unwrap_err();
        assert!(
            error.contains("governed workspace slug"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn clone_published_workspace_refuses_existing_target() {
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent_slug = format!("workspace-{}", "a".repeat(32));
        let clone_slug = format!("workspace-{}", "b".repeat(32));
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &parent_slug);
        super::create_private_broker_directory(
            &vault.published_root().join(&clone_slug),
            identity.uid(),
            identity.gid(),
            "pre-existing clone",
        )
        .unwrap();

        let error = vault
            .clone_published_workspace(&parent_slug, &clone_slug, false)
            .unwrap_err();
        assert!(
            error.contains("already exists"),
            "unexpected error: {error}"
        );
    }

    struct CloneLedgerScope {
        company_id: Uuid,
        repository_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
        parent_slug: String,
        clone_slug: String,
    }

    /// Sets up the FK prerequisites for a clone-ledger registration — a company,
    /// task, agent run, and a registered repository (generation 7) — and derives
    /// governed parent/clone workspace slugs. Does NOT issue the clone
    /// capability; each test issues (or withholds) it to exercise the gate.
    async fn clone_ledger_scope(pool: &PgPool, marker: &str) -> CloneLedgerScope {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Clone provisioning', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let repository_id = Uuid::new_v4();
        let parent = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id),
            task_id,
            run_id,
            "parent-agent",
            3,
        )
        .unwrap();
        let clone = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            crate::company_os::vcs_backend::RepositoryIdentity::new(company_id, repository_id),
            task_id,
            run_id,
            "clone-agent",
            3,
        )
        .unwrap();
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind("0".repeat(64))
            .execute(&mut *admin)
            .await
            .unwrap();
        admin.commit().await.unwrap();
        CloneLedgerScope {
            company_id,
            repository_id,
            task_id,
            run_id,
            parent_slug: parent.slug().to_string(),
            clone_slug: clone.slug().to_string(),
        }
    }

    /// Issues the clone's own scoped capability (agent `clone-agent`, generation
    /// 3, the clone's slug) — the per-clone capability the broker asserts.
    async fn issue_clone_capability(
        pool: &PgPool,
        scope: &CloneLedgerScope,
        capability_hash: &str,
    ) {
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,7,$4,$5,'clone-agent',3,'git',$6, now() + interval '1 hour')"#,
        )
        .bind(capability_hash)
        .bind(scope.company_id)
        .bind(scope.repository_id)
        .bind(scope.task_id)
        .bind(scope.run_id)
        .bind(&scope.clone_slug)
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();
    }

    /// Registers the clone through the governed broker path: SET LOCAL ROLE
    /// hsm_vcs_broker, then the capability-asserting SECURITY DEFINER function.
    async fn register_clone(
        pool: &PgPool,
        scope: &CloneLedgerScope,
        capability_hash: &str,
        clone_backend: &str,
    ) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *tx)
            .await
            .unwrap();
        let result = sqlx::query(
            r#"SELECT company_vcs_broker_register_workspace_clone(
               $1,$2,$3,7,$4,$5,'clone-agent',3,'git',$6,$7,$8,$9,10,20,30,40)"#,
        )
        .bind(capability_hash)
        .bind(scope.company_id)
        .bind(scope.repository_id)
        .bind(scope.task_id)
        .bind(scope.run_id)
        .bind(&scope.parent_slug)
        .bind(&scope.clone_slug)
        .bind(clone_backend)
        .bind("0".repeat(64))
        .execute(&mut *tx)
        .await;
        match result {
            Ok(_) => {
                tx.commit().await.unwrap();
                Ok(())
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_records_row_and_created_event(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-ok").await;
        issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;
        register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
            .await
            .unwrap();

        let (parent, clone_backend, state): (String, String, String) = sqlx::query_as(
            "SELECT parent_workspace_slug, clone_backend, state
               FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(parent, scope.parent_slug);
        assert_eq!(clone_backend, "apple_clonefile");
        assert_eq!(state, "created");

        // Exactly one append-only 'created' event carries the backend slug.
        let (kind, event_backend): (String, String) = sqlx::query_as(
            "SELECT kind, evidence->>'clone_backend'
               FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(kind, "created");
        assert_eq!(event_backend, "apple_clonefile");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_without_capability_is_refused(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-nocap").await;
        // No capability issued for the clone scope -> assert_capability refuses.
        let error = register_clone(&pool, &scope, &"c".repeat(64), "recursive_copy")
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("capability"),
            "unexpected error: {error}"
        );
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_is_idempotent(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-idem").await;
        issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;
        register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
            .await
            .unwrap();
        // An identical re-registration collapses to a no-op: still one row, one
        // event, no second receipt.
        register_clone(&pool, &scope, &"c".repeat(64), "apple_clonefile")
            .await
            .unwrap();
        let rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 1);
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn register_workspace_clone_direct_dml_is_blocked(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-ledger-dml").await;
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *tx)
            .await
            .unwrap();
        // A direct INSERT (bypassing the SECURITY DEFINER function) must be
        // refused by the ledger DML guard even as the broker role.
        let error = sqlx::query(
            r#"INSERT INTO company_vcs_broker_workspace_clones
               (company_id, clone_workspace_slug, parent_workspace_slug, repository_id,
                repository_generation, task_id, run_id, agent_id, generation, backend,
                clone_backend, content_digest, parent_device, parent_inode,
                clone_device, clone_inode)
               VALUES ($1,$2,$3,$4,7,$5,$6,'clone-agent',3,'git','apple_clonefile',$7,10,20,30,40)"#,
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .bind(&scope.parent_slug)
        .bind(scope.repository_id)
        .bind(scope.task_id)
        .bind(scope.run_id)
        .bind("0".repeat(64))
        .execute(&mut *tx)
        .await
        .unwrap_err();
        // The broker role has EXECUTE on the register function but NO table-DML
        // grant, so a direct write is refused at the privilege check; the
        // direct-DML trigger guard is the second layer (for the ledger owner).
        let message = error.to_string();
        assert!(
            message.contains("permission denied")
                || message.contains("direct Company OS VCS ledger DML is not permitted"),
            "unexpected error: {error}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provision_governed_workspace_clone_materializes_and_registers(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-wire-ok").await;
        issue_clone_capability(&pool, &scope, &"c".repeat(64)).await;

        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        let parent =
            published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);
        let parent_digest = super::digest_broker_content_root(&parent).unwrap();

        let request = super::VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id: scope.company_id,
            repository_id: scope.repository_id,
            repository_generation: 7,
            task_id: scope.task_id,
            run_id: scope.run_id,
            agent_id: "clone-agent".to_string(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: scope.parent_slug.clone(),
            clone_slug: scope.clone_slug.clone(),
            // Forced fallback keeps the backend deterministic across filesystems.
            force_fallback: true,
        };
        let receipt = super::provision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        assert_eq!(receipt.clone_slug(), scope.clone_slug);
        assert_eq!(receipt.content_digest(), parent_digest);

        // Filesystem: the clone is published under its own slug and faithful.
        let clone_root = vault.published_root().join(&scope.clone_slug);
        assert_eq!(
            std::fs::read_to_string(clone_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );

        // Ledger: exactly one clone row + 'created' event carrying the backend.
        let (clone_backend, state): (String, String) = sqlx::query_as(
            "SELECT clone_backend, state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(clone_backend, "recursive_copy");
        assert_eq!(state, "created");
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provision_governed_workspace_clone_tears_down_on_ledger_refusal(pool: PgPool) {
        let scope = clone_ledger_scope(&pool, "clone-wire-noreg").await;
        // Deliberately DO NOT issue the clone capability: registration is refused
        // AFTER the clone is materialized, so the clone must be torn down.
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);

        let request = super::VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id: scope.company_id,
            repository_id: scope.repository_id,
            repository_generation: 7,
            task_id: scope.task_id,
            run_id: scope.run_id,
            agent_id: "clone-agent".to_string(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: scope.parent_slug.clone(),
            clone_slug: scope.clone_slug.clone(),
            force_fallback: true,
        };
        let error = super::provision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap_err();
        assert!(error.contains("capability"), "unexpected error: {error}");
        // No ungoverned artifact survives: the published clone is gone and the
        // ledger has no row.
        assert!(!vault.published_root().join(&scope.clone_slug).exists());
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clones WHERE company_id=$1",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    }

    /// Provisions a governed clone end-to-end and returns the live vault (with
    /// its backing TempDir kept alive), scope, and request so a test can then
    /// deprovision it. Uses the forced fallback for a deterministic backend.
    async fn provisioned_clone(
        pool: &PgPool,
        marker: &str,
    ) -> (
        tempfile::TempDir,
        VcsBrokerVault,
        CloneLedgerScope,
        super::VcsBrokerCloneRequest,
    ) {
        let scope = clone_ledger_scope(pool, marker).await;
        issue_clone_capability(pool, &scope, &"c".repeat(64)).await;
        let root = broker_vault_fixture();
        let identity = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), identity.uid(), identity.gid()).unwrap();
        published_parent_workspace(&vault, identity.uid(), identity.gid(), &scope.parent_slug);
        let request = super::VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id: scope.company_id,
            repository_id: scope.repository_id,
            repository_generation: 7,
            task_id: scope.task_id,
            run_id: scope.run_id,
            agent_id: "clone-agent".to_string(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: scope.parent_slug.clone(),
            clone_slug: scope.clone_slug.clone(),
            force_fallback: true,
        };
        super::provision_governed_workspace_clone(&vault, pool, &request)
            .await
            .unwrap();
        (root, vault, scope, request)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deprovision_governed_workspace_clone_transitions_and_removes(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-teardown-ok").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        assert!(clone_root.exists());

        super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();

        // Filesystem: the published clone is gone.
        assert!(!clone_root.exists());
        // Ledger: state torn_down, with a 'created' then 'torn_down' event trail.
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "torn_down");
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 ORDER BY sequence",
        )
        .bind(scope.company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(kinds, vec!["created".to_string(), "torn_down".to_string()]);
    }

    /// y5x acceptance: "concurrent clone/teardown races settled transactionally".
    ///
    /// `deprovision_is_idempotent` proves the SEQUENTIAL case — teardown twice, one after the
    /// other. That cannot reach the race, because the interesting window is two teardowns whose
    /// transactions overlap. The teardown function appends its receipt with
    /// `sequence = COALESCE(MAX(sequence), 0) + 1` over an events table whose primary key is
    /// (company_id, clone_workspace_slug, sequence), so two writers that both read the same MAX
    /// would collide on a duplicate key — a 500, not a settled transaction.
    ///
    /// What makes it safe is that the state transition is an `UPDATE ... WHERE state IN
    /// ('created','reconciliation_required')`, which takes the row lock before either writer
    /// reaches the sequence computation. The second transaction blocks there, re-evaluates
    /// against the committed state, matches zero rows, and returns the idempotent no-op without
    /// ever appending an event. This test pins that ordering property, so a future refactor that
    /// moves the receipt append outside the row-locked path fails here rather than in production.
    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_teardowns_settle_transactionally(pool: PgPool) {
        let (_root, vault, scope, request) =
            provisioned_clone(&pool, "clone-teardown-concurrent").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        assert!(clone_root.exists());

        // Overlapping, not sequential: both futures are in flight across their await points, so
        // their database transactions interleave.
        let (first, second) = tokio::join!(
            super::deprovision_governed_workspace_clone(&vault, &pool, &request),
            super::deprovision_governed_workspace_clone(&vault, &pool, &request),
        );

        // Neither may fail. A duplicate-key error here is the race this test exists to catch.
        for (label, outcome) in [("first", &first), ("second", &second)] {
            assert!(
                outcome.is_ok(),
                "concurrent teardown ({label}) must settle, got: {:?}",
                outcome.as_ref().err(),
            );
        }

        assert!(!clone_root.exists(), "the published clone must be removed");
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "torn_down");

        // Exactly one torn_down receipt: the loser appended nothing rather than racing the
        // sequence. Duplicate or missing receipts both fail here.
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            kinds,
            vec!["created".to_string(), "torn_down".to_string()],
            "a concurrent teardown must not duplicate the torn_down receipt"
        );
    }

    /// y5x acceptance: "a clone can be diffed and reconciled through the broker (changed-file
    /// proof against the source snapshot)". A freshly provisioned clone is byte-identical to its
    /// parent, and the proof must say so from the tree digests rather than from an empty list —
    /// an enumeration bug that silently walked nothing would otherwise read as "no changes".
    #[sqlx::test(migrations = "./migrations")]
    async fn diff_of_a_fresh_clone_reports_no_change(pool: PgPool) {
        let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-fresh").await;

        let diff = vault
            .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
            .unwrap();

        assert!(diff.is_unchanged(), "a fresh clone must match its parent");
        assert!(
            diff.changes().is_empty(),
            "unexpected: {:?}",
            diff.changes()
        );
        assert_eq!(diff.parent_digest(), diff.clone_digest());
        assert_eq!(diff.parent_slug(), scope.parent_slug);
        assert_eq!(diff.clone_slug(), scope.clone_slug);
    }

    /// The changed-file proof itself: one path of each kind, with the digests that make each
    /// change auditable rather than merely asserted. `Removed` is produced by advancing the
    /// PARENT rather than deleting from the clone, which is the realistic shape — the snapshot
    /// moved on while the subagent held its isolated copy.
    #[sqlx::test(migrations = "./migrations")]
    async fn diff_proves_added_modified_and_removed_paths(pool: PgPool) {
        let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-changes").await;
        let parent_root = vault.published_root().join(&scope.parent_slug);
        let clone_root = vault.published_root().join(&scope.clone_slug);

        // Modified in the clone: same path, different bytes.
        std::fs::write(clone_root.join("file.txt"), "clone-content\n").unwrap();
        // Added in the clone.
        std::fs::write(clone_root.join("clone-only.txt"), "only-in-clone\n").unwrap();
        // Present in the parent and absent from the clone: the parent advanced.
        std::fs::write(parent_root.join("parent-only.txt"), "only-in-parent\n").unwrap();

        let diff = vault
            .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
            .unwrap();

        assert!(!diff.is_unchanged());
        assert_ne!(diff.parent_digest(), diff.clone_digest());
        let observed: Vec<(&str, &str)> = diff
            .changes()
            .iter()
            .map(|change| (change.path(), change.kind().slug()))
            .collect();
        assert_eq!(
            observed,
            vec![
                ("clone-only.txt", "added"),
                ("file.txt", "modified"),
                ("parent-only.txt", "removed"),
            ],
            "changed-file proof must name every differing path, ordered by path"
        );

        // Digest presence encodes which side each change exists on.
        for change in diff.changes() {
            match change.kind() {
                WorkspaceCloneChangeKind::Added => {
                    assert!(change.parent_digest().is_none(), "{}", change.path());
                    assert!(change.clone_digest().is_some(), "{}", change.path());
                }
                WorkspaceCloneChangeKind::Removed => {
                    assert!(change.parent_digest().is_some(), "{}", change.path());
                    assert!(change.clone_digest().is_none(), "{}", change.path());
                }
                WorkspaceCloneChangeKind::Modified => {
                    assert_ne!(
                        change.parent_digest(),
                        change.clone_digest(),
                        "a modified path must differ on both sides: {}",
                        change.path()
                    );
                }
            }
        }
    }

    /// A same-length edit is the case an mtime or size comparison misses. The proof compares
    /// content digests, so it must still report the modification.
    #[sqlx::test(migrations = "./migrations")]
    async fn diff_detects_a_same_length_edit(pool: PgPool) {
        let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-samelen").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        // "parent-content\n" and "PARENT-CONTENT\n" are the same byte length.
        std::fs::write(clone_root.join("file.txt"), "PARENT-CONTENT\n").unwrap();

        let diff = vault
            .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
            .unwrap();

        assert!(!diff.is_unchanged());
        assert_eq!(diff.changes().len(), 1);
        assert_eq!(diff.changes()[0].path(), "file.txt");
        assert_eq!(diff.changes()[0].kind(), WorkspaceCloneChangeKind::Modified);
    }

    /// The diff inherits the clone lifecycle's containment rules: an ungoverned slug never
    /// reaches the filesystem, so the proof cannot be pointed at an arbitrary `published/` child.
    #[sqlx::test(migrations = "./migrations")]
    async fn diff_refuses_ungoverned_or_identical_slugs(pool: PgPool) {
        let (_root, vault, scope, _request) = provisioned_clone(&pool, "clone-diff-guard").await;

        for (parent, clone, why) in [
            ("../escape", scope.clone_slug.as_str(), "path separator"),
            ("workspace-not-hex", scope.clone_slug.as_str(), "non-hex"),
            (scope.parent_slug.as_str(), "published", "bare name"),
        ] {
            let error = vault
                .diff_published_workspace_clone(parent, clone)
                .unwrap_err();
            assert!(error.contains("not governed"), "{why}: {error}");
        }
        let error = vault
            .diff_published_workspace_clone(&scope.parent_slug, &scope.parent_slug)
            .unwrap_err();
        assert!(error.contains("distinct"), "unexpected: {error}");
    }

    /// Reconciliation records a divergence and binds it to the changed-file proof. The ledger
    /// has carried the `reconciliation_required` state since 20260724020000 and the transition
    /// since 20260724030000, but until now nothing could set it.
    #[sqlx::test(migrations = "./migrations")]
    async fn reconcile_records_the_divergence_and_its_proof(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-ok").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        std::fs::write(clone_root.join("file.txt"), "diverged\n").unwrap();
        std::fs::write(clone_root.join("added.txt"), "new\n").unwrap();

        let diff = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        assert!(!diff.is_unchanged());

        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciliation_required");

        let (kinds, evidence): (Vec<String>, serde_json::Value) = {
            let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
                "SELECT kind, evidence FROM company_vcs_broker_workspace_clone_events
                  WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
            )
            .bind(scope.company_id)
            .bind(&scope.clone_slug)
            .fetch_all(&pool)
            .await
            .unwrap();
            let last = rows.last().unwrap().1.clone();
            (rows.into_iter().map(|row| row.0).collect(), last)
        };
        assert_eq!(
            kinds,
            vec!["created".to_string(), "reconciliation_required".to_string()]
        );
        // The receipt carries the digests, not just a path list: that is what makes the claim
        // bindable to the snapshot it was taken against.
        assert_eq!(evidence["parent_digest"], diff.parent_digest());
        assert_eq!(evidence["clone_digest"], diff.clone_digest());
        assert_eq!(evidence["changes"]["added"], 1);
        assert_eq!(evidence["changes"]["modified"], 1);
        assert_eq!(evidence["changes"]["removed"], 0);
        assert_eq!(evidence["changes"]["truncated"], false);
    }

    /// An unchanged clone has nothing to reconcile. Moving the state machine anyway would
    /// advance it on no evidence, so this is a no-op rather than an error or a transition.
    #[sqlx::test(migrations = "./migrations")]
    async fn reconcile_of_an_unchanged_clone_is_a_no_op(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-noop").await;

        let diff = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        assert!(diff.is_unchanged());

        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "created", "an identical clone must not transition");
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(kinds, vec!["created".to_string()]);
    }

    /// A retried reconciliation of the SAME divergence is idempotent — one receipt, not two.
    /// Keyed on the digest pair rather than on the row state, because the row carries only the
    /// state and cannot tell one divergence from another.
    #[sqlx::test(migrations = "./migrations")]
    async fn reconcile_is_idempotent_for_the_same_divergence(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-reconcile-idem").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        std::fs::write(clone_root.join("file.txt"), "diverged\n").unwrap();

        super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .expect("retrying the same divergence must be a no-op");

        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2
                AND kind='reconciliation_required'",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "a retry must not append a second receipt");
    }

    /// A SECOND, different divergence on an already-reconciling clone fails closed. The state
    /// machine has one `reconciliation_required` state, so appending another proof would leave
    /// two receipts disagreeing about which divergence the state refers to.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_second_distinct_divergence_is_refused(pool: PgPool) {
        let (_root, vault, scope, request) =
            provisioned_clone(&pool, "clone-reconcile-second").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        std::fs::write(clone_root.join("file.txt"), "diverged-once\n").unwrap();
        super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();

        // The clone moves again: a genuinely different divergence.
        std::fs::write(clone_root.join("file.txt"), "diverged-twice\n").unwrap();
        let error = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap_err();
        assert!(
            error.contains("different recorded divergence"),
            "unexpected: {error}"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2
                AND kind='reconciliation_required'",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "the first proof must survive intact");
    }

    /// Reconciliation reasserts the clone's own scoped capability, like every other mutation in
    /// this lifecycle. An unissued capability is refused before the ledger moves.
    #[sqlx::test(migrations = "./migrations")]
    async fn reconcile_without_capability_is_refused(pool: PgPool) {
        let (_root, vault, scope, mut request) =
            provisioned_clone(&pool, "clone-reconcile-nocap").await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        std::fs::write(clone_root.join("file.txt"), "diverged\n").unwrap();
        request.capability_hash = "e".repeat(64);

        let error = super::reconcile_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap_err();
        assert!(error.contains("capability"), "unexpected: {error}");

        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "created");
    }

    /// Diverge a clone and record the divergence, returning the proof digests the apply needs.
    async fn diverged_and_reconciled(
        pool: &PgPool,
        marker: &str,
    ) -> (
        tempfile::TempDir,
        VcsBrokerVault,
        CloneLedgerScope,
        super::VcsBrokerCloneRequest,
        String,
        String,
    ) {
        let (root, vault, scope, request) = provisioned_clone(pool, marker).await;
        let clone_root = vault.published_root().join(&scope.clone_slug);
        std::fs::write(clone_root.join("file.txt"), "clone-wins\n").unwrap();
        std::fs::write(clone_root.join("added.txt"), "from-clone\n").unwrap();
        let diff = super::reconcile_governed_workspace_clone(&vault, pool, &request)
            .await
            .unwrap();
        let parent_digest = diff.parent_digest().to_string();
        let clone_digest = diff.clone_digest().to_string();
        (root, vault, scope, request, parent_digest, clone_digest)
    }

    /// The apply half: the parent snapshot is fast-forwarded to the clone's content atomically,
    /// and the ledger records `reconciled` — distinct from `torn_down`, where the clone was
    /// discarded and the parent never moved.
    #[sqlx::test(migrations = "./migrations")]
    async fn apply_fast_forwards_the_parent_and_records_reconciled(pool: PgPool) {
        let (_root, vault, scope, request, parent_digest, clone_digest) =
            diverged_and_reconciled(&pool, "clone-apply-ok").await;
        let parent_root = vault.published_root().join(&scope.parent_slug);

        let outcome = super::apply_governed_workspace_clone_reconciliation(
            &vault,
            &pool,
            &request,
            &parent_digest,
            &clone_digest,
        )
        .await
        .unwrap();
        assert_eq!(
            outcome,
            super::WorkspaceCloneApplyOutcome::Applied {
                previous_parent_digest: parent_digest.clone(),
                applied_digest: clone_digest.clone(),
            }
        );

        // Filesystem: the parent now holds the clone's content, and the staged tree is gone.
        assert_eq!(
            std::fs::read_to_string(parent_root.join("file.txt")).unwrap(),
            "clone-wins\n"
        );
        assert_eq!(
            std::fs::read_to_string(parent_root.join("added.txt")).unwrap(),
            "from-clone\n"
        );
        assert!(
            !vault
                .published_root()
                .join(format!(".reconcile-{}", scope.parent_slug))
                .exists(),
            "the superseded parent must be cleaned up"
        );
        // The clone is untouched: it is still a live published artifact with its own ledger row.
        assert!(vault.published_root().join(&scope.clone_slug).exists());

        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciled");
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2 ORDER BY sequence",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            kinds,
            vec![
                "created".to_string(),
                "reconciliation_required".to_string(),
                "reconciled".to_string()
            ]
        );
    }

    /// The recorded divergence describes one exact pair of trees. If the parent moved after the
    /// proof was taken, applying it would silently discard whatever arrived in between, so the
    /// digest precondition refuses and the parent keeps the newer content.
    #[sqlx::test(migrations = "./migrations")]
    async fn apply_refuses_when_the_parent_moved_since_the_proof(pool: PgPool) {
        let (_root, vault, scope, request, parent_digest, clone_digest) =
            diverged_and_reconciled(&pool, "clone-apply-moved").await;
        let parent_root = vault.published_root().join(&scope.parent_slug);
        // Someone else advanced the parent after the divergence was recorded.
        std::fs::write(parent_root.join("independent.txt"), "arrived-later\n").unwrap();

        let error = super::apply_governed_workspace_clone_reconciliation(
            &vault,
            &pool,
            &request,
            &parent_digest,
            &clone_digest,
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("parent snapshot moved"),
            "unexpected: {error}"
        );

        // The independent write survives and the clone's content was NOT applied.
        assert_eq!(
            std::fs::read_to_string(parent_root.join("independent.txt")).unwrap(),
            "arrived-later\n"
        );
        assert_eq!(
            std::fs::read_to_string(parent_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "reconciliation_required");
    }

    /// Crash recovery. The swap lands before the ledger write, so a crash in between leaves the
    /// parent already holding the clone's content. A retry must detect that by digest and
    /// complete the receipt rather than refusing or swapping twice.
    #[sqlx::test(migrations = "./migrations")]
    async fn apply_retry_after_the_swap_is_idempotent(pool: PgPool) {
        let (_root, vault, scope, request, parent_digest, clone_digest) =
            diverged_and_reconciled(&pool, "clone-apply-retry").await;

        super::apply_governed_workspace_clone_reconciliation(
            &vault,
            &pool,
            &request,
            &parent_digest,
            &clone_digest,
        )
        .await
        .unwrap();
        let outcome = super::apply_governed_workspace_clone_reconciliation(
            &vault,
            &pool,
            &request,
            &parent_digest,
            &clone_digest,
        )
        .await
        .expect("a retry must complete rather than refuse");
        assert_eq!(outcome, super::WorkspaceCloneApplyOutcome::AlreadyApplied);

        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND clone_workspace_slug=$2 AND kind='reconciled'",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "a retry must not append a second receipt");
    }

    /// The apply is filesystem-first so the ledger can never claim content that did not land.
    /// That ordering is only safe because authorization happens BEFORE the swap: without the
    /// pre-check, an apply for a divergence nobody recorded would swap the parent and only then
    /// be refused, leaving the parent changed with no receipt.
    #[sqlx::test(migrations = "./migrations")]
    async fn apply_without_a_recorded_divergence_never_touches_the_filesystem(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-apply-unproven").await;
        let parent_root = vault.published_root().join(&scope.parent_slug);
        let clone_root = vault.published_root().join(&scope.clone_slug);
        // Diverge, but deliberately do NOT reconcile: there is no recorded proof.
        std::fs::write(clone_root.join("file.txt"), "never-proven\n").unwrap();
        let diff = vault
            .diff_published_workspace_clone(&scope.parent_slug, &scope.clone_slug)
            .unwrap();

        let error = super::apply_governed_workspace_clone_reconciliation(
            &vault,
            &pool,
            &request,
            diff.parent_digest(),
            diff.clone_digest(),
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("no matching recorded divergence"),
            "unexpected: {error}"
        );

        // The parent is untouched and no staged tree was left behind.
        assert_eq!(
            std::fs::read_to_string(parent_root.join("file.txt")).unwrap(),
            "parent-content\n"
        );
        assert!(!vault
            .published_root()
            .join(format!(".reconcile-{}", scope.parent_slug))
            .exists());
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "created");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deprovision_without_capability_is_refused(pool: PgPool) {
        let (_root, vault, scope, mut request) =
            provisioned_clone(&pool, "clone-teardown-nocap").await;
        // A capability hash that was never issued -> teardown refused, before any
        // mutation.
        request.capability_hash = "d".repeat(64);
        let error = super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap_err();
        assert!(error.contains("capability"), "unexpected error: {error}");
        // Nothing changed: the clone is still published and the ledger 'created'.
        assert!(vault.published_root().join(&scope.clone_slug).exists());
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "created");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn deprovision_is_idempotent(pool: PgPool) {
        let (_root, vault, scope, request) = provisioned_clone(&pool, "clone-teardown-idem").await;
        super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        // A second teardown is a no-op: no error, still torn_down, one torn_down
        // event (no duplicate receipt).
        super::deprovision_governed_workspace_clone(&vault, &pool, &request)
            .await
            .unwrap();
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(scope.company_id)
        .bind(&scope.clone_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "torn_down");
        let torn: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_vcs_broker_workspace_clone_events
              WHERE company_id=$1 AND kind='torn_down'",
        )
        .bind(scope.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(torn, 1);
    }
}
