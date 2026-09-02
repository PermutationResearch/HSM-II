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
mod apple_clonefile;
mod atomic_rename;
mod capacity;
mod linux_reflink;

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
        let prepared_root = prepared.prepared_root.clone();
        self.promote_prepared_clone(prepared).map_err(|error| {
            cleanup_workspace_clone_staging(&prepared_root, error, "failed clone publication")
        })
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
        let publication_directory =
            open_broker_directory(&self.published, "clone publication parent")?;
        let capacity_floor = capacity::configured_workspace_clone_min_free_bytes()?;
        capacity::enforce_workspace_clone_capacity(
            &publication_directory,
            capacity_floor,
            capacity::WorkspaceCloneCapacityPhase::BeforeMaterialization,
        )?;
        let result = (|| {
            // The primitive materializes `prepared` itself and re-validates it
            // as a private broker directory.
            let backend = clone_broker_content_tree_cow(
                &parent_root,
                &prepared,
                self.broker_uid,
                self.broker_gid,
                force_fallback,
            )?;
            // A clone must reproduce the parent snapshot exactly, or it is not a
            // faithful isolated copy. Recheck the source after staging so a
            // concurrent mutation cannot publish a mixed-time snapshot.
            let clone_digest = digest_broker_content_root(&prepared)?;
            if clone_digest != parent_digest {
                return Err(format!(
                    "VCS broker clone content does not match its parent snapshot (parent {parent_digest}, clone {clone_digest})"
                ));
            }
            if digest_broker_content_root(&parent_root)? != parent_digest {
                return Err("VCS broker clone parent snapshot changed during staging".to_string());
            }
            sync_directory(&prepared)?;
            capacity::enforce_workspace_clone_capacity(
                &publication_directory,
                capacity_floor,
                capacity::WorkspaceCloneCapacityPhase::BeforePublication,
            )?;
            let successor = std::fs::symlink_metadata(&prepared)
                .map_err(|error| format!("VCS broker clone successor identity failed: {error}"))?;
            let clone_name =
                direct_child_c_string(&clone_target, &self.published, "clone workspace")?;
            let prepared_name =
                direct_child_c_string(&prepared, &self.published, "prepared clone")?;
            Ok(VcsBrokerPreparedClone {
                publication_directory,
                prepared_root: prepared.clone(),
                clone_name,
                prepared_name,
                clone_slug: clone_slug.to_string(),
                backend,
                content_digest: clone_digest,
                successor_device: successor.dev(),
                successor_inode: successor.ino(),
            })
        })();
        result.map_err(|error| {
            cleanup_workspace_clone_staging(&prepared, error, "failed clone preparation")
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
        atomic_rename::rename_direct_child_exclusive(
            &publication_directory,
            &prepared_name,
            &clone_name,
        )?;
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
        let publication_directory =
            open_broker_directory(&self.published, "clone apply publication parent")?;
        let capacity_floor = capacity::configured_workspace_clone_min_free_bytes()?;
        capacity::enforce_workspace_clone_capacity(
            &publication_directory,
            capacity_floor,
            capacity::WorkspaceCloneCapacityPhase::BeforeMaterialization,
        )?;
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
        let staged_digest = digest_broker_content_root(&staged).map_err(|error| {
            cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
        })?;
        if staged_digest != expected_clone_digest {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(format!(
                "VCS broker staged reconciliation does not match the clone (expected \
                 {expected_clone_digest}, staged {staged_digest})"
            ));
        }
        sync_directory(&staged).map_err(|error| {
            cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
        })?;
        capacity::enforce_workspace_clone_capacity(
            &publication_directory,
            capacity_floor,
            capacity::WorkspaceCloneCapacityPhase::BeforePublication,
        )
        .map_err(|error| {
            cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
        })?;
        let parent_name = direct_child_c_string(
            &parent_root,
            &self.published,
            "clone apply parent",
        )
        .map_err(|error| {
            cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
        })?;
        let staged_name = direct_child_c_string(
            &staged,
            &self.published,
            "clone apply staged tree",
        )
        .map_err(|error| {
            cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
        })?;
        let visible_parent = std::fs::symlink_metadata(&self.published)
            .map_err(|error| format!("VCS broker clone apply parent recheck failed: {error}"))
            .map_err(|error| {
                cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
            })?;
        let retained_parent = publication_directory
            .metadata()
            .map_err(|error| format!("VCS broker clone apply parent descriptor failed: {error}"))
            .map_err(|error| {
                cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
            })?;
        if visible_parent.dev() != retained_parent.dev()
            || visible_parent.ino() != retained_parent.ino()
        {
            let _ = std::fs::remove_dir_all(&staged);
            return Err("VCS broker clone apply parent identity changed before swap".to_string());
        }
        // Last-moment recheck: the digests were taken before staging, and staging
        // is not instantaneous.
        let parent_digest_before_swap =
            digest_broker_content_root(&parent_root).map_err(|error| {
                cleanup_workspace_clone_staging(&staged, error, "failed reconciliation preparation")
            })?;
        if parent_digest_before_swap != expected_parent_digest {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(
                "VCS broker clone apply refused: the parent snapshot changed during staging"
                    .to_string(),
            );
        }

        if let Err(error) = atomic_rename::exchange_direct_children(
            &publication_directory,
            &parent_name,
            &staged_name,
        ) {
            return Err(cleanup_workspace_clone_staging(
                &staged,
                error,
                "failed reconciliation publication",
            ));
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

fn cleanup_workspace_clone_staging(path: &Path, error: String, operation: &str) -> String {
    match std::fs::symlink_metadata(path) {
        Err(metadata_error) if metadata_error.kind() == std::io::ErrorKind::NotFound => error,
        Err(metadata_error) => format!(
            "{error}; VCS broker {operation} staging inspection failed at {}: {metadata_error}",
            path.display()
        ),
        Ok(_) => match std::fs::remove_dir_all(path) {
            Ok(()) => error,
            Err(cleanup_error) => format!(
                "{error}; VCS broker {operation} staging cleanup failed at {}: {cleanup_error}",
                path.display()
            ),
        },
    }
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
    /// macOS `fclonefileat(2)`: per-file CoW under the validated tree walk.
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
///   1. macOS `fclonefileat(2)` — each regular file is cloned while the shared
///      validated traversal recreates directories and contained symlinks.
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
/// `source` MUST be a broker-private tree. Native backends and the fallback all
/// use the same bounded traversal, symlink-containment rules, forbidden-metadata
/// checks, and normalized broker modes. `destination` MUST NOT exist and its
/// parent MUST be broker-owned; the materialized clone is re-checked to be a
/// private broker directory before it is returned.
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
    apple_clonefile::try_apple_clonefile_workspace_clone(source, destination)
}

#[cfg(any(target_os = "linux", test))]
fn linux_reflink_errno_is_fallback(errno: libc::c_int) -> bool {
    linux_reflink::linux_reflink_errno_is_fallback(errno)
}

#[cfg(any(target_os = "linux", test))]
fn try_linux_reflink_workspace_clone(
    source: &Path,
    destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    linux_reflink::try_linux_reflink_workspace_clone(source, destination)
}

#[cfg(target_os = "linux")]
fn try_native_workspace_clone(
    source: &Path,
    destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    linux_reflink::try_linux_reflink_workspace_clone(source, destination)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn try_native_workspace_clone(
    _source: &Path,
    _destination: &Path,
) -> Result<Option<WorkspaceCloneBackend>, String> {
    // Other Unix hosts use the universal recursive copy.
    Ok(None)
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
mod tests;
