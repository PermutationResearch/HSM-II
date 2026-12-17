use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Component;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const VCS_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const VCS_COMMAND_OUTPUT_LIMIT: usize = 1024 * 1024;
#[cfg(target_os = "macos")]
const VCS_SHADOW_MAX_ENTRIES: usize = 100_000;
#[cfg(target_os = "macos")]
const VCS_SHADOW_MAX_COPY_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity {
    pub company_id: Uuid,
    pub repository_id: Uuid,
}

impl RepositoryIdentity {
    pub fn new(company_id: Uuid, repository_id: Uuid) -> Self {
        Self {
            company_id,
            repository_id,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceIdentity {
    pub repository: RepositoryIdentity,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub agent_id: String,
    pub generation: u64,
    slug: String,
}

impl WorkspaceIdentity {
    pub fn new(
        repository: RepositoryIdentity,
        task_id: Uuid,
        run_id: Uuid,
        agent_id: &str,
        generation: u64,
    ) -> Result<Self, String> {
        let agent_id = validate_identifier("agent ID", agent_id)?;
        let mut hasher = Sha256::new();
        hasher.update(repository.company_id.as_bytes());
        hasher.update(repository.repository_id.as_bytes());
        hasher.update(task_id.as_bytes());
        hasher.update(run_id.as_bytes());
        hasher.update(agent_id.as_bytes());
        hasher.update(generation.to_be_bytes());
        let digest = format!("{:x}", hasher.finalize());
        let slug = format!("workspace-{}", &digest[..32]);
        Ok(Self {
            repository,
            task_id,
            run_id,
            agent_id,
            generation,
            slug,
        })
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub fn path_under(&self, root: &Path) -> PathBuf {
        root.join(&self.slug)
    }

    pub fn provision_under(&self, root: &Path) -> Result<PathBuf, String> {
        let root_metadata = std::fs::symlink_metadata(root)
            .map_err(|error| format!("workspace parent metadata is unavailable: {error}"))?;
        if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
            return Err("workspace parent must be a non-symlink directory".to_string());
        }
        let root = root
            .canonicalize()
            .map_err(|error| format!("workspace parent cannot be canonicalized: {error}"))?;
        let workspace = root.join(&self.slug);
        match std::fs::symlink_metadata(&workspace) {
            Ok(metadata) => {
                if !metadata.is_dir() || metadata.file_type().is_symlink() {
                    return Err("workspace path must be a non-symlink directory".to_string());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&workspace)
                    .map_err(|error| format!("workspace directory cannot be created: {error}"))?;
            }
            Err(error) => {
                return Err(format!("workspace metadata is unavailable: {error}"));
            }
        }
        let workspace = workspace
            .canonicalize()
            .map_err(|error| format!("workspace cannot be canonicalized: {error}"))?;
        if !workspace.starts_with(&root) || workspace.parent() != Some(root.as_path()) {
            return Err("workspace path escapes its parent".to_string());
        }
        Ok(workspace)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum VcsBackendKind {
    Git,
    Jujutsu,
}

/// Serde shim so a deserialized snapshot cannot bypass `VcsSnapshot::new`.
///
/// `VcsSnapshot` is the wire format the downstream consumers of this deliverable
/// read, and its whole claim is unforgeability. Deriving `Deserialize` directly
/// on the public struct let a JSON payload set a foreign `workspace_id`, an
/// option-shaped `head_id` such as `--upload-pack=...`, or any unvalidated
/// identifier, and `proof_key()` would hash it without complaint.
#[derive(Deserialize)]
struct VcsSnapshotWire {
    backend: VcsBackendKind,
    repository_id: RepositoryIdentity,
    workspace_id: String,
    head_id: String,
    change_id: Option<String>,
}

impl TryFrom<VcsSnapshotWire> for VcsSnapshot {
    type Error = String;

    fn try_from(wire: VcsSnapshotWire) -> Result<Self, Self::Error> {
        let workspace_id = validate_identifier("VCS workspace ID", &wire.workspace_id)?;
        let head_id = validate_identifier("VCS head ID", &wire.head_id)?;
        let change_id = wire
            .change_id
            .as_deref()
            .map(|value| validate_identifier("VCS change ID", value))
            .transpose()?;
        Ok(Self {
            backend: wire.backend,
            repository_id: wire.repository_id,
            workspace_id,
            head_id,
            change_id,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "VcsSnapshotWire")]
pub struct VcsSnapshot {
    pub backend: VcsBackendKind,
    pub repository_id: RepositoryIdentity,
    pub workspace_id: String,
    pub head_id: String,
    pub change_id: Option<String>,
}

impl VcsSnapshot {
    pub fn new(
        backend: VcsBackendKind,
        repository_id: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        head_id: &str,
        change_id: Option<&str>,
    ) -> Result<Self, String> {
        if workspace.repository != repository_id {
            return Err("workspace repository identity does not match snapshot".to_string());
        }
        let head_id = validate_identifier("VCS head ID", head_id)?;
        let change_id = change_id
            .map(|value| validate_identifier("VCS change ID", value))
            .transpose()?;
        Ok(Self {
            backend,
            repository_id,
            workspace_id: workspace.slug,
            head_id,
            change_id,
        })
    }

    pub fn proof_key(&self) -> String {
        let mut hasher = Sha256::new();
        // Domain-separate the snapshot preimage from the changed-file preimage,
        // and length-prefix every variable-length field: unframed concatenation
        // collides, e.g. (head="abc", change=Some("def")) with
        // (head="abcd", change=Some("ef")).
        hasher.update(b"vcs-snapshot/v1\0");
        hasher.update(match self.backend {
            VcsBackendKind::Git => b"git".as_slice(),
            VcsBackendKind::Jujutsu => b"jj".as_slice(),
        });
        hasher.update(self.repository_id.company_id.as_bytes());
        hasher.update(self.repository_id.repository_id.as_bytes());
        for field in [self.workspace_id.as_str(), self.head_id.as_str()] {
            hasher.update(field.len().to_be_bytes());
            hasher.update(field.as_bytes());
        }
        match &self.change_id {
            Some(change_id) => {
                hasher.update([1_u8]);
                hasher.update(change_id.len().to_be_bytes());
                hasher.update(change_id.as_bytes());
            }
            // Tag absence explicitly so `None` cannot collide with an empty
            // change ID.
            None => hasher.update([0_u8]),
        }
        format!("{:x}", hasher.finalize())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangedFileProof {
    pub snapshot: VcsSnapshot,
    pub paths: Vec<String>,
    /// Untracked paths that exist in the workspace but are suppressed from the
    /// changed set by an ignore rule.
    ///
    /// Ignore rules are agent-writable (`.gitignore` in-tree, and the same rules
    /// govern `jj`), so collecting the changed set with `--exclude-standard`
    /// alone lets a written subtree — and the `.gitignore` that hides it —
    /// vanish from the proof, making a dirty workspace hash identical to a clean
    /// one. Recording ignored-but-present paths separately keeps them out of the
    /// semantic changed set while making their presence non-omittable evidence.
    #[serde(default)]
    pub ignored_paths: Vec<String>,
}

impl ChangedFileProof {
    pub fn new<I, S>(snapshot: VcsSnapshot, paths: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::with_ignored(snapshot, paths, std::iter::empty::<&str>())
    }

    pub fn with_ignored<I, S, J, T>(
        snapshot: VcsSnapshot,
        paths: I,
        ignored_paths: J,
    ) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
        J: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        let paths = paths
            .into_iter()
            .map(|path| normalize_repository_path(path.as_ref()))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let ignored_paths = ignored_paths
            .into_iter()
            .map(|path| normalize_repository_path(path.as_ref()))
            .collect::<Result<BTreeSet<_>, _>>()?;
        Ok(Self {
            snapshot,
            paths: paths.into_iter().collect(),
            ignored_paths: ignored_paths.into_iter().collect(),
        })
    }

    pub fn proof_key(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.snapshot.proof_key().as_bytes());
        // Domain-separate the two path sets and length-prefix every element so a
        // path cannot migrate between sets, or across the set boundary, without
        // changing the key.
        hasher.update(b"changed\0");
        hasher.update(self.paths.len().to_be_bytes());
        for path in &self.paths {
            hasher.update(path.len().to_be_bytes());
            hasher.update(path.as_bytes());
        }
        hasher.update(b"ignored\0");
        hasher.update(self.ignored_paths.len().to_be_bytes());
        for path in &self.ignored_paths {
            hasher.update(path.len().to_be_bytes());
            hasher.update(path.as_bytes());
        }
        format!("{:x}", hasher.finalize())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcsInspection {
    pub snapshot: VcsSnapshot,
    pub changed_files: ChangedFileProof,
}

pub struct GitBackend;
pub struct JujutsuBackend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GovernedGitFault {
    None,
    EvidenceInspectionFailure,
    RegistryEvidenceWriteFailure,
    CompletionWriteFailure,
    CommitResultLostAfterSuccess,
    // Injected only by tests (governed_git_failed_commit_result_commits_reconciliation)
    // and matched defensively in production; never constructed in a non-test build.
    #[allow(dead_code)]
    CommitFailureBeforeDurability,
    VerificationBeginFailure,
    VerificationReadFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GovernedJjFault {
    None,
    RegistryInspectionFailure,
    RegistryRecordMissing,
    RegistryEvidenceWriteFailure,
    CompletionWriteFailure,
    CommitResultLostAfterSuccess,
    // Injected only by tests (governed_jj_failed_commit_result_commits_reconciliation)
    // and matched defensively in production; never constructed in a non-test build.
    #[allow(dead_code)]
    CommitFailureBeforeDurability,
    VerificationBeginFailure,
    VerificationReadFailure,
    InternalCreatePostMutationFailure,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JjSparseSyncFault {
    None,
    AtomicSwapFailure,
    CleanupFailure,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JjQuarantineFault {
    None,
    MovedIdentityMismatch,
}

#[derive(Clone, Debug)]
pub struct GitLinkedWorkspace {
    repository: RepositoryIdentity,
    workspace: WorkspaceIdentity,
    root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GitMetadataBinding {
    git_dir: PathBuf,
    common_dir: PathBuf,
}

#[derive(Clone, Debug)]
pub struct JujutsuLinkedWorkspace {
    repository: RepositoryIdentity,
    workspace: WorkspaceIdentity,
    root: PathBuf,
    repo_store: PathBuf,
    git_target: Option<PathBuf>,
    authority_identity: JjAuthorityIdentity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FilesystemIdentity {
    device: u64,
    inode: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JjAuthorityIdentity {
    repo_store: FilesystemIdentity,
    git_target: Option<FilesystemIdentity>,
}

fn capture_directory_identity(path: &Path, label: &str) -> Result<FilesystemIdentity, String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("{label} metadata is unavailable: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!("{label} must be a non-symlink directory"));
    }
    Ok(FilesystemIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

fn capture_jj_authority_identity(
    repo_store: &Path,
    git_target: Option<&Path>,
) -> Result<JjAuthorityIdentity, String> {
    Ok(JjAuthorityIdentity {
        repo_store: capture_directory_identity(repo_store, "Jujutsu repository store")?,
        git_target: git_target
            .map(|path| capture_directory_identity(path, "Jujutsu Git object store"))
            .transpose()?,
    })
}

impl JujutsuLinkedWorkspace {
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl GitLinkedWorkspace {
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[async_trait::async_trait]
pub trait VcsBackend {
    fn kind(&self) -> VcsBackendKind;

    async fn inspect(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        root: &Path,
    ) -> Result<VcsInspection, String>;
}

#[async_trait::async_trait]
impl VcsBackend for GitBackend {
    fn kind(&self) -> VcsBackendKind {
        VcsBackendKind::Git
    }

    async fn inspect(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        root: &Path,
    ) -> Result<VcsInspection, String> {
        let root = validate_backend_root(&workspace, root, ".git")?;
        audit_local_git_execution_config(&root.join(".git")).await?;
        inspect_git_root(repository, workspace, &root, None).await
    }
}

impl GitBackend {
    pub async fn create_linked_workspace_governed(
        &self,
        pool: &sqlx::PgPool,
        mutation_capability: crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
        revision: &str,
    ) -> Result<GitLinkedWorkspace, String> {
        self.create_linked_workspace_governed_with_fault(
            pool,
            mutation_capability,
            repository,
            workspace,
            source_root,
            workspace_parent,
            revision,
            GovernedGitFault::None,
        )
        .await
    }

    async fn create_linked_workspace_governed_with_fault(
        &self,
        pool: &sqlx::PgPool,
        mutation_capability: crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
        revision: &str,
        fault: GovernedGitFault,
    ) -> Result<GitLinkedWorkspace, String> {
        use crate::company_os::vcs_workspace_ledger::{
            begin_vcs_workspace_intent, complete_vcs_workspace_intent,
            load_authorized_vcs_repository, load_vcs_workspace_intent,
            mark_completed_vcs_workspace_drift, mark_vcs_workspace_reconciliation,
            persist_vcs_workspace_reconciliation, record_vcs_workspace_registry,
            JjWorkspaceRegistryRecord, VcsWorkspaceIntentRequest,
        };
        use std::os::unix::fs::MetadataExt;

        if workspace.repository != repository {
            return Err("workspace repository identity does not match source".to_string());
        }
        let authorized_repository = load_authorized_vcs_repository(
            pool,
            repository.company_id,
            repository.repository_id,
            "git",
        )
        .await
        .map_err(|error| format!("Company OS VCS repository authorization failed: {error}"))?;
        let source_root = validate_nonsymlink_directory(source_root, "Git source repository")?;
        let source_metadata = std::fs::symlink_metadata(&source_root)
            .map_err(|error| format!("Git source identity failed: {error}"))?;
        let source_device = i64::try_from(source_metadata.dev())
            .map_err(|_| "Git source device exceeds the ledger range".to_string())?;
        let source_inode = i64::try_from(source_metadata.ino())
            .map_err(|_| "Git source inode exceeds the ledger range".to_string())?;
        if source_root.to_string_lossy() != authorized_repository.canonical_root
            || source_device != authorized_repository.root_device
            || source_inode != authorized_repository.root_inode
        {
            return Err(
                "Git source does not match the Company OS repository registration".to_string(),
            );
        }
        let source_git_dir =
            validate_nonsymlink_directory(&source_root.join(".git"), "Git source metadata")?;
        let git_metadata = std::fs::symlink_metadata(&source_git_dir)
            .map_err(|error| format!("Git metadata identity failed: {error}"))?;
        let git_device = i64::try_from(git_metadata.dev())
            .map_err(|_| "Git metadata device exceeds the ledger range".to_string())?;
        let git_inode = i64::try_from(git_metadata.ino())
            .map_err(|_| "Git metadata inode exceeds the ledger range".to_string())?;
        let workspace_parent =
            validate_nonsymlink_directory(workspace_parent, "Git workspace parent")?;
        let target_root = workspace_parent.join(workspace.slug());
        let generation = i64::try_from(workspace.generation)
            .map_err(|_| "workspace generation exceeds the ledger range".to_string())?;
        let request = VcsWorkspaceIntentRequest {
            mutation_capability,
            company_id: repository.company_id,
            repository_id: repository.repository_id,
            repository_generation: authorized_repository.generation,
            repository_root_device: authorized_repository.root_device,
            repository_root_inode: authorized_repository.root_inode,
            backend: "git".to_string(),
            task_id: workspace.task_id,
            run_id: workspace.run_id,
            agent_id: workspace.agent_id.clone(),
            generation,
            workspace_slug: workspace.slug().to_string(),
            source_root: source_root.to_string_lossy().into_owned(),
            target_root: target_root.to_string_lossy().into_owned(),
            repo_store: source_git_dir.to_string_lossy().into_owned(),
            repo_store_device: git_device,
            repo_store_inode: git_inode,
            git_target: None,
            git_target_device: None,
            git_target_inode: None,
        };
        let mut transaction = begin_vcs_workspace_intent(pool, &request)
            .await
            .map_err(|error| format!("Company OS Git intent failed: {error}"))?;
        let snapshot = load_vcs_workspace_intent(&mut transaction, &request)
            .await
            .map_err(|error| format!("Company OS Git intent read failed: {error}"))?;
        let target_missing = matches!(
            std::fs::symlink_metadata(&target_root),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        if target_missing && snapshot.registry.is_some() {
            if snapshot.state == "completed" {
                mark_completed_vcs_workspace_drift(
                    &mut transaction,
                    &request,
                    "registered_workspace_root_missing",
                )
                .await
                .map_err(|error| format!("Company OS Git completed drift failed: {error}"))?;
            } else if snapshot.state != "completed_drift" {
                mark_vcs_workspace_reconciliation(
                    &mut transaction,
                    &request,
                    "registered_workspace_root_missing",
                )
                .await
                .map_err(|error| format!("Company OS Git reconciliation failed: {error}"))?;
            }
            transaction.commit().await.map_err(|error| {
                format!("Company OS Git drift/reconciliation commit failed: {error}")
            })?;
            if snapshot.state == "completed" || snapshot.state == "completed_drift" {
                return Err(
                    "completed workspace drift requires operator reconciliation".to_string()
                );
            }
            return Err(
                "registered Git workspace root is missing; operator reconciliation required"
                    .to_string(),
            );
        }
        if std::fs::symlink_metadata(&target_root).is_ok() {
            let recovered_root =
                validate_nonsymlink_directory(&target_root, "recovered Git workspace")?;
            let binding = validate_linked_git_binding(&recovered_root)?;
            if binding.common_dir != source_git_dir {
                return Err(
                    "recovered Git workspace is not bound to the registered repository".to_string(),
                );
            }
            let linked = GitLinkedWorkspace {
                repository: repository.clone(),
                workspace: workspace.clone(),
                root: recovered_root,
                git_dir: binding.git_dir,
                common_dir: binding.common_dir,
            };
            let inspection = self.inspect_linked(&linked).await?;
            let registry = JjWorkspaceRegistryRecord {
                name: request.workspace_slug.clone(),
                root: request.target_root.clone(),
                working_copy_commit_id: inspection.snapshot.head_id,
            };
            if snapshot.state != "completed" || snapshot.registry.as_ref() != Some(&registry) {
                return Err(
                    "existing Git workspace does not match a completed Company OS intent"
                        .to_string(),
                );
            }
            transaction.commit().await.map_err(|error| {
                format!("Company OS Git completed-intent verification failed: {error}")
            })?;
            return Ok(linked);
        }
        let linked = match self
            .create_linked_workspace_internal(
                repository.clone(),
                workspace,
                &source_root,
                &workspace_parent,
                revision,
            )
            .await
        {
            Ok(linked) => linked,
            Err(error) => {
                transaction.rollback().await.map_err(|rollback_error| {
                    format!("{error}; Git operation rollback failed: {rollback_error}")
                })?;
                persist_vcs_workspace_reconciliation(pool, &request, "workspace_creation_failed")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        let inspection = if fault == GovernedGitFault::EvidenceInspectionFailure {
            Err("injected Git evidence inspection failure".to_string())
        } else {
            self.inspect_linked(&linked)
                .await
                .map_err(|error| format!("Git linked-worktree evidence inspection failed: {error}"))
        };
        let inspection = match inspection {
            Ok(inspection) => inspection,
            Err(error) => {
                transaction.rollback().await.map_err(|rollback_error| {
                    format!("{error}; Git evidence rollback failed: {rollback_error}")
                })?;
                persist_vcs_workspace_reconciliation(pool, &request, "registry_inspection_failed")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        let registry = JjWorkspaceRegistryRecord {
            name: request.workspace_slug.clone(),
            root: request.target_root.clone(),
            working_copy_commit_id: inspection.snapshot.head_id,
        };
        let registry_write = if fault == GovernedGitFault::RegistryEvidenceWriteFailure {
            let database_error = sqlx::query("SELECT 1 / 0")
                .execute(&mut *transaction)
                .await
                .expect_err("fault injection must abort the Git operation transaction");
            Err(format!(
                "injected Git registry evidence write failure: {database_error}"
            ))
        } else {
            record_vcs_workspace_registry(&mut transaction, &request, &registry)
                .await
                .map_err(|error| format!("Company OS Git registry evidence failed: {error}"))
        };
        if let Err(error) = registry_write {
            transaction
                .rollback()
                .await
                .map_err(|rollback_error| format!("{error}; rollback failed: {rollback_error}"))?;
            persist_vcs_workspace_reconciliation(pool, &request, "registry_evidence_write_failed")
                .await
                .map_err(|reconciliation_error| {
                    format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                })?;
            return Err(error);
        }
        let completion_write = if fault == GovernedGitFault::CompletionWriteFailure {
            let database_error = sqlx::query("SELECT 1 / 0")
                .execute(&mut *transaction)
                .await
                .expect_err("fault injection must abort the Git completion transaction");
            Err(format!(
                "injected Git completion write failure: {database_error}"
            ))
        } else {
            complete_vcs_workspace_intent(&mut transaction, &request)
                .await
                .map_err(|error| format!("Company OS Git completion failed: {error}"))
        };
        if let Err(error) = completion_write {
            transaction
                .rollback()
                .await
                .map_err(|rollback_error| format!("{error}; rollback failed: {rollback_error}"))?;
            persist_vcs_workspace_reconciliation(pool, &request, "completion_write_failed")
                .await
                .map_err(|reconciliation_error| {
                    format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                })?;
            return Err(error);
        }
        let commit_error = if matches!(
            fault,
            GovernedGitFault::CommitFailureBeforeDurability
                | GovernedGitFault::VerificationBeginFailure
                | GovernedGitFault::VerificationReadFailure
        ) {
            transaction.rollback().await.map_err(|rollback_error| {
                format!(
                    "injected Git transaction commit failure; rollback failed: {rollback_error}"
                )
            })?;
            Some("injected Git transaction commit failure".to_string())
        } else if fault == GovernedGitFault::CommitResultLostAfterSuccess {
            transaction
                .commit()
                .await
                .map_err(|error| format!("Company OS Git transaction commit failed: {error}"))?;
            Some("injected lost successful Git commit result".to_string())
        } else {
            match transaction.commit().await {
                Ok(()) => None,
                Err(error) => Some(format!("Company OS Git transaction commit failed: {error}")),
            }
        };
        let Some(commit_error) = commit_error else {
            return Ok(linked);
        };

        let verification = if fault == GovernedGitFault::VerificationBeginFailure {
            Err(format!(
                "{commit_error}; injected Git verification begin failure"
            ))
        } else {
            begin_vcs_workspace_intent(pool, &request)
                .await
                .map_err(|error| format!("{commit_error}; verification failed: {error}"))
        };
        let mut verification = match verification {
            Ok(verification) => verification,
            Err(error) => {
                persist_vcs_workspace_reconciliation(pool, &request, "commit_outcome_unverified")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        let verified = if fault == GovernedGitFault::VerificationReadFailure {
            Err(format!(
                "{commit_error}; injected Git verification read failure"
            ))
        } else {
            load_vcs_workspace_intent(&mut verification, &request)
                .await
                .map_err(|error| format!("{commit_error}; verification read failed: {error}"))
        };
        let verified = match verified {
            Ok(verified) => verified,
            Err(error) => {
                verification.rollback().await.map_err(|rollback_error| {
                    format!("{error}; verification rollback failed: {rollback_error}")
                })?;
                persist_vcs_workspace_reconciliation(pool, &request, "commit_outcome_unverified")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        if verified.state == "completed" && verified.registry.as_ref() == Some(&registry) {
            let live_root = validate_nonsymlink_directory(linked.root(), "committed Git workspace");
            let live_matches = if let Ok(root) = live_root {
                matches!(validate_linked_git_binding(&root), Ok(ref binding)
                    if binding.git_dir == linked.git_dir && binding.common_dir == source_git_dir)
                    && matches!(self.inspect_linked(&linked).await, Ok(ref inspection)
                        if inspection.snapshot.head_id == registry.working_copy_commit_id)
            } else {
                false
            };
            if live_matches {
                verification.commit().await.map_err(|error| {
                    format!("{commit_error}; verification commit failed: {error}")
                })?;
                return Ok(linked);
            }
            mark_completed_vcs_workspace_drift(
                &mut verification,
                &request,
                "commit_outcome_live_verification_failed",
            )
            .await
            .map_err(|error| format!("{commit_error}; completed drift write failed: {error}"))?;
            verification.commit().await.map_err(|error| {
                format!("{commit_error}; completed drift commit failed: {error}")
            })?;
            return Err(commit_error);
        }
        verification
            .rollback()
            .await
            .map_err(|error| format!("{commit_error}; verification rollback failed: {error}"))?;
        persist_vcs_workspace_reconciliation(pool, &request, "commit_outcome_unverified")
            .await
            .map_err(|error| format!("{commit_error}; reconciliation failed: {error}"))?;
        Err(commit_error)
    }

    async fn create_linked_workspace_internal(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
        revision: &str,
    ) -> Result<GitLinkedWorkspace, String> {
        let revision = validate_identifier("Git worktree revision", revision)?;
        if workspace.repository != repository {
            return Err("workspace repository identity does not match source".to_string());
        }
        let source_root = validate_nonsymlink_directory(source_root, "Git source repository")?;
        let source_git_dir =
            validate_nonsymlink_directory(&source_root.join(".git"), "Git source metadata")?;
        audit_local_git_execution_config(&source_git_dir).await?;
        let revision_spec = format!("{revision}^{{commit}}");
        let revision_oid = run_isolated_git_command(
            ["rev-parse", "--verify", revision_spec.as_str()],
            &source_root,
        )
        .await?
        .trim()
        .to_string();
        let revision_oid = validate_identifier("Git worktree object ID", &revision_oid)?;
        let workspace_parent =
            validate_nonsymlink_directory(workspace_parent, "Git workspace parent")?;
        let root = workspace_parent.join(workspace.slug());
        match std::fs::symlink_metadata(&root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err("Git linked workspace already exists".to_string()),
            Err(error) => return Err(format!("Git workspace metadata is unavailable: {error}")),
        }
        let root_arg = root.to_string_lossy().into_owned();
        let reason = format!("hsm-company-os-{}", workspace.slug());
        run_isolated_git_command_with_policy(
            [
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "--no-checkout",
                "--detach",
                "--lock",
                "--reason",
                reason.as_str(),
                root_arg.as_str(),
                revision_oid.as_str(),
            ],
            &source_root,
            &[root.as_path()],
            true,
            None,
        )
        .await?;
        let root = root
            .canonicalize()
            .map_err(|error| format!("Git linked workspace cannot be canonicalized: {error}"))?;
        let binding = validate_linked_git_binding(&root)?;
        if binding.common_dir != source_git_dir {
            return Err(
                "Git linked workspace is not bound to the authorized repository".to_string(),
            );
        }
        audit_linked_git_execution_config(&binding.git_dir, &binding.common_dir).await?;
        run_isolated_git_command_with_binding(
            ["reset", "--hard", revision_oid.as_str()],
            &root,
            &binding.git_dir,
            &binding.common_dir,
        )
        .await?;
        Ok(GitLinkedWorkspace {
            repository,
            workspace,
            root,
            git_dir: binding.git_dir,
            common_dir: binding.common_dir,
        })
    }

    #[cfg(test)]
    async fn create_linked_workspace(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
        revision: &str,
    ) -> Result<GitLinkedWorkspace, String> {
        self.create_linked_workspace_internal(
            repository,
            workspace,
            source_root,
            workspace_parent,
            revision,
        )
        .await
    }

    pub async fn inspect_linked(
        &self,
        linked: &GitLinkedWorkspace,
    ) -> Result<VcsInspection, String> {
        let root = validate_nonsymlink_directory(&linked.root, "Git linked workspace")?;
        if root.file_name().and_then(|name| name.to_str()) != Some(linked.workspace.slug()) {
            return Err("Git linked workspace path does not match its identity".to_string());
        }
        let binding = validate_linked_git_binding(&root)?;
        if binding.git_dir != linked.git_dir || binding.common_dir != linked.common_dir {
            return Err("Git linked workspace metadata binding changed".to_string());
        }
        audit_linked_git_execution_config(&linked.git_dir, &linked.common_dir).await?;
        inspect_git_root(
            linked.repository.clone(),
            linked.workspace.clone(),
            &root,
            Some((&linked.git_dir, &linked.common_dir)),
        )
        .await
    }

    pub async fn configure_sparse_checkout<I, S>(
        &self,
        linked: &GitLinkedWorkspace,
        paths: I,
    ) -> Result<(), String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let root = validate_nonsymlink_directory(&linked.root, "Git linked workspace")?;
        let binding = validate_linked_git_binding(&root)?;
        if binding.git_dir != linked.git_dir || binding.common_dir != linked.common_dir {
            return Err("Git linked workspace metadata binding changed".to_string());
        }
        audit_linked_git_execution_config(&linked.git_dir, &linked.common_dir).await?;
        let paths = paths
            .into_iter()
            .map(|path| normalize_repository_path(path.as_ref()))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if paths.is_empty() || paths.iter().any(|path| path.starts_with('-')) {
            return Err("Git sparse-checkout paths are empty or option-like".to_string());
        }
        let mut args = vec![
            "-c".to_string(),
            "core.hooksPath=/dev/null".to_string(),
            "sparse-checkout".to_string(),
            "set".to_string(),
            "--cone".to_string(),
        ];
        args.extend(paths);
        run_isolated_git_command_with_binding(
            args.iter().map(String::as_str),
            &root,
            &linked.git_dir,
            &linked.common_dir,
        )
        .await?;
        let binding = validate_linked_git_binding(&root)?;
        if binding.git_dir != linked.git_dir || binding.common_dir != linked.common_dir {
            return Err("Git sparse checkout changed repository binding".to_string());
        }
        Ok(())
    }
}

async fn audit_local_git_execution_config(git_dir: &Path) -> Result<(), String> {
    let worktree_config = git_dir.join("config.worktree");
    audit_git_config_file(&git_dir.join("config"), false).await?;
    match std::fs::symlink_metadata(&worktree_config) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => audit_git_config_file(&worktree_config, true).await,
        Err(error) => Err(format!("Git worktree config metadata failed: {error}")),
    }
}

async fn audit_linked_git_execution_config(
    git_dir: &Path,
    common_dir: &Path,
) -> Result<(), String> {
    audit_local_git_execution_config(common_dir).await?;
    let worktree_config = git_dir.join("config.worktree");
    match std::fs::symlink_metadata(&worktree_config) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => audit_git_config_file(&worktree_config, true).await,
        Err(error) => Err(format!("Git linked config metadata failed: {error}")),
    }
}

/// Reject repo-local config that would turn metadata into execution authority.
///
/// IMPORTANT (review finding F4): this audit is a defence-in-depth layer, NOT the
/// barrier that actually stops execution. There is a real audit-to-execute TOCTOU
/// window — a same-UID rewrite of `.git/config` between this call and the
/// subsequent `rev-parse` / `worktree add` / `reset --hard` reinstates
/// `filter.*` or `include.path`, and the `-c core.hooksPath=/dev/null` override
/// is passed only on `worktree add` and `sparse-checkout set` and cannot disable
/// filters at all.
///
/// What actually holds is the sandbox: `process-fork` is NOT granted on any path
/// except `worktree add`, and `process-exec` is a literal allowlist of the pinned
/// git/`jj` binaries. On the fork-permitted `worktree add` path it is
/// `--no-checkout` (no smudge) plus the highest-precedence `-c core.hooksPath`
/// override — which is immune to the TOCTOU — that hold instead.
///
/// Do not relax the fork denial as a performance fix; it is load-bearing.
async fn audit_git_config_file(path: &Path, worktree_file: bool) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Git local config metadata is unavailable: {error}"))?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() > VCS_COMMAND_OUTPUT_LIMIT as u64
    {
        return Err("Git local config is not a bounded regular file".to_string());
    }
    let config_arg = path.to_string_lossy().into_owned();
    let config_parent = path
        .parent()
        .ok_or_else(|| "Git local config has no parent".to_string())?;
    let output = run_vcs_command(
        "git",
        [
            "config",
            "--file",
            config_arg.as_str(),
            "--no-includes",
            "--null",
            "--list",
        ],
        config_parent,
    )
    .await?;
    for record in output.split_terminator('\0') {
        let (key, value) = record
            .split_once('\n')
            .ok_or_else(|| "Git local config record is ambiguous".to_string())?;
        let key = key.to_ascii_lowercase();
        let boolean_value = matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0"
        );
        let sparse_setting = key == "core.sparsecheckout"
            || key == "core.sparsecheckoutcone"
            || key == "index.sparse";
        if sparse_setting && (!worktree_file || !boolean_value) {
            return Err(format!("Git sparse config `{key}` is invalid or misplaced"));
        }
        if key == "extensions.worktreeconfig" && !boolean_value {
            return Err("Git worktreeConfig declaration is ambiguous".to_string());
        }
        let executable = key == "include.path"
            || (key.starts_with("includeif.") && key.ends_with(".path"))
            || key == "core.hookspath"
            || key.starts_with("core.fsmonitor")
            || key == "core.attributesfile"
            || key == "core.worktree"
            || key == "core.sshcommand"
            || key.starts_with("filter.")
            || key == "diff.external"
            || (key.starts_with("diff.") && key.ends_with(".command"))
            || (key.starts_with("merge.") && key.ends_with(".driver"))
            || key == "credential.helper"
            || key == "protocol.ext.allow"
            || (key.starts_with("remote.")
                && (key.ends_with(".uploadpack") || key.ends_with(".receivepack")));
        if executable {
            return Err(format!(
                "Git local config `{key}` is not admitted for isolated workspace creation"
            ));
        }
    }
    Ok(())
}

/// Reject a mirrored `.jj/repo/config.toml` that could forge inspection
/// evidence (review finding F2).
///
/// jj's `--config-file /dev/null` is ADDITIVE, not replacing, so a repo-local
/// config participates in every command this module runs. `[template-aliases]`
/// can redefine `commit_id`/`change_id`/`path` — the exact fields inspection
/// consumes — and `[aliases]`/`[revset-aliases]` can redirect what commands and
/// revsets mean. A blind skip of the file was tried and REVERTED (it changes
/// jj's snapshot behaviour and fails the colocated fixtures), so the fix is an
/// audit in the spirit of `audit_git_config_file`: a strict ALLOWLIST — only
/// `user.name`/`user.email` strings are admitted — and everything else fails
/// closed before any jj command runs against the store. Absent file is fine.
///
/// Like the Git audit (finding F4 note), this is defence in depth against
/// stored state, not a same-UID TOCTOU barrier. NOTE (closure review finding
/// F2-A): unlike the Git filter/include vectors, template-alias forgery needs
/// no fork/exec, so the sandbox `process-exec` allowlist does NOT compensate
/// for the audit→exec race here — jj re-reads the real `config.toml` at
/// startup. Freezing the file into the shadow store closes it cleanly; tracked
/// on hsm-jj-config-toctou-shadow-exd. The same-UID window is accepted as
/// residual risk until then, consistent with the Git-path F4 stance.
fn audit_jj_repo_config_file(path: &Path) -> Result<(), String> {
    // Pinned read: this runs on the LIVE colocated store path too (not just the
    // frozen facade copy), which is agent-writable — see
    // `read_pinned_bounded_bytes`. A missing config stays a non-error.
    let Some(raw) =
        read_pinned_control_file(path, VCS_COMMAND_OUTPUT_LIMIT as u64, "Jujutsu repo config")?
    else {
        return Ok(());
    };
    let parsed: toml::Value = raw
        .parse()
        .map_err(|error| format!("Jujutsu repo config is not valid TOML: {error}"))?;
    let Some(table) = parsed.as_table() else {
        return Err("Jujutsu repo config root is not a table".to_string());
    };
    for (key, value) in table {
        if key != "user" {
            return Err(format!(
                "Jujutsu repo config table `{key}` is not admitted for isolated \
                 execution (repo-local config can forge inspection evidence)"
            ));
        }
        let Some(user) = value.as_table() else {
            return Err("Jujutsu repo config `user` is not a table".to_string());
        };
        for (user_key, user_value) in user {
            let admitted = matches!(user_key.as_str(), "name" | "email");
            if !admitted || !user_value.is_str() {
                return Err(format!(
                    "Jujutsu repo config `user.{user_key}` is not admitted for \
                     isolated execution"
                ));
            }
        }
    }
    Ok(())
}

async fn inspect_git_root(
    repository: RepositoryIdentity,
    workspace: WorkspaceIdentity,
    root: &Path,
    binding: Option<(&Path, &Path)>,
) -> Result<VcsInspection, String> {
    let head = run_git_inspection_command(["rev-parse", "--verify", "HEAD"], root, binding)
        .await
        .map_err(|error| format!("Git head inspection failed: {error}"))?;
    let snapshot = VcsSnapshot::new(
        VcsBackendKind::Git,
        repository,
        workspace,
        head.trim(),
        None,
    )?;
    assert_git_index_is_unmasked(root, binding).await?;
    let mut paths = parse_nul_paths(
        &run_git_inspection_command(["diff", "--name-only", "-z", "HEAD", "--"], root, binding)
            .await
            .map_err(|error| format!("Git changed-path inspection failed: {error}"))?,
    )?;
    paths.extend(parse_nul_paths(
        &run_git_inspection_command(
            ["ls-files", "--others", "--exclude-standard", "-z", "--"],
            root,
            binding,
        )
        .await?,
    )?);
    // Ignored-but-present untracked paths are recorded separately so a written
    // subtree concealed by an agent-authored `.gitignore` cannot make a dirty
    // workspace produce the clean-workspace proof.
    let ignored = parse_nul_content_paths(
        &run_git_inspection_command(
            [
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
                "--",
            ],
            root,
            binding,
        )
        .await
        .map_err(|error| format!("Git ignored-path inspection failed: {error}"))?,
    );
    let changed_files = ChangedFileProof::with_ignored(snapshot.clone(), paths, ignored)?;
    Ok(VcsInspection {
        snapshot,
        changed_files,
    })
}

/// Reject a workspace whose index masks changed-file evidence.
///
/// `git diff` honours the index `skip-worktree` and `assume-unchanged` bits, so a
/// single `git update-index --skip-worktree <path>` — no config write, no
/// privilege — makes an arbitrarily modified tracked file report as clean. The
/// config audit covers `config` and `config.worktree` only and never sees index
/// state, so this must be asserted separately, before evidence is collected.
async fn assert_git_index_is_unmasked(
    root: &Path,
    binding: Option<(&Path, &Path)>,
) -> Result<(), String> {
    let listing = run_git_inspection_command(["ls-files", "-v", "-z", "--"], root, binding)
        .await
        .map_err(|error| format!("Git index inspection failed: {error}"))?;
    for entry in listing.split('\0').filter(|entry| !entry.is_empty()) {
        let tag = entry
            .chars()
            .next()
            .ok_or_else(|| "Git index entry is malformed".to_string())?;
        // `git ls-files -v` lowercases the status tag for assume-unchanged and
        // emits `S` for a skip-worktree entry.
        if tag.is_ascii_lowercase() || tag == 'S' {
            let path = entry.get(2..).unwrap_or_default();
            return Err(format!(
                "Git index masks changed-file evidence for `{path}` (status `{tag}`); \
                 assume-unchanged and skip-worktree are forbidden in a governed workspace"
            ));
        }
    }
    Ok(())
}

async fn run_git_inspection_command<'a, I>(
    args: I,
    root: &Path,
    binding: Option<(&Path, &Path)>,
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    match binding {
        Some((git_dir, common_dir)) => {
            run_isolated_git_command_with_binding(args, root, git_dir, common_dir).await
        }
        None => run_isolated_git_command(args, root).await,
    }
}

fn validate_nonsymlink_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("{label} metadata is unavailable: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!("{label} must be a non-symlink directory"));
    }
    path.canonicalize()
        .map_err(|error| format!("{label} cannot be canonicalized: {error}"))
}

/// Reads at most `limit` bytes from `path`, pinned to ONE descriptor. Returns
/// `Ok(None)` only when the file does not exist.
///
/// Bead `hsm-vcs-broker-hardening-followups-mdo`. Control files like `.git`,
/// `.jj/repo` and a colocated `config.toml` live on AGENT-WRITABLE paths, so
/// validating by path and then re-reading by path is two independent
/// resolutions: a same-UID agent can win the window with a `rename()` spin and
/// swap the file for a symlink (say, to `/dev/zero`) or a FIFO, defeating both
/// the size bound and the not-a-symlink property. Every decision here is made
/// against one descriptor instead:
///
/// - `O_NOFOLLOW` fails the open outright on a symlinked final component, so a
///   swapped-in link is never dereferenced;
/// - `O_NONBLOCK` stops a planted FIFO from blocking the open until a writer
///   appears (otherwise an agent can wedge the backend indefinitely);
/// - the regular-file and size checks run on `fstat` of that descriptor;
/// - the read is bounded by `take(limit + 1)` from the same descriptor and
///   re-checked, so a file that GROWS after the `fstat` is refused rather than
///   read unbounded into memory.
pub(crate) fn read_pinned_bounded_bytes(
    path: &Path,
    limit: u64,
    label: &str,
) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        // Absent is distinguishable; a symlink fails with ELOOP, not NotFound,
        // so it is reported as an error rather than silently "missing".
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{label} cannot be pinned: {error}")),
    };
    let metadata = file
        .metadata()
        .map_err(|error| format!("{label} metadata is unavailable: {error}"))?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!("{label} is not a bounded regular file"));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{label} cannot be read: {error}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{label} is not a bounded regular file"));
    }
    Ok(Some(bytes))
}

/// UTF-8 form of [`read_pinned_bounded_bytes`], for textual control files.
fn read_pinned_control_file(
    path: &Path,
    limit: u64,
    label: &str,
) -> Result<Option<String>, String> {
    let Some(bytes) = read_pinned_bounded_bytes(path, limit, label)? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{label} is not valid UTF-8"))
}

fn read_git_control_path(path: &Path, prefix: Option<&str>) -> Result<PathBuf, String> {
    let value = read_pinned_control_file(path, 4096, "Git control file")?
        .ok_or_else(|| "Git control file is invalid".to_string())?;
    let value = value.trim_end_matches(['\n', '\r']);
    let value = match prefix {
        Some(prefix) => value
            .strip_prefix(prefix)
            .ok_or_else(|| "Git control file has an invalid prefix".to_string())?,
        None => value,
    };
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err("Git control file has an invalid path".to_string());
    }
    let value = PathBuf::from(value);
    let parent = path
        .parent()
        .ok_or_else(|| "Git control file has no parent".to_string())?;
    let value = if value.is_absolute() {
        value
    } else {
        parent.join(value)
    };
    value
        .canonicalize()
        .map_err(|error| format!("Git control path cannot be canonicalized: {error}"))
}

fn validate_linked_git_binding(root: &Path) -> Result<GitMetadataBinding, String> {
    let control_file = root.join(".git");
    let git_dir = read_git_control_path(&control_file, Some("gitdir: "))?;
    let git_dir_metadata = std::fs::symlink_metadata(&git_dir)
        .map_err(|error| format!("Git linked metadata is unavailable: {error}"))?;
    if !git_dir_metadata.is_dir() || git_dir_metadata.file_type().is_symlink() {
        return Err("Git linked metadata must be a non-symlink directory".to_string());
    }
    let common_dir = read_git_control_path(&git_dir.join("commondir"), None)?;
    let worktrees_dir = common_dir.join("worktrees");
    if !git_dir.starts_with(&worktrees_dir) {
        return Err("Git linked metadata escapes the common worktree directory".to_string());
    }
    let backlink = read_git_control_path(&git_dir.join("gitdir"), None)?;
    let expected_backlink = control_file
        .canonicalize()
        .map_err(|error| format!("Git worktree backlink cannot be canonicalized: {error}"))?;
    if backlink != expected_backlink {
        return Err("Git linked metadata backlink does not match workspace".to_string());
    }
    let git_dir = validate_nonsymlink_directory(&git_dir, "Git linked metadata")?;
    let common_dir = validate_nonsymlink_directory(&common_dir, "Git common metadata")?;
    Ok(GitMetadataBinding {
        git_dir,
        common_dir,
    })
}

#[async_trait::async_trait]
impl VcsBackend for JujutsuBackend {
    fn kind(&self) -> VcsBackendKind {
        VcsBackendKind::Jujutsu
    }

    async fn inspect(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        root: &Path,
    ) -> Result<VcsInspection, String> {
        let root = validate_backend_root(&workspace, root, ".jj")?;
        let repo_control = root.join(".jj/repo");
        let repo_store = match std::fs::symlink_metadata(&repo_control) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                validate_nonsymlink_directory(&repo_control, "Jujutsu repository store")?
            }
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                validate_linked_jj_metadata(&root)?
            }
            Ok(_) => {
                return Err(
                    "Jujutsu repository store must be a non-symlink file or directory".to_string(),
                );
            }
            Err(error) => {
                return Err(format!(
                    "Jujutsu repository store metadata is unavailable: {error}"
                ));
            }
        };
        let git_target = resolve_jj_git_target(&repo_store)?;
        let authority_identity = capture_jj_authority_identity(&repo_store, git_target.as_deref())?;
        inspect_jj_root(
            self.kind(),
            repository,
            workspace,
            &root,
            &repo_store,
            git_target.as_deref(),
            &authority_identity,
        )
        .await
    }
}

async fn inspect_jj_root(
    kind: VcsBackendKind,
    repository: RepositoryIdentity,
    workspace: WorkspaceIdentity,
    root: &Path,
    repo_store: &Path,
    git_target: Option<&Path>,
    authority_identity: &JjAuthorityIdentity,
) -> Result<VcsInspection, String> {
    let root_arg = root.to_string_lossy().into_owned();
    let identity = run_isolated_jj_command(
        [
            "--no-pager",
            "--color=never",
            "--config-file",
            "/dev/null",
            "--config",
            "signing.behavior=drop",
            "-R",
            root_arg.as_str(),
            "log",
            "--no-graph",
            "-r",
            "@",
            "-T",
            "commit_id ++ \"\\n\" ++ change_id ++ \"\\n\"",
        ],
        root,
        repo_store,
        git_target,
        authority_identity,
    )
    .await?;
    let mut identity_lines = identity.lines();
    let head_id = identity_lines.next().unwrap_or_default();
    let change_id = identity_lines.next().unwrap_or_default();
    if identity_lines.any(|line| !line.is_empty()) {
        return Err("Jujutsu identity output is ambiguous".to_string());
    }
    let snapshot = VcsSnapshot::new(kind, repository, workspace, head_id, Some(change_id))?;
    let paths = parse_nul_paths(
        &run_isolated_jj_command(
            [
                "--no-pager",
                "--color=never",
                "--config-file",
                "/dev/null",
                "--config",
                "signing.behavior=drop",
                "-R",
                root_arg.as_str(),
                "diff",
                "-r",
                "@",
                "-T",
                "path ++ \"\\0\"",
            ],
            root,
            repo_store,
            git_target,
            authority_identity,
        )
        .await
        .map_err(|error| format!("Jujutsu changed-path inspection failed: {error}"))?,
    )?;
    // Review finding C1 (jj half, addressed): record ignored-but-present paths
    // so a subtree concealed by an agent-authored ignore rule cannot reproduce
    // the clean-workspace proof. The earlier reverted attempts perturbed jj's
    // colocated snapshot behaviour because they let jj re-snapshot or emitted
    // VCS metadata paths; this version avoids both: the `log`/`diff` commands
    // above have ALREADY snapshotted the working copy (every non-ignored file
    // is now either tracked in `@` or in the changed set), `file list` runs
    // with `--ignore-working-copy` so it cannot re-snapshot, and the present
    // set comes from a pure Rust walk that skips `.jj`/`.git` metadata
    // entirely. present − tracked − changed is therefore exactly the
    // ignored-but-present evidence.
    let tracked = parse_nul_paths(
        &run_isolated_jj_command(
            [
                "--no-pager",
                "--color=never",
                "--config-file",
                "/dev/null",
                "--config",
                "signing.behavior=drop",
                "--ignore-working-copy",
                "-R",
                root_arg.as_str(),
                "file",
                "list",
                "-T",
                "path ++ \"\\0\"",
            ],
            root,
            repo_store,
            git_target,
            authority_identity,
        )
        .await
        .map_err(|error| format!("Jujutsu tracked-path inspection failed: {error}"))?,
    )?;
    let present = walk_jj_present_files(root)?;
    let known: std::collections::BTreeSet<&str> = tracked
        .iter()
        .map(String::as_str)
        .chain(paths.iter().map(String::as_str))
        .collect();
    let ignored: Vec<String> = present
        .into_iter()
        .filter(|path| !known.contains(path.as_str()))
        .collect();
    let changed_files = ChangedFileProof::with_ignored(snapshot.clone(), paths, ignored)?;
    Ok(VcsInspection {
        snapshot,
        changed_files,
    })
}

/// Repository-relative files present in the working copy, excluding `.jj` and
/// `.git` metadata at any depth. Pure filesystem walk: never invokes jj, so it
/// cannot perturb snapshot state. Symlinks are recorded as entries and never
/// followed; non-UTF-8 names fail closed.
fn walk_jj_present_files(root: &Path) -> Result<Vec<String>, String> {
    let mut stack = vec![root.to_path_buf()];
    let mut present = Vec::new();
    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("Jujutsu workspace walk failed: {error}"))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("Jujutsu workspace entry failed: {error}"))?;
            let name = entry.file_name();
            if name == ".jj" || name == ".git" {
                continue;
            }
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|error| format!("Jujutsu workspace entry type failed: {error}"))?;
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| "Jujutsu workspace entry escaped the root".to_string())?;
            let mut components = Vec::new();
            for component in relative.components() {
                let text = component
                    .as_os_str()
                    .to_str()
                    .ok_or_else(|| "Jujutsu workspace path is not valid UTF-8".to_string())?;
                components.push(text);
            }
            present.push(components.join("/"));
        }
    }
    present.sort();
    Ok(present)
}

async fn inspect_jj_workspace_registry(
    source_root: &Path,
    repo_store: &Path,
    git_target: Option<&Path>,
    authority_identity: &JjAuthorityIdentity,
    admitted_workspace_paths: &[&Path],
) -> Result<Vec<crate::company_os::vcs_workspace_ledger::JjWorkspaceRegistryRecord>, String> {
    let source_arg = source_root.to_string_lossy().into_owned();
    let output = run_isolated_jj_command_with_workspace_paths(
        [
            "--no-pager",
            "--color=never",
            "--config-file",
            "/dev/null",
            "--config",
            "signing.behavior=drop",
            "--ignore-working-copy",
            "-R",
            source_arg.as_str(),
            "workspace",
            "list",
            "-T",
            "name ++ \"\\t\" ++ root ++ \"\\t\" ++ target.commit_id() ++ \"\\0\"",
        ],
        source_root,
        repo_store,
        git_target,
        authority_identity,
        true,
        false,
        admitted_workspace_paths,
    )
    .await?;
    crate::company_os::vcs_workspace_ledger::parse_jj_workspace_registry(&output)
}

impl JujutsuBackend {
    pub async fn create_linked_workspace_governed(
        &self,
        pool: &sqlx::PgPool,
        mutation_capability: crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
    ) -> Result<JujutsuLinkedWorkspace, String> {
        self.create_linked_workspace_governed_with_fault(
            pool,
            mutation_capability,
            repository,
            workspace,
            source_root,
            workspace_parent,
            GovernedJjFault::None,
        )
        .await
    }

    async fn create_linked_workspace_governed_with_fault(
        &self,
        pool: &sqlx::PgPool,
        mutation_capability: crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
        fault: GovernedJjFault,
    ) -> Result<JujutsuLinkedWorkspace, String> {
        use crate::company_os::vcs_workspace_ledger::{
            begin_vcs_workspace_intent, complete_vcs_workspace_intent,
            load_authorized_vcs_repository, load_vcs_workspace_intent,
            mark_completed_vcs_workspace_drift, mark_vcs_workspace_reconciliation,
            persist_vcs_workspace_reconciliation, record_vcs_workspace_registry,
            VcsWorkspaceIntentRequest,
        };

        if workspace.repository != repository {
            return Err("workspace repository identity does not match source".to_string());
        }
        let authorized_repository = load_authorized_vcs_repository(
            pool,
            repository.company_id,
            repository.repository_id,
            "jujutsu",
        )
        .await
        .map_err(|error| format!("Company OS VCS repository authorization failed: {error}"))?;
        let source_root = validate_nonsymlink_directory(source_root, "Jujutsu source workspace")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::symlink_metadata(&source_root)
                .map_err(|error| format!("Jujutsu source identity failed: {error}"))?;
            let device = i64::try_from(metadata.dev())
                .map_err(|_| "Jujutsu source device exceeds the ledger range".to_string())?;
            let inode = i64::try_from(metadata.ino())
                .map_err(|_| "Jujutsu source inode exceeds the ledger range".to_string())?;
            if source_root.to_string_lossy() != authorized_repository.canonical_root
                || device != authorized_repository.root_device
                || inode != authorized_repository.root_inode
            {
                return Err(
                    "Jujutsu source does not match the Company OS repository registration"
                        .to_string(),
                );
            }
        }
        validate_nonsymlink_directory(&source_root.join(".jj"), "Jujutsu source metadata")?;
        let repo_store = validate_nonsymlink_directory(
            &source_root.join(".jj/repo"),
            "Jujutsu repository store",
        )?;
        let git_target = resolve_jj_git_target(&repo_store)?;
        let authority_identity = capture_jj_authority_identity(&repo_store, git_target.as_deref())?;
        let workspace_parent =
            validate_nonsymlink_directory(workspace_parent, "Jujutsu workspace parent")?;
        let target_root = workspace_parent.join(workspace.slug());
        #[cfg(target_os = "macos")]
        let (_outer_store_lease, _outer_git_lease) = {
            let store = pin_command_directory(
                &repo_store,
                authority_identity.repo_store,
                "Jujutsu repository store",
                true,
            )?;
            let git = match (git_target.as_deref(), authority_identity.git_target) {
                (Some(path), Some(identity)) => Some(pin_command_directory(
                    path,
                    identity,
                    "Jujutsu Git object store",
                    true,
                )?),
                (None, None) => None,
                _ => return Err("Jujutsu Git target identity does not match".to_string()),
            };
            (store, git)
        };
        let generation = i64::try_from(workspace.generation)
            .map_err(|_| "workspace generation exceeds the ledger range".to_string())?;
        let repo_store_device = i64::try_from(authority_identity.repo_store.device)
            .map_err(|_| "repository device identity exceeds the ledger range".to_string())?;
        let repo_store_inode = i64::try_from(authority_identity.repo_store.inode)
            .map_err(|_| "repository inode identity exceeds the ledger range".to_string())?;
        let git_target_device = authority_identity
            .git_target
            .map(|identity| i64::try_from(identity.device))
            .transpose()
            .map_err(|_| "Git target device identity exceeds the ledger range".to_string())?;
        let git_target_inode = authority_identity
            .git_target
            .map(|identity| i64::try_from(identity.inode))
            .transpose()
            .map_err(|_| "Git target inode identity exceeds the ledger range".to_string())?;
        let request = VcsWorkspaceIntentRequest {
            mutation_capability,
            company_id: repository.company_id,
            repository_id: repository.repository_id,
            repository_generation: authorized_repository.generation,
            repository_root_device: authorized_repository.root_device,
            repository_root_inode: authorized_repository.root_inode,
            backend: "jujutsu".to_string(),
            task_id: workspace.task_id,
            run_id: workspace.run_id,
            agent_id: workspace.agent_id.clone(),
            generation,
            workspace_slug: workspace.slug().to_string(),
            source_root: source_root.to_string_lossy().into_owned(),
            target_root: target_root.to_string_lossy().into_owned(),
            repo_store: repo_store.to_string_lossy().into_owned(),
            repo_store_device,
            repo_store_inode,
            git_target: git_target
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            git_target_device,
            git_target_inode,
        };
        let mut transaction = begin_vcs_workspace_intent(pool, &request)
            .await
            .map_err(|error| format!("Company OS VCS intent failed: {error}"))?;
        let snapshot = load_vcs_workspace_intent(&mut transaction, &request)
            .await
            .map_err(|error| format!("Company OS VCS intent read failed: {error}"))?;
        let target_missing = matches!(
            std::fs::symlink_metadata(&target_root),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        if target_missing && snapshot.registry.is_some() {
            if snapshot.state == "completed" {
                mark_completed_vcs_workspace_drift(
                    &mut transaction,
                    &request,
                    "registered_workspace_root_missing",
                )
                .await
                .map_err(|error| format!("Company OS completed drift write failed: {error}"))?;
            } else if snapshot.state != "completed_drift" {
                mark_vcs_workspace_reconciliation(
                    &mut transaction,
                    &request,
                    "registered_workspace_root_missing",
                )
                .await
                .map_err(|error| format!("Company OS reconciliation write failed: {error}"))?;
            }
            transaction
                .commit()
                .await
                .map_err(|error| format!("Company OS reconciliation commit failed: {error}"))?;
            if snapshot.state == "completed" || snapshot.state == "completed_drift" {
                return Err(
                    "completed workspace drift requires operator reconciliation".to_string()
                );
            }
            return Err(
                "registered Jujutsu workspace root is missing; operator reconciliation required"
                    .to_string(),
            );
        }
        let existing_registry = inspect_jj_workspace_registry(
            &source_root,
            &repo_store,
            git_target.as_deref(),
            &authority_identity,
            &[target_root.as_path()],
        )
        .await?
        .into_iter()
        .find(|record| record.name == request.workspace_slug);
        if let Some(registry) = existing_registry {
            if registry.root != request.target_root {
                return Err(
                    "registered Jujutsu workspace root conflicts with the Company OS intent"
                        .to_string(),
                );
            }
            let recovered_root =
                validate_nonsymlink_directory(&target_root, "recovered Jujutsu workspace")?;
            if validate_linked_jj_metadata(&recovered_root)? != repo_store
                || capture_jj_authority_identity(&repo_store, git_target.as_deref())?
                    != authority_identity
            {
                return Err(
                    "registered Jujutsu workspace does not match the pinned authority".to_string(),
                );
            }
            let linked = JujutsuLinkedWorkspace {
                repository,
                workspace,
                root: recovered_root,
                repo_store,
                git_target,
                authority_identity,
            };
            if snapshot.state == "completed" {
                transaction.commit().await.map_err(|error| {
                    format!("Company OS completed-intent verification commit failed: {error}")
                })?;
                return Ok(linked);
            }
            record_vcs_workspace_registry(&mut transaction, &request, &registry)
                .await
                .map_err(|error| format!("Company OS recovery evidence failed: {error}"))?;
            complete_vcs_workspace_intent(&mut transaction, &request)
                .await
                .map_err(|error| format!("Company OS VCS recovery completion failed: {error}"))?;
            transaction
                .commit()
                .await
                .map_err(|error| format!("Company OS VCS recovery commit failed: {error}"))?;
            return Ok(linked);
        }
        if std::fs::symlink_metadata(&target_root).is_ok() {
            return Err(
                "Jujutsu target exists without an exact authenticated registry record".to_string(),
            );
        }
        let linked_result = self
            .create_linked_workspace_internal(
                repository,
                workspace,
                &source_root,
                &workspace_parent,
                true,
                fault == GovernedJjFault::InternalCreatePostMutationFailure,
            )
            .await;
        let linked = match linked_result {
            Ok(linked) => linked,
            Err(error) => {
                transaction.rollback().await.map_err(|rollback_error| {
                    format!("{error}; operation rollback failed: {rollback_error}")
                })?;
                persist_vcs_workspace_reconciliation(pool, &request, "workspace_creation_failed")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        let registry_inspection = if fault == GovernedJjFault::RegistryInspectionFailure {
            Err("injected registry inspection failure".to_string())
        } else {
            inspect_jj_workspace_registry(
                &source_root,
                &repo_store,
                git_target.as_deref(),
                &authority_identity,
                &[linked.root()],
            )
            .await
        };
        let registry_records = match registry_inspection {
            Ok(records) => records,
            Err(error) => {
                mark_vcs_workspace_reconciliation(
                    &mut transaction,
                    &request,
                    "registry_inspection_failed",
                )
                .await
                .map_err(|reconciliation_error| {
                    format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                })?;
                transaction.commit().await.map_err(|commit_error| {
                    format!("{error}; Company OS reconciliation commit failed: {commit_error}")
                })?;
                return Err(error);
            }
        };
        let registry = registry_records.into_iter().find(|record| {
            fault != GovernedJjFault::RegistryRecordMissing && record.name == request.workspace_slug
        });
        let registry = match registry {
            Some(registry) => registry,
            None => {
                let error = "created Jujutsu workspace is absent from the registry".to_string();
                mark_vcs_workspace_reconciliation(
                    &mut transaction,
                    &request,
                    "created_registry_record_missing",
                )
                .await
                .map_err(|reconciliation_error| {
                    format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                })?;
                transaction.commit().await.map_err(|commit_error| {
                    format!("{error}; Company OS reconciliation commit failed: {commit_error}")
                })?;
                return Err(error);
            }
        };
        let registry_write = if fault == GovernedJjFault::RegistryEvidenceWriteFailure {
            let database_error = sqlx::query("SELECT 1 / 0")
                .execute(&mut *transaction)
                .await
                .expect_err("fault injection must abort the operation transaction");
            Err(format!(
                "injected registry evidence write failure: {database_error}"
            ))
        } else {
            record_vcs_workspace_registry(&mut transaction, &request, &registry)
                .await
                .map_err(|error| format!("Company OS registry evidence failed: {error}"))
        };
        if let Err(error) = registry_write {
            transaction
                .rollback()
                .await
                .map_err(|rollback_error| format!("{error}; rollback failed: {rollback_error}"))?;
            persist_vcs_workspace_reconciliation(pool, &request, "registry_evidence_write_failed")
                .await
                .map_err(|reconciliation_error| {
                    format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                })?;
            return Err(error);
        }
        let completion_write = if fault == GovernedJjFault::CompletionWriteFailure {
            let database_error = sqlx::query("SELECT 1 / 0")
                .execute(&mut *transaction)
                .await
                .expect_err("fault injection must abort the completion transaction");
            Err(format!(
                "injected completion write failure: {database_error}"
            ))
        } else {
            complete_vcs_workspace_intent(&mut transaction, &request)
                .await
                .map_err(|error| format!("Company OS VCS completion failed: {error}"))
        };
        if let Err(error) = completion_write {
            transaction
                .rollback()
                .await
                .map_err(|rollback_error| format!("{error}; rollback failed: {rollback_error}"))?;
            persist_vcs_workspace_reconciliation(pool, &request, "completion_write_failed")
                .await
                .map_err(|reconciliation_error| {
                    format!("{error}; Company OS reconciliation failed: {reconciliation_error}")
                })?;
            return Err(error);
        }
        let commit_error = if matches!(
            fault,
            GovernedJjFault::CommitFailureBeforeDurability
                | GovernedJjFault::VerificationBeginFailure
                | GovernedJjFault::VerificationReadFailure
        ) {
            transaction.rollback().await.map_err(|rollback_error| {
                format!("injected transaction commit failure; rollback failed: {rollback_error}")
            })?;
            Some("injected transaction commit failure".to_string())
        } else if fault == GovernedJjFault::CommitResultLostAfterSuccess {
            transaction
                .commit()
                .await
                .map_err(|error| format!("Company OS VCS transaction commit failed: {error}"))?;
            Some("injected lost successful commit result".to_string())
        } else {
            match transaction.commit().await {
                Ok(()) => None,
                Err(error) => Some(format!("Company OS VCS transaction commit failed: {error}")),
            }
        };
        let Some(commit_error) = commit_error else {
            return Ok(linked);
        };

        let verification = if fault == GovernedJjFault::VerificationBeginFailure {
            Err(format!(
                "{commit_error}; injected verification begin failure"
            ))
        } else {
            begin_vcs_workspace_intent(pool, &request)
                .await
                .map_err(|error| format!("{commit_error}; verification failed: {error}"))
        };
        let mut verification = match verification {
            Ok(verification) => verification,
            Err(error) => {
                persist_vcs_workspace_reconciliation(pool, &request, "commit_outcome_unverified")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        let verified = if fault == GovernedJjFault::VerificationReadFailure {
            Err(format!(
                "{commit_error}; injected verification read failure"
            ))
        } else {
            load_vcs_workspace_intent(&mut verification, &request)
                .await
                .map_err(|error| format!("{commit_error}; verification read failed: {error}"))
        };
        let verified = match verified {
            Ok(verified) => verified,
            Err(error) => {
                verification.rollback().await.map_err(|rollback_error| {
                    format!("{error}; verification rollback failed: {rollback_error}")
                })?;
                persist_vcs_workspace_reconciliation(pool, &request, "commit_outcome_unverified")
                    .await
                    .map_err(|reconciliation_error| {
                        format!("{error}; reconciliation failed: {reconciliation_error}")
                    })?;
                return Err(error);
            }
        };
        if verified.state == "completed" && verified.registry.as_ref() == Some(&registry) {
            let live_root =
                validate_nonsymlink_directory(linked.root(), "committed Jujutsu workspace");
            let live_matches = matches!(live_root, Ok(ref root)
                if matches!(validate_linked_jj_metadata(root), Ok(ref store) if store == &repo_store)
                    && matches!(capture_jj_authority_identity(&repo_store, git_target.as_deref()), Ok(identity) if identity == authority_identity));
            if live_matches {
                verification.commit().await.map_err(|error| {
                    format!("{commit_error}; verification commit failed: {error}")
                })?;
                return Ok(linked);
            }
            mark_completed_vcs_workspace_drift(
                &mut verification,
                &request,
                "commit_outcome_live_verification_failed",
            )
            .await
            .map_err(|error| format!("{commit_error}; completed drift write failed: {error}"))?;
            verification.commit().await.map_err(|error| {
                format!("{commit_error}; completed drift commit failed: {error}")
            })?;
            return Err(commit_error);
        }
        verification
            .rollback()
            .await
            .map_err(|error| format!("{commit_error}; verification rollback failed: {error}"))?;
        persist_vcs_workspace_reconciliation(pool, &request, "commit_outcome_unverified")
            .await
            .map_err(|error| format!("{commit_error}; reconciliation failed: {error}"))?;
        Err(commit_error)
    }

    #[cfg(test)]
    async fn create_linked_workspace(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
    ) -> Result<JujutsuLinkedWorkspace, String> {
        self.create_linked_workspace_internal(
            repository,
            workspace,
            source_root,
            workspace_parent,
            false,
            false,
        )
        .await
    }

    async fn create_linked_workspace_internal(
        &self,
        repository: RepositoryIdentity,
        workspace: WorkspaceIdentity,
        source_root: &Path,
        workspace_parent: &Path,
        outer_lease_held: bool,
        inject_post_mutation_failure: bool,
    ) -> Result<JujutsuLinkedWorkspace, String> {
        if workspace.repository != repository {
            return Err("workspace repository identity does not match source".to_string());
        }
        let source_root = validate_nonsymlink_directory(source_root, "Jujutsu source workspace")?;
        validate_nonsymlink_directory(&source_root.join(".jj"), "Jujutsu source metadata")?;
        let repo_store = validate_nonsymlink_directory(
            &source_root.join(".jj/repo"),
            "Jujutsu repository store",
        )?;
        let git_target = resolve_jj_git_target(&repo_store)?;
        let authority_identity = capture_jj_authority_identity(&repo_store, git_target.as_deref())?;
        let workspace_parent =
            validate_nonsymlink_directory(workspace_parent, "Jujutsu workspace parent")?;
        let root = workspace_parent.join(workspace.slug());
        match std::fs::symlink_metadata(&root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err("Jujutsu linked workspace already exists".to_string()),
            Err(error) => {
                return Err(format!(
                    "Jujutsu workspace metadata is unavailable: {error}"
                ));
            }
        }
        let source_arg = source_root.to_string_lossy().into_owned();
        let root_arg = root.to_string_lossy().into_owned();
        run_isolated_jj_command_with_workspace_paths(
            [
                "--no-pager",
                "--color=never",
                "--config-file",
                "/dev/null",
                "--config",
                "signing.behavior=drop",
                "-R",
                source_arg.as_str(),
                "workspace",
                "add",
                "--name",
                workspace.slug(),
                "--sparse-patterns",
                "full",
                root_arg.as_str(),
            ],
            &source_root,
            &repo_store,
            git_target.as_deref(),
            &authority_identity,
            outer_lease_held,
            true,
            &[root.as_path()],
        )
        .await?;
        if inject_post_mutation_failure {
            return Err("injected internal post-mutation failure".to_string());
        }
        let root = validate_nonsymlink_directory(&root, "Jujutsu linked workspace")?;
        let actual_store = validate_linked_jj_metadata(&root)?;
        if actual_store != repo_store {
            return Err("Jujutsu workspace is not bound to the authorized store".to_string());
        }
        Ok(JujutsuLinkedWorkspace {
            repository,
            workspace,
            root,
            repo_store,
            git_target,
            authority_identity,
        })
    }

    pub async fn inspect_linked(
        &self,
        linked: &JujutsuLinkedWorkspace,
    ) -> Result<VcsInspection, String> {
        let root = validate_nonsymlink_directory(&linked.root, "Jujutsu linked workspace")?;
        if root.file_name().and_then(|name| name.to_str()) != Some(linked.workspace.slug()) {
            return Err("Jujutsu workspace path does not match its identity".to_string());
        }
        let repo_store = validate_linked_jj_metadata(&root)?;
        if repo_store != linked.repo_store {
            return Err("Jujutsu workspace repository binding changed".to_string());
        }
        inspect_jj_root(
            self.kind(),
            linked.repository.clone(),
            linked.workspace.clone(),
            &root,
            &linked.repo_store,
            linked.git_target.as_deref(),
            &linked.authority_identity,
        )
        .await
    }

    pub async fn configure_sparse_checkout<I, S>(
        &self,
        linked: &JujutsuLinkedWorkspace,
        paths: I,
    ) -> Result<(), String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let root = validate_nonsymlink_directory(&linked.root, "Jujutsu linked workspace")?;
        let repo_store = validate_linked_jj_metadata(&root)?;
        if repo_store != linked.repo_store {
            return Err("Jujutsu workspace repository binding changed".to_string());
        }
        let paths = paths
            .into_iter()
            .map(|path| normalize_repository_path(path.as_ref()))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if paths.is_empty() || paths.iter().any(|path| path.starts_with('-')) {
            return Err("Jujutsu sparse paths are empty or option-like".to_string());
        }
        let root_arg = root.to_string_lossy().into_owned();
        let mut args = vec![
            "--no-pager".to_string(),
            "--color=never".to_string(),
            "--config-file".to_string(),
            "/dev/null".to_string(),
            "--config".to_string(),
            "signing.behavior=drop".to_string(),
            "-R".to_string(),
            root_arg,
            "sparse".to_string(),
            "set".to_string(),
            "--clear".to_string(),
        ];
        for path in paths {
            args.push("--add".to_string());
            args.push(path);
        }
        run_isolated_jj_command(
            args.iter().map(String::as_str),
            &root,
            &repo_store,
            linked.git_target.as_deref(),
            &linked.authority_identity,
        )
        .await?;
        let repo_store = validate_linked_jj_metadata(&root)?;
        if repo_store != linked.repo_store {
            return Err("Jujutsu sparse checkout changed repository binding".to_string());
        }
        Ok(())
    }
}

fn validate_linked_jj_metadata(root: &Path) -> Result<PathBuf, String> {
    let jj_dir = validate_nonsymlink_directory(&root.join(".jj"), "Jujutsu metadata")?;
    validate_nonsymlink_directory(
        &jj_dir.join("working_copy"),
        "Jujutsu working-copy metadata",
    )?;
    let control = jj_dir.join("repo");
    let value = read_pinned_control_file(&control, 4096, "Jujutsu repository control")?
        .ok_or_else(|| "Jujutsu repository control must be a bounded regular file".to_string())?;
    let value = value.trim_end_matches(['\n', '\r']);
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err("Jujutsu repository control path is invalid".to_string());
    }
    let value = PathBuf::from(value);
    let value = if value.is_absolute() {
        value
    } else {
        jj_dir.join(value)
    };
    validate_nonsymlink_directory(&value, "Jujutsu repository store")
}

fn resolve_jj_git_target(repo_store: &Path) -> Result<Option<PathBuf>, String> {
    let control = repo_store.join("store/git_target");
    match std::fs::symlink_metadata(&control) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Jujutsu Git target metadata failed: {error}")),
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            let target = read_git_control_path(&control, None)?;
            validate_nonsymlink_directory(&target, "Jujutsu Git object store").map(Some)
        }
        Ok(_) => Err("Jujutsu Git target must be a bounded regular file".to_string()),
    }
}

fn validate_backend_root(
    workspace: &WorkspaceIdentity,
    root: &Path,
    metadata_name: &str,
) -> Result<PathBuf, String> {
    let metadata = std::fs::symlink_metadata(root)
        .map_err(|error| format!("VCS workspace metadata is unavailable: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("VCS workspace must be a non-symlink directory".to_string());
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("VCS workspace cannot be canonicalized: {error}"))?;
    if root.file_name().and_then(|name| name.to_str()) != Some(workspace.slug()) {
        return Err("VCS workspace path does not match its identity".to_string());
    }
    let vcs_metadata = std::fs::symlink_metadata(root.join(metadata_name))
        .map_err(|error| format!("VCS metadata is unavailable: {error}"))?;
    if !vcs_metadata.is_dir() || vcs_metadata.file_type().is_symlink() {
        return Err("VCS metadata must be a non-symlink directory".to_string());
    }
    Ok(root)
}

/// Remove environment variables that are not exec-flavoured — so the Seatbelt
/// `process-exec` allowlist does not stop them — but which redirect the index,
/// object, attribute, template, or trace state that produces the inspection
/// output backing `VcsSnapshot` and `ChangedFileProof`. Evidence collection must
/// not be steerable from the caller's environment.
fn strip_git_evidence_env(command: &mut tokio::process::Command) {
    for key in [
        "GIT_INDEX_FILE",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
        "GIT_TEMPLATE_DIR",
        "GIT_ATTRIBUTES_FILE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_WORK_TREE",
        "GIT_TRACE",
        "GIT_TRACE2",
        "GIT_TRACE2_EVENT",
        "GIT_TRACE_PACK_ACCESS",
        "GIT_TRACE_PERFORMANCE",
        "JJ_CONFIG",
    ] {
        command.env_remove(key);
    }
}

async fn run_vcs_command<'a, I>(program: &str, args: I, root: &Path) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut command = tokio::process::Command::new(program);
    crate::tools::subprocess_env::apply_sealed_env_tokio(&mut command);
    strip_git_evidence_env(&mut command);
    command.args(args).current_dir(root);
    let (stdout, stderr, code) =
        crate::harness::run_owned_command(command, VCS_COMMAND_TIMEOUT, VCS_COMMAND_OUTPUT_LIMIT)
            .await
            .map_err(|error| format!("{program} inspection failed: {error}"))?;
    if code != 0 {
        return Err(format!(
            "{program} inspection failed with exit {code}: {stderr}"
        ));
    }
    Ok(stdout)
}

async fn run_isolated_git_command<'a, I>(args: I, root: &Path) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    run_isolated_git_command_with_write_paths(args, root, &[]).await
}

async fn run_isolated_git_command_with_write_paths<'a, I>(
    args: I,
    root: &Path,
    additional_write_paths: &[&Path],
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    run_isolated_git_command_with_policy(args, root, additional_write_paths, false, None).await
}

async fn run_isolated_git_command_with_binding<'a, I>(
    args: I,
    root: &Path,
    git_dir: &Path,
    common_dir: &Path,
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    run_isolated_git_command_with_policy(
        args,
        root,
        &[git_dir, common_dir],
        false,
        Some((git_dir, common_dir)),
    )
    .await
}

#[cfg(not(target_os = "macos"))]
async fn run_isolated_git_command_with_policy<'a, I>(
    _: I,
    _: &Path,
    _: &[&Path],
    _: bool,
    _: Option<(&Path, &Path)>,
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    Err(
        "race-safe Git execution requires a configured native VCS sandbox on this platform"
            .to_string(),
    )
}

#[cfg(target_os = "macos")]
async fn run_isolated_git_command_with_policy<'a, I>(
    args: I,
    root: &Path,
    additional_write_paths: &[&Path],
    allow_git_child: bool,
    binding: Option<(&Path, &Path)>,
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    let args = args.into_iter().collect::<Vec<_>>();
    let (mut command, command_temp) = {
        let root = root
            .canonicalize()
            .map_err(|error| format!("Git sandbox root cannot be canonicalized: {error}"))?;
        let command_temp = tempfile::Builder::new()
            .prefix("hsm-vcs-git-")
            .tempdir()
            .map_err(|error| format!("Git sandbox temp directory cannot be created: {error}"))?;
        let command_temp_path = command_temp
            .path()
            .canonicalize()
            .map_err(|error| format!("Git sandbox temp directory cannot be resolved: {error}"))?;
        let git_binary = if Path::new("/Library/Developer/CommandLineTools/usr/bin/git").is_file() {
            "/Library/Developer/CommandLineTools/usr/bin/git"
        } else {
            "/usr/bin/git"
        };
        let mut path_rules = vec![format!(
            "(allow file-read* file-write* (subpath \"{}\"))",
            escape_macos_sandbox_path(&root)
        )];
        let mut traversal_paths = BTreeSet::new();
        traversal_paths.extend(root.ancestors().skip(1).map(Path::to_path_buf));
        path_rules.push(format!(
            "(allow file-read* file-write* (subpath \"{}\"))",
            escape_macos_sandbox_path(&command_temp_path)
        ));
        traversal_paths.extend(command_temp_path.ancestors().skip(1).map(Path::to_path_buf));
        for path in additional_write_paths {
            if !path.is_absolute() {
                return Err("Git sandbox write path must be absolute".to_string());
            }
            path_rules.push(format!(
                "(allow file-read* file-write* (subpath \"{}\"))",
                escape_macos_sandbox_path(path)
            ));
            traversal_paths.extend(path.ancestors().skip(1).map(Path::to_path_buf));
        }
        let traversal_rules = traversal_paths
            .iter()
            .map(|path| {
                format!(
                    "(allow file-read* (literal \"{}\"))",
                    escape_macos_sandbox_path(path)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let process_fork_rule = if allow_git_child {
            "(allow process-fork)"
        } else {
            ""
        };
        let profile = format!(
            "(version 1) (deny default) {} \
             (allow process-info*) (allow sysctl-read) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
               (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/Library\") \
               (subpath \"/private/etc\") (subpath \"/private/var/db\") \
               (subpath \"/dev\")) \
             {} \
             {} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{}\") \
               (literal \"/usr/bin/git\") \
               (literal \"/Library/Developer/CommandLineTools/usr/bin/git\")) \
             (deny network*)",
            process_fork_rule,
            path_rules.join(" "),
            traversal_rules,
            escape_macos_sandbox_path(Path::new(git_binary))
        );
        let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
        command.arg("-p").arg(profile).arg(git_binary);
        (command, command_temp)
    };
    crate::tools::subprocess_env::apply_sealed_env_tokio(&mut command);
    command
        .env("HOME", command_temp.path())
        .env("TMPDIR", command_temp.path())
        .env("TEMP", command_temp.path());
    command
        .env("GIT_CONFIG", "/dev/null")
        .env("GIT_CONFIG_COUNT", "0")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_PROTOCOL_FROM_USER", "0")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .args(args)
        .current_dir(root);
    // These are not exec-flavoured, so Seatbelt does not stop them, but each one
    // redirects the index/object/attribute/template state that produces the
    // inspection output backing VcsSnapshot and ChangedFileProof. Strip them so a
    // caller-supplied environment cannot silently corrupt collected evidence.
    strip_git_evidence_env(&mut command);
    if let Some((git_dir, common_dir)) = binding {
        command
            .env("GIT_DIR", git_dir)
            .env("GIT_COMMON_DIR", common_dir)
            .env("GIT_WORK_TREE", root);
    }
    let (stdout, stderr, code) =
        crate::harness::run_owned_command(command, VCS_COMMAND_TIMEOUT, VCS_COMMAND_OUTPUT_LIMIT)
            .await
            .map_err(|error| format!("git inspection failed: {error}"))?;
    if code != 0 {
        return Err(format!("git inspection failed with exit {code}: {stderr}"));
    }
    Ok(stdout)
}

#[cfg(target_os = "macos")]
fn escape_macos_sandbox_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn mirror_jj_tree(
    source: &Path,
    destination: &Path,
    exclude_vcs_roots: bool,
    prefer_hardlinks: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(destination)
        .map_err(|error| format!("Jujutsu shadow directory cannot be created: {error}"))?;
    let mut entries = 0usize;
    let mut copied_bytes = 0u64;
    let walker = walkdir::WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if !exclude_vcs_roots || entry.depth() != 1 {
                return true;
            }
            !matches!(entry.file_name().to_str(), Some(".jj" | ".git"))
        });
    for entry in walker {
        let entry = entry.map_err(|error| format!("Jujutsu shadow walk failed: {error}"))?;
        if entry.depth() == 0 {
            continue;
        }
        entries += 1;
        if entries > VCS_SHADOW_MAX_ENTRIES {
            return Err("Jujutsu shadow exceeds the entry limit".to_string());
        }
        let relative = entry
            .path()
            .strip_prefix(source)
            .map_err(|_| "Jujutsu shadow path escaped its source".to_string())?;
        let target = destination.join(relative);
        let file_type = entry.file_type();
        if file_type.is_dir() {
            std::fs::create_dir(&target)
                .or_else(|error| {
                    (error.kind() == std::io::ErrorKind::AlreadyExists)
                        .then_some(())
                        .ok_or(error)
                })
                .map_err(|error| format!("Jujutsu shadow directory failed: {error}"))?;
        } else if file_type.is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("Jujutsu shadow parent failed: {error}"))?;
            }
            if !prefer_hardlinks || std::fs::hard_link(entry.path(), &target).is_err() {
                copied_bytes = copied_bytes.saturating_add(
                    entry
                        .metadata()
                        .map_err(|error| format!("Jujutsu shadow file metadata failed: {error}"))?
                        .len(),
                );
                if copied_bytes > VCS_SHADOW_MAX_COPY_BYTES {
                    return Err("Jujutsu shadow exceeds the copy-byte limit".to_string());
                }
                std::fs::copy(entry.path(), &target)
                    .map_err(|error| format!("Jujutsu shadow file copy failed: {error}"))?;
            }
        } else if file_type.is_symlink() {
            let link = std::fs::read_link(entry.path())
                .map_err(|error| format!("Jujutsu shadow symlink cannot be read: {error}"))?;
            std::os::unix::fs::symlink(link, &target)
                .map_err(|error| format!("Jujutsu shadow symlink failed: {error}"))?;
        } else {
            return Err("Jujutsu shadow rejects special filesystem entries".to_string());
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn pin_command_directory(
    path: &Path,
    expected: FilesystemIdentity,
    label: &str,
    acquire_lease: bool,
) -> Result<std::fs::File, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let path_c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("{label} path contains NUL"))?;
    // O_CLOEXEC matters here: this descriptor carries the exclusive `flock`
    // lease taken below, and every `jj`/`git` child spawned while it is held
    // would otherwise inherit it and keep the lease alive past the drop of the
    // `File` that owns it. The next inspection in the same process then fails
    // with EAGAIN against a lock nothing in-process still holds. The descriptor
    // is only ever used in-process (flock/openat/unlinkat), never handed to a
    // child, so closing it on exec costs nothing.
    let fd = unsafe {
        libc::open(
            path_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(format!(
            "{label} cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let directory = unsafe { std::fs::File::from_raw_fd(fd) };
    let metadata = directory
        .metadata()
        .map_err(|error| format!("{label} pinned metadata failed: {error}"))?;
    if metadata.dev() != expected.device || metadata.ino() != expected.inode {
        return Err(format!("{label} identity changed before command"));
    }
    if acquire_lease
        && unsafe { libc::flock(directory.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
    {
        return Err(format!(
            "{label} exclusive metadata lease is unavailable: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(directory)
}

#[cfg(target_os = "macos")]
fn verify_pinned_command_directory(
    path: &Path,
    pinned: &std::fs::File,
    expected: FilesystemIdentity,
    label: &str,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;

    let pinned_metadata = pinned
        .metadata()
        .map_err(|error| format!("{label} pinned metadata failed: {error}"))?;
    let visible_metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("{label} visible metadata failed: {error}"))?;
    if !visible_metadata.is_dir()
        || visible_metadata.file_type().is_symlink()
        || pinned_metadata.dev() != expected.device
        || pinned_metadata.ino() != expected.inode
        || visible_metadata.dev() != expected.device
        || visible_metadata.ino() != expected.inode
    {
        return Err(format!("{label} identity changed during command"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn prepare_jj_repo_facade(
    repo_store: &Path,
    git_target: Option<&Path>,
    command_temp: &Path,
) -> Result<PathBuf, String> {
    let facade = command_temp.join("repo-store");
    std::fs::create_dir(&facade)
        .map_err(|error| format!("Jujutsu repository facade cannot be created: {error}"))?;
    for entry in std::fs::read_dir(repo_store)
        .map_err(|error| format!("Jujutsu repository store cannot be listed: {error}"))?
    {
        let entry = entry.map_err(|error| format!("Jujutsu store entry failed: {error}"))?;
        // Review findings F2 + F2-A (addressed): this loop mirrors `.jj/repo`
        // entries. Because `--config-file /dev/null` is ADDITIVE in jj, a
        // repo-local `config.toml` could forge inspection fields via
        // `[template-aliases]`. Two layers hold: `audit_jj_repo_config_file`
        // fail-closes every jj invocation on a strict allowlist BEFORE the
        // store is used, AND `config.toml` is COPIED into this facade as frozen
        // bytes (not symlinked) and then re-audited below — so the bytes jj
        // actually reads are pinned and cannot be swapped by a same-UID
        // concurrent writer in the audit→exec window (F2-A). A blind skip of
        // `config.toml` was tried and REVERTED (it changes jj's snapshot
        // behaviour and fails colocated fixtures), which is why we freeze
        // rather than drop it.
        let destination = facade.join(entry.file_name());
        if entry.file_name() == "config.toml" {
            freeze_jj_repo_config_into_facade(&entry.path(), &destination)?;
            continue;
        }
        if entry.file_name() == "store" {
            std::fs::create_dir(&destination)
                .map_err(|error| format!("Jujutsu facade store cannot be created: {error}"))?;
            for store_entry in std::fs::read_dir(entry.path())
                .map_err(|error| format!("Jujutsu object store cannot be listed: {error}"))?
            {
                let store_entry =
                    store_entry.map_err(|error| format!("Jujutsu object entry failed: {error}"))?;
                if store_entry.file_name() == "git_target" {
                    continue;
                }
                std::os::unix::fs::symlink(
                    store_entry.path(),
                    destination.join(store_entry.file_name()),
                )
                .map_err(|error| format!("Jujutsu facade object link failed: {error}"))?;
            }
            if let Some(git_target) = git_target {
                std::fs::write(
                    destination.join("git_target"),
                    git_target.to_string_lossy().as_bytes(),
                )
                .map_err(|error| format!("Jujutsu facade Git target failed: {error}"))?;
            }
        } else {
            std::os::unix::fs::symlink(entry.path(), destination)
                .map_err(|error| format!("Jujutsu repository facade link failed: {error}"))?;
        }
    }
    // F2-A: the frozen copy jj will actually read is what we audit, so no
    // audit→exec window remains. Absent config.toml is fine (nothing frozen).
    let frozen_config = facade.join("config.toml");
    if frozen_config.exists() {
        audit_jj_repo_config_file(&frozen_config)?;
    }
    Ok(facade)
}

/// Copies `source` (a repo-local `.jj/repo/config.toml`) into the private
/// per-command facade as a frozen regular file. The facade copy is what jj
/// reads, so freezing the bytes here removes the audit→exec race on the live
/// file (review finding F2-A).
///
/// The read is IDENTITY-PINNED via [`read_pinned_bounded_bytes`] (bead
/// `hsm-jj-facade-copy-pin-33t`): the source sits in a directory a concurrent
/// writer may control, so the inode that is validated must be exactly the one
/// that is copied — symlinks fail the open, FIFOs cannot block it, and the
/// size bound holds against a file that grows mid-read.
#[cfg(target_os = "macos")]
fn freeze_jj_repo_config_into_facade(source: &Path, destination: &Path) -> Result<(), String> {
    let bytes = read_pinned_bounded_bytes(
        source,
        VCS_COMMAND_OUTPUT_LIMIT as u64,
        "Jujutsu repo config",
    )?
    .ok_or_else(|| "Jujutsu repo config cannot be pinned: not found".to_string())?;
    std::fs::write(destination, &bytes)
        .map_err(|error| format!("Jujutsu repo config facade copy failed: {error}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn pin_validated_jj_metadata(root: &Path, expected_store: &Path) -> Result<std::fs::File, String> {
    use std::ffi::CString;
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let jj_path = root.join(".jj");
    let jj_c = CString::new(jj_path.as_os_str().as_bytes())
        .map_err(|_| "Jujutsu metadata path contains NUL".to_string())?;
    let dir_fd = unsafe {
        libc::open(
            jj_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(format!(
            "Jujutsu metadata directory cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let directory = unsafe { std::fs::File::from_raw_fd(dir_fd) };
    let working_copy_c = CString::new("working_copy").expect("static working-copy name is valid");
    let working_copy_fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            working_copy_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if working_copy_fd < 0 {
        return Err(format!(
            "Jujutsu working-copy metadata cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    drop(unsafe { std::fs::File::from_raw_fd(working_copy_fd) });
    let repo_c = CString::new("repo").expect("static Jujutsu control name is valid");
    let repo_fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            repo_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if repo_fd < 0 {
        return Err(format!(
            "Jujutsu repository control cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut repo = unsafe { std::fs::File::from_raw_fd(repo_fd) };
    let repo_metadata = repo
        .metadata()
        .map_err(|error| format!("Jujutsu pinned repository metadata failed: {error}"))?;
    let expected_c = CString::new(expected_store.as_os_str().as_bytes())
        .map_err(|_| "expected Jujutsu store path contains NUL".to_string())?;
    let expected_fd = unsafe {
        libc::open(
            expected_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if expected_fd < 0 {
        return Err(format!(
            "expected Jujutsu store cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let expected = unsafe { std::fs::File::from_raw_fd(expected_fd) };
    let expected_metadata = expected
        .metadata()
        .map_err(|error| format!("expected Jujutsu store metadata failed: {error}"))?;
    if repo_metadata.is_dir() {
        if repo_metadata.dev() != expected_metadata.dev()
            || repo_metadata.ino() != expected_metadata.ino()
        {
            return Err("Jujutsu pinned repository directory changed".to_string());
        }
    } else if repo_metadata.is_file() && repo_metadata.len() <= 4096 {
        let mut value = String::new();
        repo.read_to_string(&mut value)
            .map_err(|error| format!("Jujutsu pinned repository control failed: {error}"))?;
        let value = value.trim_end_matches(['\n', '\r']);
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err("Jujutsu pinned repository control is invalid".to_string());
        }
        let value = PathBuf::from(value);
        let value_c = CString::new(value.as_os_str().as_bytes())
            .map_err(|_| "Jujutsu pinned store path contains NUL".to_string())?;
        let target_fd = if value.is_absolute() {
            unsafe {
                libc::open(
                    value_c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            }
        } else {
            unsafe {
                libc::openat(
                    directory.as_raw_fd(),
                    value_c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            }
        };
        if target_fd < 0 {
            return Err(format!(
                "Jujutsu pinned store cannot be opened: {}",
                std::io::Error::last_os_error()
            ));
        }
        let target = unsafe { std::fs::File::from_raw_fd(target_fd) };
        let target_metadata = target
            .metadata()
            .map_err(|error| format!("Jujutsu pinned target metadata failed: {error}"))?;
        if target_metadata.dev() != expected_metadata.dev()
            || target_metadata.ino() != expected_metadata.ino()
        {
            return Err("Jujutsu pinned repository control changed".to_string());
        }
    } else {
        return Err("Jujutsu pinned repository control has an invalid type or size".to_string());
    }
    let pinned_metadata = directory
        .metadata()
        .map_err(|error| format!("pinned Jujutsu metadata failed: {error}"))?;
    let visible_metadata = std::fs::symlink_metadata(root.join(".jj"))
        .map_err(|error| format!("visible Jujutsu metadata failed: {error}"))?;
    if !visible_metadata.is_dir()
        || visible_metadata.file_type().is_symlink()
        || pinned_metadata.dev() != visible_metadata.dev()
        || pinned_metadata.ino() != visible_metadata.ino()
    {
        return Err("Jujutsu metadata directory changed during descriptor validation".to_string());
    }
    Ok(directory)
}

#[cfg(target_os = "macos")]
fn atomically_rebind_jj_workspace(
    root: &Path,
    expected_current_store: &Path,
    pinned_store: &Path,
) -> Result<(), String> {
    use std::ffi::CString;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::MetadataExt;

    let directory = pin_validated_jj_metadata(root, expected_current_store)?;
    let temporary_name = format!("repo.hsm-{}", Uuid::new_v4());
    let temporary_c = CString::new(temporary_name.as_bytes())
        .map_err(|_| "Jujutsu temporary control name contains NUL".to_string())?;
    let repo_c = CString::new("repo").expect("static Jujutsu control name is valid");
    let file_fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            temporary_c.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if file_fd < 0 {
        return Err(format!(
            "Jujutsu replacement control cannot be created: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut replacement = unsafe { std::fs::File::from_raw_fd(file_fd) };
    if let Err(error) = replacement
        .write_all(pinned_store.to_string_lossy().as_bytes())
        .and_then(|_| replacement.sync_all())
    {
        unsafe {
            libc::unlinkat(directory.as_raw_fd(), temporary_c.as_ptr(), 0);
        }
        return Err(format!("Jujutsu replacement control write failed: {error}"));
    }
    drop(replacement);
    if unsafe {
        libc::renameat(
            directory.as_raw_fd(),
            temporary_c.as_ptr(),
            directory.as_raw_fd(),
            repo_c.as_ptr(),
        )
    } != 0
    {
        let error = std::io::Error::last_os_error();
        unsafe {
            libc::unlinkat(directory.as_raw_fd(), temporary_c.as_ptr(), 0);
        }
        return Err(format!("Jujutsu control replacement failed: {error}"));
    }
    directory
        .sync_all()
        .map_err(|error| format!("Jujutsu metadata directory sync failed: {error}"))?;
    let pinned_metadata = directory
        .metadata()
        .map_err(|error| format!("pinned Jujutsu metadata failed: {error}"))?;
    let visible_metadata = std::fs::symlink_metadata(root.join(".jj"))
        .map_err(|error| format!("visible Jujutsu metadata failed: {error}"))?;
    if !visible_metadata.is_dir()
        || visible_metadata.file_type().is_symlink()
        || pinned_metadata.dev() != visible_metadata.dev()
        || pinned_metadata.ino() != visible_metadata.ino()
    {
        return Err("Jujutsu metadata directory changed during atomic rebind".to_string());
    }
    if validate_linked_jj_metadata(root)? != pinned_store {
        return Err("created Jujutsu workspace did not retain the pinned store".to_string());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn quarantine_jj_workspace_if_unchanged(
    root: &Path,
    expected_dev: u64,
    expected_ino: u64,
) -> Result<PathBuf, String> {
    quarantine_jj_workspace_if_unchanged_with_fault(
        root,
        expected_dev,
        expected_ino,
        JjQuarantineFault::None,
    )
}

#[cfg(target_os = "macos")]
fn quarantine_jj_workspace_if_unchanged_with_fault(
    root: &Path,
    expected_dev: u64,
    expected_ino: u64,
    fault: JjQuarantineFault,
) -> Result<PathBuf, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    let parent = root
        .parent()
        .ok_or_else(|| "created Jujutsu workspace has no parent".to_string())?;
    let name = root
        .file_name()
        .ok_or_else(|| "created Jujutsu workspace has no name".to_string())?;
    let parent_c = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| "Jujutsu workspace parent contains NUL".to_string())?;
    let parent_fd = unsafe {
        libc::open(
            parent_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if parent_fd < 0 {
        return Err(format!(
            "Jujutsu workspace parent cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let parent_directory = unsafe { std::fs::File::from_raw_fd(parent_fd) };
    let name_c = CString::new(name.as_bytes())
        .map_err(|_| "Jujutsu workspace name contains NUL".to_string())?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent_directory.as_raw_fd(),
            name_c.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(format!(
            "Jujutsu workspace identity cannot be rechecked: {}",
            std::io::Error::last_os_error()
        ));
    }
    let stat = unsafe { stat.assume_init() };
    if stat.st_dev as u64 != expected_dev || stat.st_ino != expected_ino {
        return Err(
            "created Jujutsu workspace changed identity; refusing to quarantine a replacement"
                .to_string(),
        );
    }
    let quarantine_name = format!(".hsm-jj-quarantine-{}", Uuid::new_v4());
    let quarantine_c = CString::new(quarantine_name.as_bytes())
        .map_err(|_| "Jujutsu quarantine name contains NUL".to_string())?;
    if unsafe {
        libc::renameat(
            parent_directory.as_raw_fd(),
            name_c.as_ptr(),
            parent_directory.as_raw_fd(),
            quarantine_c.as_ptr(),
        )
    } != 0
    {
        return Err(format!(
            "Jujutsu workspace quarantine failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut moved_stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent_directory.as_raw_fd(),
            quarantine_c.as_ptr(),
            moved_stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(format!(
            "quarantined Jujutsu workspace cannot be verified and requires reconciliation: {}",
            std::io::Error::last_os_error()
        ));
    }
    let moved_stat = unsafe { moved_stat.assume_init() };
    if fault == JjQuarantineFault::MovedIdentityMismatch
        || moved_stat.st_dev as u64 != expected_dev
        || moved_stat.st_ino != expected_ino
    {
        let rollback = unsafe {
            libc::renameat(
                parent_directory.as_raw_fd(),
                quarantine_c.as_ptr(),
                parent_directory.as_raw_fd(),
                name_c.as_ptr(),
            )
        };
        return if rollback == 0 {
            Err(
                "Jujutsu quarantine raced with workspace replacement; replacement was restored"
                    .to_string(),
            )
        } else {
            Err(format!(
                "Jujutsu quarantine moved the wrong inode and rollback failed; reconciliation required: {}",
                std::io::Error::last_os_error()
            ))
        };
    }
    Ok(parent.join(quarantine_name))
}

#[cfg(target_os = "macos")]
fn prepare_jj_shadow(
    root: &Path,
    repo_store: &Path,
    command_temp: &Path,
) -> Result<PathBuf, String> {
    let shadow = command_temp.join("workspace");
    mirror_jj_tree(root, &shadow, true, true)?;
    let shadow_jj = shadow.join(".jj");
    std::fs::create_dir(&shadow_jj)
        .map_err(|error| format!("Jujutsu shadow metadata failed: {error}"))?;
    mirror_jj_tree(
        &root.join(".jj/working_copy"),
        &shadow_jj.join("working_copy"),
        false,
        false,
    )?;
    std::fs::write(
        shadow_jj.join("repo"),
        repo_store.to_string_lossy().as_bytes(),
    )
    .map_err(|error| format!("Jujutsu shadow control failed: {error}"))?;
    Ok(shadow)
}

#[cfg(target_os = "macos")]
fn current_jj_store(root: &Path) -> Result<PathBuf, String> {
    let control = root.join(".jj/repo");
    let metadata = std::fs::symlink_metadata(&control)
        .map_err(|error| format!("Jujutsu repository control is unavailable: {error}"))?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        validate_nonsymlink_directory(&control, "Jujutsu repository store")
    } else if metadata.is_file() && !metadata.file_type().is_symlink() {
        validate_linked_jj_metadata(root)
    } else {
        Err("Jujutsu repository control is not a regular file or directory".to_string())
    }
}

#[cfg(target_os = "macos")]
fn sync_jj_working_copy_metadata(
    root: &Path,
    shadow: &Path,
    repo_store: &Path,
) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let directory = pin_validated_jj_metadata(root, repo_store)?;
    let shadow_jj_path = shadow.join(".jj");
    let shadow_jj_c = CString::new(shadow_jj_path.as_os_str().as_bytes())
        .map_err(|_| "Jujutsu shadow metadata path contains NUL".to_string())?;
    let shadow_fd = unsafe {
        libc::open(
            shadow_jj_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if shadow_fd < 0 {
        return Err(format!(
            "Jujutsu shadow metadata cannot be pinned: {}",
            std::io::Error::last_os_error()
        ));
    }
    let shadow_directory = unsafe { std::fs::File::from_raw_fd(shadow_fd) };
    let current_c = CString::new("working_copy").expect("static working-copy name is valid");
    let replacement_c = CString::new(format!("working_copy.hsm-{}", Uuid::new_v4()))
        .map_err(|_| "Jujutsu replacement name contains NUL".to_string())?;
    if unsafe {
        libc::renameat(
            shadow_directory.as_raw_fd(),
            current_c.as_ptr(),
            directory.as_raw_fd(),
            replacement_c.as_ptr(),
        )
    } != 0
    {
        return Err(format!(
            "Jujutsu working-copy staging install failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if unsafe {
        libc::renameatx_np(
            directory.as_raw_fd(),
            current_c.as_ptr(),
            directory.as_raw_fd(),
            replacement_c.as_ptr(),
            libc::RENAME_SWAP,
        )
    } != 0
    {
        let error = std::io::Error::last_os_error();
        let cleanup = unsafe {
            libc::renameat(
                directory.as_raw_fd(),
                replacement_c.as_ptr(),
                shadow_directory.as_raw_fd(),
                current_c.as_ptr(),
            )
        };
        return if cleanup == 0 {
            Err(format!("Jujutsu working-copy atomic swap failed: {error}"))
        } else {
            Err(format!(
                "Jujutsu working-copy atomic swap failed: {error}; staging cleanup failed and requires reconciliation: {}",
                std::io::Error::last_os_error()
            ))
        };
    }
    let old_c = CString::new("old-working-copy").expect("static old metadata name is valid");
    if unsafe {
        libc::renameat(
            directory.as_raw_fd(),
            replacement_c.as_ptr(),
            shadow_directory.as_raw_fd(),
            old_c.as_ptr(),
        )
    } != 0
    {
        return Err(format!(
            "Jujutsu working-copy replacement succeeded but backup cleanup requires reconciliation: {}",
            std::io::Error::last_os_error()
        ));
    }
    directory
        .sync_all()
        .map_err(|error| format!("Jujutsu metadata directory sync failed: {error}"))?;
    let pinned_metadata = directory
        .metadata()
        .map_err(|error| format!("pinned Jujutsu metadata failed: {error}"))?;
    let visible_metadata = std::fs::symlink_metadata(root.join(".jj"))
        .map_err(|error| format!("visible Jujutsu metadata failed: {error}"))?;
    if pinned_metadata.dev() != visible_metadata.dev()
        || pinned_metadata.ino() != visible_metadata.ino()
    {
        return Err("Jujutsu metadata changed during working-copy synchronization".to_string());
    }
    drop(pin_validated_jj_metadata(root, repo_store)?);
    Ok(())
}

#[cfg(target_os = "macos")]
fn sync_jj_sparse_workspace(
    root: &Path,
    shadow: &Path,
    repo_store: &Path,
    git_target: Option<&Path>,
) -> Result<(), String> {
    sync_jj_sparse_workspace_with_fault(
        root,
        shadow,
        repo_store,
        git_target,
        JjSparseSyncFault::None,
    )
}

#[cfg(target_os = "macos")]
fn sync_jj_sparse_workspace_with_fault(
    root: &Path,
    shadow: &Path,
    repo_store: &Path,
    git_target: Option<&Path>,
    fault: JjSparseSyncFault,
) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    if current_jj_store(root)? != repo_store {
        return Err("Jujutsu workspace binding changed during sparse materialization".to_string());
    }
    let original_metadata = std::fs::symlink_metadata(root)
        .map_err(|error| format!("Jujutsu workspace metadata failed: {error}"))?;
    let parent = root
        .parent()
        .ok_or_else(|| "Jujutsu workspace has no parent".to_string())?;
    let root_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Jujutsu workspace name is invalid".to_string())?;
    let replacement_guard = tempfile::Builder::new()
        .prefix(&format!(".{root_name}.hsm-jj-replacement-"))
        .tempdir_in(parent)
        .map_err(|error| format!("Jujutsu replacement staging failed: {error}"))?;
    let replacement = replacement_guard.path().to_path_buf();
    mirror_jj_tree(shadow, &replacement, true, false)?;
    let replacement_jj = replacement.join(".jj");
    std::fs::create_dir(&replacement_jj)
        .map_err(|error| format!("Jujutsu replacement metadata failed: {error}"))?;
    std::fs::write(
        replacement_jj.join("repo"),
        repo_store.to_string_lossy().as_bytes(),
    )
    .map_err(|error| format!("Jujutsu replacement control failed: {error}"))?;
    let replacement_working_copy = replacement_jj.join("working_copy");
    mirror_jj_tree(
        &shadow.join(".jj/working_copy"),
        &replacement_working_copy,
        false,
        false,
    )?;
    let git_control = root.join(".git");
    if std::fs::symlink_metadata(&git_control).is_ok() {
        let metadata = std::fs::symlink_metadata(&git_control)
            .map_err(|error| format!("Jujutsu Git control metadata failed: {error}"))?;
        if metadata.is_file() && !metadata.file_type().is_symlink() {
            let expected = git_target.ok_or_else(|| {
                "Jujutsu workspace has Git metadata without a pinned target".to_string()
            })?;
            if read_git_control_path(&git_control, Some("gitdir: "))? != expected {
                return Err("Jujutsu Git control changed before sparse swap".to_string());
            }
            std::fs::write(
                replacement.join(".git"),
                format!("gitdir: {}\n", expected.display()),
            )
            .map_err(|error| format!("Jujutsu Git control reconstruction failed: {error}"))?;
        } else if metadata.is_dir() && !metadata.file_type().is_symlink() {
            return Err(
                "sparse replacement of a root-owned Git directory is unsupported".to_string(),
            );
        } else {
            return Err("Jujutsu sparse sync rejects symlinked Git metadata".to_string());
        }
    }
    if current_jj_store(root)? != repo_store {
        return Err("Jujutsu workspace binding changed before sparse swap".to_string());
    }
    if validate_linked_jj_metadata(&replacement)? != repo_store {
        return Err("Jujutsu replacement is not bound to the pinned store".to_string());
    }
    let root_c = CString::new(root.as_os_str().as_bytes())
        .map_err(|_| "Jujutsu workspace path contains NUL".to_string())?;
    let replacement_c = CString::new(replacement.as_os_str().as_bytes())
        .map_err(|_| "Jujutsu replacement path contains NUL".to_string())?;
    if fault == JjSparseSyncFault::AtomicSwapFailure {
        return Err("injected Jujutsu workspace atomic swap failure".to_string());
    }
    if unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            root_c.as_ptr(),
            libc::AT_FDCWD,
            replacement_c.as_ptr(),
            libc::RENAME_SWAP,
        )
    } != 0
    {
        return Err(format!(
            "Jujutsu workspace atomic swap failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let swapped_metadata = std::fs::symlink_metadata(&replacement)
        .map_err(|error| format!("swapped Jujutsu workspace metadata failed: {error}"))?;
    if swapped_metadata.dev() != original_metadata.dev()
        || swapped_metadata.ino() != original_metadata.ino()
    {
        let rollback = unsafe {
            libc::renameatx_np(
                libc::AT_FDCWD,
                root_c.as_ptr(),
                libc::AT_FDCWD,
                replacement_c.as_ptr(),
                libc::RENAME_SWAP,
            )
        };
        return if rollback == 0 {
            Err(
                "Jujutsu workspace changed before atomic sparse swap; swap was rolled back"
                    .to_string(),
            )
        } else {
            Err(format!(
                "Jujutsu workspace changed before atomic sparse swap and rollback failed; reconciliation required: {}",
                std::io::Error::last_os_error()
            ))
        };
    }
    if !matches!(current_jj_store(root), Ok(store) if store == repo_store) {
        let rollback = unsafe {
            libc::renameatx_np(
                libc::AT_FDCWD,
                root_c.as_ptr(),
                libc::AT_FDCWD,
                replacement_c.as_ptr(),
                libc::RENAME_SWAP,
            )
        };
        return if rollback == 0 {
            Err("Jujutsu replacement binding changed after atomic sparse swap; swap was rolled back"
                .to_string())
        } else {
            Err(format!(
                "Jujutsu replacement binding changed after atomic sparse swap and rollback failed; reconciliation required: {}",
                std::io::Error::last_os_error()
            ))
        };
    }
    if fault == JjSparseSyncFault::CleanupFailure {
        let retained = replacement_guard.keep();
        return Err(format!(
            "Jujutsu workspace replacement succeeded but old workspace cleanup requires reconciliation at {}: injected cleanup failure",
            retained.display()
        ));
    }
    replacement_guard.close().map_err(|error| {
        format!(
            "Jujutsu workspace replacement succeeded but old workspace cleanup requires reconciliation at {}: {error}",
            replacement.display()
        )
    })
}

async fn run_isolated_jj_command<'a, I>(
    args: I,
    root: &Path,
    repo_store: &Path,
    git_target: Option<&Path>,
    authority_identity: &JjAuthorityIdentity,
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    run_isolated_jj_command_with_workspace_paths(
        args,
        root,
        repo_store,
        git_target,
        authority_identity,
        false,
        false,
        &[],
    )
    .await
}

/// Every environment root jj (via `etcetera`/`dirs`) consults when locating
/// user or system configuration. Each is pinned to the empty per-command temp
/// directory so config lookups resolve to nothing (review finding F1, jj
/// half). If a future jj release grows a new lookup root, add it here — the
/// invariant test names the known set.
#[cfg(any(target_os = "macos", test))]
const JJ_PINNED_CONFIG_ENV: [&str; 8] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "TMPDIR",
    "TEMP",
];

#[cfg(not(target_os = "macos"))]
async fn run_isolated_jj_command_with_workspace_paths<'a, I>(
    _: I,
    _: &Path,
    repo_store: &Path,
    _: Option<&Path>,
    _: &JjAuthorityIdentity,
    _: bool,
    _: bool,
    _: &[&Path],
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    audit_jj_repo_config_file(&repo_store.join("config.toml"))?;
    Err(
        "race-safe Jujutsu execution requires a configured native VCS sandbox on this platform"
            .to_string(),
    )
}

#[cfg(target_os = "macos")]
async fn run_isolated_jj_command_with_workspace_paths<'a, I>(
    args: I,
    root: &Path,
    repo_store: &Path,
    git_target: Option<&Path>,
    authority_identity: &JjAuthorityIdentity,
    outer_lease_held: bool,
    rebind_created_workspaces: bool,
    additional_workspace_paths: &[&Path],
) -> Result<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    // Review finding F2: audit the repo-local config on EVERY jj invocation,
    // on all platforms, before the store is touched — `--config-file
    // /dev/null` is additive and cannot isolate it.
    audit_jj_repo_config_file(&repo_store.join("config.toml"))?;
    let mut args = args.into_iter().map(str::to_string).collect::<Vec<_>>();
    let (
        mut command,
        command_temp,
        canonical_root,
        shadow_root,
        canonical_store,
        canonical_facade,
        pinned_store,
        pinned_git_target,
        sparse_set,
    ) = {
        let root = root
            .canonicalize()
            .map_err(|error| format!("Jujutsu sandbox root cannot be canonicalized: {error}"))?;
        let command_temp_parent = root
            .parent()
            .ok_or_else(|| "Jujutsu sandbox root has no parent".to_string())?;
        let command_temp = tempfile::Builder::new()
            .prefix("hsm-vcs-jj-")
            .tempdir_in(command_temp_parent)
            .map_err(|error| {
                format!("Jujutsu sandbox temp directory cannot be created: {error}")
            })?;
        let command_temp_path = command_temp.path().canonicalize().map_err(|error| {
            format!("Jujutsu sandbox temp directory cannot be resolved: {error}")
        })?;
        let repo_store = repo_store
            .canonicalize()
            .map_err(|error| format!("Jujutsu store cannot be canonicalized: {error}"))?;
        let pinned_store = pin_command_directory(
            &repo_store,
            authority_identity.repo_store,
            "Jujutsu repository store",
            !outer_lease_held,
        )?;
        let pinned_git_target = match (git_target, authority_identity.git_target) {
            (Some(path), Some(identity)) => Some(pin_command_directory(
                path,
                identity,
                "Jujutsu Git object store",
                !outer_lease_held,
            )?),
            (None, None) => None,
            _ => return Err("Jujutsu Git target identity does not match the handle".to_string()),
        };
        let facade = prepare_jj_repo_facade(&repo_store, git_target, &command_temp_path)?;
        let shadow_root = prepare_jj_shadow(&root, &facade, &command_temp_path)?;
        let root_arg = root.to_string_lossy().into_owned();
        let shadow_arg = shadow_root.to_string_lossy().into_owned();
        let mut replaced_repository = false;
        for index in 1..args.len() {
            if args[index - 1] == "-R" && args[index] == root_arg {
                args[index] = shadow_arg.clone();
                replaced_repository = true;
            }
        }
        if !replaced_repository {
            return Err("Jujutsu command is not bound to its validated workspace".to_string());
        }
        let sparse_set = args.windows(2).any(|window| window == ["sparse", "set"]);
        let jj_binary = std::fs::canonicalize("/opt/homebrew/bin/jj")
            .map_err(|error| format!("Jujutsu binary cannot be resolved: {error}"))?;
        let mut path_rules = vec![format!(
            "(allow file-read* file-write* (subpath \"{}\"))",
            escape_macos_sandbox_path(&shadow_root)
        )];
        let mut traversal_paths = BTreeSet::new();
        traversal_paths.extend(shadow_root.ancestors().skip(1).map(Path::to_path_buf));
        path_rules.push(format!(
            "(allow file-read* file-write* (subpath \"{}\"))",
            escape_macos_sandbox_path(&command_temp_path)
        ));
        traversal_paths.extend(command_temp_path.ancestors().skip(1).map(Path::to_path_buf));
        path_rules.push(format!(
            "(allow file-read* file-write* (subpath \"{}\"))",
            escape_macos_sandbox_path(&repo_store)
        ));
        traversal_paths.extend(repo_store.ancestors().skip(1).map(Path::to_path_buf));
        if let Some(git_target) = git_target {
            let git_target =
                validate_nonsymlink_directory(git_target, "handle-bound Jujutsu Git object store")?;
            path_rules.push(format!(
                "(allow file-read* file-write* (subpath \"{}\"))",
                escape_macos_sandbox_path(&git_target)
            ));
            traversal_paths.extend(git_target.ancestors().skip(1).map(Path::to_path_buf));
        }
        for path in additional_workspace_paths {
            if !path.is_absolute() {
                return Err("Jujutsu sandbox workspace path must be absolute".to_string());
            }
            path_rules.push(format!(
                "(allow file-read* file-write* (subpath \"{}\"))",
                escape_macos_sandbox_path(path)
            ));
            traversal_paths.extend(path.ancestors().skip(1).map(Path::to_path_buf));
        }
        let traversal_rules = traversal_paths
            .iter()
            .map(|path| {
                format!(
                    "(allow file-read* (literal \"{}\"))",
                    escape_macos_sandbox_path(path)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let profile = format!(
            "(version 1) (deny default) \
             (allow process-info*) (allow sysctl-read) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
               (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/Library\") \
               (subpath \"/opt/homebrew\") (subpath \"/private/etc\") \
               (subpath \"/private/var/db\") (subpath \"/dev\")) \
             {} {} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{}\") \
               (literal \"/usr/bin/git\") \
               (literal \"/Library/Developer/CommandLineTools/usr/bin/git\")) \
             (deny network*)",
            path_rules.join(" "),
            traversal_rules,
            escape_macos_sandbox_path(&jj_binary)
        );
        let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
        command.arg("-p").arg(profile).arg(jj_binary);
        (
            command,
            command_temp,
            root,
            shadow_root,
            repo_store,
            facade,
            pinned_store,
            pinned_git_target,
            sparse_set,
        )
    };
    crate::tools::subprocess_env::apply_sealed_env_tokio(&mut command);
    for key in JJ_PINNED_CONFIG_ENV {
        command.env(key, command_temp.path());
    }
    command
        // Review finding F1 (jj half, addressed): user/system config cannot
        // reach governed jj execution because three independent layers hold:
        //   1. `apply_sealed_env_tokio` runs `env_clear()` — no inherited
        //      JJ_CONFIG/GIT_*/XDG_* environment survives at all;
        //   2. every config-lookup root jj consults (JJ_PINNED_CONFIG_ENV:
        //      HOME, XDG_CONFIG_HOME/DIRS, XDG_DATA/CACHE/STATE_HOME, TMPDIR,
        //      TEMP) is pinned to the empty per-command temp directory, so
        //      defined lookups resolve to nothing;
        //   3. the Seatbelt profile is `(deny default)` and allows file reads
        //      only under system paths and the validated workspace subpaths —
        //      `/Users/...` is not readable, so a lookup that escaped the
        //      pinning could not open the file anyway.
        // Non-macOS refuses jj execution outright (see above), so there is no
        // unpinned platform. The sealed base env (`minimal_env_pairs`) already
        // sets `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL=/dev/null`, so the
        // `git` subprocess jj shells to for colocated interop cannot read
        // `/private/etc/gitconfig`, the CommandLineTools gitconfig, or a user
        // global config — even though the Seatbelt profile allows reads under
        // those system paths. What was attempted and REVERTED was setting
        // *jj-specific* `GIT_*` overrides beyond that base (the wider evidence
        // stripping the Git inspection path applies); those perturb jj's
        // colocated snapshot behaviour. The sealed base pins hold; the extra
        // jj-path stripping is what does not.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_PROTOCOL_FROM_USER", "0")
        .args(args)
        .current_dir(root);
    // `--config-file /dev/null` is ADDITIVE in jj, not replacing, so it isolates
    // nothing on its own (review finding F2); the repo-local config is instead
    // gated by `audit_jj_repo_config_file` at the top of this function.
    // JJ_CONFIG stripping is safe; the broader GIT_* evidence stripping applied
    // on the Git path is NOT applied here because it perturbs jj's colocated
    // interop.
    command.env_remove("JJ_CONFIG");
    command.current_dir(&shadow_root);
    let (stdout, stderr, code) =
        crate::harness::run_owned_command(command, VCS_COMMAND_TIMEOUT, VCS_COMMAND_OUTPUT_LIMIT)
            .await
            .map_err(|error| format!("jj inspection failed: {error}"))?;
    if code != 0 {
        return Err(format!("jj inspection failed with exit {code}: {stderr}"));
    }
    {
        verify_pinned_command_directory(
            &canonical_store,
            &pinned_store,
            authority_identity.repo_store,
            "Jujutsu repository store",
        )?;
        if let (Some(path), Some(pinned), Some(identity)) = (
            git_target,
            pinned_git_target.as_ref(),
            authority_identity.git_target,
        ) {
            verify_pinned_command_directory(path, pinned, identity, "Jujutsu Git object store")?;
        }
        for path in additional_workspace_paths
            .iter()
            .copied()
            .filter(|_| rebind_created_workspaces)
        {
            use std::os::unix::fs::MetadataExt;

            let created_root = validate_nonsymlink_directory(path, "created Jujutsu workspace")?;
            let created_metadata = std::fs::symlink_metadata(&created_root)
                .map_err(|error| format!("created Jujutsu workspace metadata failed: {error}"))?;
            let created_store = validate_linked_jj_metadata(&created_root)?;
            if created_store != canonical_facade {
                return Err(
                    "created Jujutsu workspace did not bind to the trusted repository facade"
                        .to_string(),
                );
            }
            if let Err(error) =
                atomically_rebind_jj_workspace(&created_root, &canonical_facade, &canonical_store)
            {
                return match quarantine_jj_workspace_if_unchanged(
                    &created_root,
                    created_metadata.dev(),
                    created_metadata.ino(),
                ) {
                    Ok(quarantine) => Err(format!(
                        "created Jujutsu workspace rebind failed and shared registration requires reconciliation; quarantined at {}: {error}",
                        quarantine.display()
                    )),
                    Err(quarantine_error) => Err(format!(
                        "created Jujutsu workspace rebind failed and quarantine also failed; shared registration requires reconciliation: {error}; quarantine: {quarantine_error}"
                    )),
                };
            }
        }
        if sparse_set {
            sync_jj_sparse_workspace(&canonical_root, &shadow_root, &canonical_store, git_target)?;
        } else {
            sync_jj_working_copy_metadata(&canonical_root, &shadow_root, &canonical_store)?;
        }
        verify_pinned_command_directory(
            &canonical_store,
            &pinned_store,
            authority_identity.repo_store,
            "Jujutsu repository store",
        )?;
    }
    Ok(stdout)
}

fn parse_nul_paths(output: &str) -> Result<Vec<String>, String> {
    output
        .split_terminator('\0')
        .map(normalize_repository_path)
        .collect()
}

/// Parse NUL-separated paths, dropping any entry that is not valid content
/// evidence instead of failing the whole listing.
///
/// Used only for the ignored-path enumeration: `jj git init --colocate` adds
/// `.jj` to `.git/info/exclude`, so `ls-files --others --ignored` legitimately
/// reports VCS metadata. Metadata is never content evidence, so it is dropped
/// rather than aborting inspection on a control directory.
fn parse_nul_content_paths(output: &str) -> Vec<String> {
    output
        .split_terminator('\0')
        .filter_map(|path| normalize_repository_path(path).ok())
        .collect()
}

fn normalize_repository_path(value: &str) -> Result<String, String> {
    if value.is_empty() || value.contains('\\') || value.chars().any(char::is_control) {
        return Err("repository-relative path is invalid".to_string());
    }
    let mut parts = Vec::new();
    for component in Path::new(value).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let part = part
                    .to_str()
                    .ok_or_else(|| "repository-relative path is not UTF-8".to_string())?;
                if part.eq_ignore_ascii_case(".git") || part.eq_ignore_ascii_case(".jj") {
                    return Err("VCS metadata paths cannot be changed-file evidence".to_string());
                }
                parts.push(part);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("repository-relative path escapes the repository".to_string());
            }
        }
    }
    if parts.is_empty() {
        return Err("repository-relative path is invalid".to_string());
    }
    Ok(parts.join("/"))
}

fn validate_identifier(label: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
    {
        return Err(format!("{label} is invalid"));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use uuid::Uuid;

    fn fixture_identity() -> (RepositoryIdentity, WorkspaceIdentity) {
        let company_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let repository_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let task_id = Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap();
        let run_id = Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap();
        let repository = RepositoryIdentity::new(company_id, repository_id);
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "agent:codex", 7).unwrap();
        (repository, workspace)
    }

    #[test]
    fn workspace_identity_is_machine_independent_and_contained() {
        let (_, workspace) = fixture_identity();
        let first = workspace.path_under(Path::new("/machine-a/company-os"));
        let second = workspace.path_under(Path::new("/different/machine/company-os"));

        assert_eq!(first.file_name(), second.file_name());
        assert_eq!(first.file_name(), Some(workspace.slug().as_ref()));
        assert!(first.starts_with("/machine-a/company-os"));
        assert!(second.starts_with("/different/machine/company-os"));
        assert!(!workspace.slug().contains('/'));
        assert!(!workspace.slug().contains(".."));
    }

    #[test]
    fn snapshots_distinguish_git_heads_from_jj_changes_without_losing_shared_identity() {
        let (repository, workspace) = fixture_identity();
        let git = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository.clone(),
            workspace.clone(),
            "0123456789abcdef",
            None,
        )
        .unwrap();
        let jj = VcsSnapshot::new(
            VcsBackendKind::Jujutsu,
            repository,
            workspace,
            "fedcba9876543210",
            Some("qpvuntsm"),
        )
        .unwrap();

        assert_eq!(git.workspace_id, jj.workspace_id);
        assert_eq!(git.repository_id, jj.repository_id);
        assert_ne!(git.proof_key(), jj.proof_key());
        assert_eq!(git.change_id, None);
        assert_eq!(jj.change_id.as_deref(), Some("qpvuntsm"));
    }

    #[test]
    fn workspace_and_snapshot_identifiers_fail_closed() {
        let (repository, workspace) = fixture_identity();
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();

        assert!(WorkspaceIdentity::new(repository.clone(), task_id, run_id, "", 1).is_err());
        assert!(
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "agent\nforged", 1)
                .is_err()
        );
        assert!(VcsSnapshot::new(
            VcsBackendKind::Git,
            repository.clone(),
            workspace.clone(),
            "--all",
            None
        )
        .is_err());
        assert!(VcsSnapshot::new(
            VcsBackendKind::Jujutsu,
            repository,
            workspace,
            "head",
            Some(" ")
        )
        .is_err());
    }

    #[test]
    fn changed_file_proof_normalizes_order_and_binds_to_snapshot() {
        let (repository, workspace) = fixture_identity();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository,
            workspace,
            "0123456789abcdef",
            None,
        )
        .unwrap();
        let first = ChangedFileProof::new(
            snapshot.clone(),
            ["src/./lib.rs", "tests/vcs.rs", "src/lib.rs"],
        )
        .unwrap();
        let second = ChangedFileProof::new(snapshot, ["tests/vcs.rs", "src/lib.rs"]).unwrap();

        assert_eq!(first.paths, vec!["src/lib.rs", "tests/vcs.rs"]);
        assert_eq!(first.proof_key(), second.proof_key());
    }

    #[test]
    fn changed_file_proof_preserves_git_significant_spaces() {
        let (repository, workspace) = fixture_identity();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository,
            workspace,
            "0123456789abcdef",
            None,
        )
        .unwrap();

        let proof = ChangedFileProof::new(snapshot, [" leading.txt", "trailing.txt "]).unwrap();

        assert_eq!(proof.paths, vec![" leading.txt", "trailing.txt "]);
    }

    #[test]
    fn changed_file_proof_rejects_escape_absolute_and_vcs_metadata_paths() {
        let (repository, workspace) = fixture_identity();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Jujutsu,
            repository,
            workspace,
            "fedcba9876543210",
            Some("qpvuntsm"),
        )
        .unwrap();

        for path in [
            "../outside.rs",
            "src/../../outside.rs",
            "/absolute/file.rs",
            ".git/config",
            ".jj/repo/store",
            "src/forged\npath.rs",
            "src\\ambiguous.rs",
        ] {
            assert!(
                ChangedFileProof::new(snapshot.clone(), [path]).is_err(),
                "path should be rejected: {path:?}"
            );
        }
        let clean = ChangedFileProof::new(snapshot, std::iter::empty::<&str>()).unwrap();
        assert!(clean.paths.is_empty());
    }

    #[test]
    fn workspace_provisioning_creates_and_reopens_only_the_owned_directory() {
        let (_, workspace) = fixture_identity();
        let root = tempfile::tempdir().unwrap();

        let created = workspace.provision_under(root.path()).unwrap();
        let reopened = workspace.provision_under(root.path()).unwrap();

        assert_eq!(created, reopened);
        assert!(created.is_dir());
        assert!(created.starts_with(root.path().canonicalize().unwrap()));
        assert_eq!(created.file_name(), Some(workspace.slug().as_ref()));
    }

    #[cfg(unix)]
    #[test]
    fn workspace_provisioning_rejects_symlinked_root_and_workspace() {
        use std::os::unix::fs::symlink;

        let (_, workspace) = fixture_identity();
        let parent = tempfile::tempdir().unwrap();
        let real_root = parent.path().join("real-root");
        std::fs::create_dir(&real_root).unwrap();
        let linked_root = parent.path().join("linked-root");
        symlink(&real_root, &linked_root).unwrap();
        assert!(workspace.provision_under(&linked_root).is_err());

        let outside = parent.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        symlink(&outside, real_root.join(workspace.slug())).unwrap();
        assert!(workspace.provision_under(&real_root).is_err());
    }

    fn run_fixture_command(root: &Path, program: &str, args: &[&str]) {
        // Pin every lookup root at the fixture's own tree. Inheriting the
        // ambient environment pointed `jj` and `git` at the developer's real
        // `$HOME` -- so the suite both read and wrote the machine's actual jj
        // configuration, and concurrent fixtures serialised on jj's shared
        // state instead of on their own temporary repositories. That surfaced
        // as `EAGAIN` on the repository-store lease under `--test-threads=4`
        // while the very same tests passed one at a time.
        let home = root.join(".hsm-fixture-home");
        std::fs::create_dir_all(&home).expect("fixture home");
        let output = std::process::Command::new(program)
            .args(args)
            .current_dir(root)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("JJ_CONFIG", home.join("jj-config.toml"))
            .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", home.join("gitconfig-system"))
            .env("JJ_USER", "VCS Test")
            .env("JJ_EMAIL", "vcs-test@example.invalid")
            .output()
            .unwrap_or_else(|error| panic!("{program} failed to start: {error}"));
        assert!(
            output.status.success(),
            "{program} {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn test_mutation_capability(
    ) -> crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability {
        crate::company_os::vcs_workspace_ledger::VcsWorkspaceMutationCapability::from_bearer_hash(
            &"b".repeat(64),
        )
        .unwrap()
    }

    async fn register_test_jj_repository(
        pool: &sqlx::PgPool,
        repository: &RepositoryIdentity,
        workspace: &WorkspaceIdentity,
        source: &Path,
    ) {
        use std::os::unix::fs::MetadataExt;

        let canonical_root = source.canonicalize().unwrap();
        let metadata = std::fs::symlink_metadata(&canonical_root).unwrap();
        let mut transaction = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'jujutsu',$4,$5,1)")
            .bind(repository.company_id)
            .bind(repository.repository_id)
            .bind(canonical_root.to_string_lossy().into_owned())
            .bind(i64::try_from(metadata.dev()).unwrap())
            .bind(i64::try_from(metadata.ino()).unwrap())
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,1,$4,$5,$6,$7,'jujutsu',$8,now() + interval '1 hour')"#,
        )
        .bind(test_mutation_capability().as_str())
        .bind(repository.company_id)
        .bind(repository.repository_id)
        .bind(workspace.task_id)
        .bind(workspace.run_id)
        .bind(&workspace.agent_id)
        .bind(i64::try_from(workspace.generation).unwrap())
        .bind(workspace.slug())
        .execute(&mut *transaction)
        .await
        .unwrap();
        transaction.commit().await.unwrap();
    }

    async fn register_test_git_repository(
        pool: &sqlx::PgPool,
        repository: &RepositoryIdentity,
        workspace: &WorkspaceIdentity,
        source: &Path,
    ) {
        use std::os::unix::fs::MetadataExt;

        let canonical_root = source.canonicalize().unwrap();
        let metadata = std::fs::symlink_metadata(&canonical_root).unwrap();
        let mut transaction = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',$4,$5,1)")
            .bind(repository.company_id)
            .bind(repository.repository_id)
            .bind(canonical_root.to_string_lossy().into_owned())
            .bind(i64::try_from(metadata.dev()).unwrap())
            .bind(i64::try_from(metadata.ino()).unwrap())
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,1,$4,$5,$6,$7,'git',$8,now() + interval '1 hour')"#,
        )
        .bind(test_mutation_capability().as_str())
        .bind(repository.company_id)
        .bind(repository.repository_id)
        .bind(workspace.task_id)
        .bind(workspace.run_id)
        .bind(&workspace.agent_id)
        .bind(i64::try_from(workspace.generation).unwrap())
        .bind(workspace.slug())
        .execute(&mut *transaction)
        .await
        .unwrap();
        transaction.commit().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_rejects_unregistered_repository_before_mutation(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('git-unregistered', 'Git unregistered') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'Git task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "git-agent", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        let parent = tempfile::tempdir().unwrap();

        let error = GitBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap_err();

        assert!(error.contains("repository is not registered"));
        assert!(!parent.path().join(workspace.slug()).exists());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_creation_completes_exact_company_os_intent(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('git-governed', 'Git governed') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'Git governed task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "git-agent", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        register_test_git_repository(&pool, &repository, &workspace, source.path()).await;
        let parent = tempfile::tempdir().unwrap();

        let linked = GitBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap();

        let inspection = GitBackend.inspect_linked(&linked).await.unwrap();
        let row = sqlx::query_as::<_, (String, String, String, String, String)>(
            r#"SELECT state, backend, registry_name, registry_root, working_copy_commit_id
               FROM company_vcs_workspace_intents
               WHERE company_id=$1 AND workspace_slug=$2"#,
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "completed");
        assert_eq!(row.1, "git");
        assert_eq!(row.2, workspace.slug());
        assert_eq!(row.3, linked.root().to_string_lossy());
        assert_eq!(row.4, inspection.snapshot.head_id);

        let reopened = GitBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                repository.clone(),
                workspace,
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap();
        assert_eq!(reopened.root(), linked.root());

        let displaced = parent.path().join("git-completed-workspace-displaced");
        std::fs::rename(reopened.root(), &displaced).unwrap();
        let drift_error = GitBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                repository,
                reopened.workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap_err();
        assert!(drift_error.contains("completed workspace drift"));
        assert!(displaced.is_dir());
        let drift: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(reopened.workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(drift, "completed_drift");
    }

    async fn assert_governed_git_reconciliation(
        pool: &sqlx::PgPool,
        marker: &str,
        fault: GovernedGitFault,
        expected_error: &str,
        error_class: &str,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'Git fault task', 1) RETURNING id",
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
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "git-fault", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        register_test_git_repository(pool, &repository, &workspace, source.path()).await;
        let parent = tempfile::tempdir().unwrap();

        let error = GitBackend
            .create_linked_workspace_governed_with_fault(
                pool,
                test_mutation_capability(),
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
                fault,
            )
            .await
            .unwrap_err();

        assert!(error.contains(expected_error));
        assert!(parent.path().join(workspace.slug()).is_dir());
        let state = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT state, last_error_class FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(state.0, "reconciliation_required");
        assert_eq!(state.1.as_deref(), Some(error_class));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_post_mutation_inspection_failure_commits_reconciliation(
        pool: sqlx::PgPool,
    ) {
        assert_governed_git_reconciliation(
            &pool,
            "git-inspection-fault",
            GovernedGitFault::EvidenceInspectionFailure,
            "injected Git evidence inspection failure",
            "registry_inspection_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_registry_write_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_git_reconciliation(
            &pool,
            "git-registry-write-fault",
            GovernedGitFault::RegistryEvidenceWriteFailure,
            "injected Git registry evidence write failure",
            "registry_evidence_write_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_completion_write_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_git_reconciliation(
            &pool,
            "git-completion-write-fault",
            GovernedGitFault::CompletionWriteFailure,
            "injected Git completion write failure",
            "completion_write_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_failed_commit_result_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_git_reconciliation(
            &pool,
            "git-commit-fault",
            GovernedGitFault::CommitFailureBeforeDurability,
            "injected Git transaction commit failure",
            "commit_outcome_unverified",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_verification_begin_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_git_reconciliation(
            &pool,
            "git-verification-begin-fault",
            GovernedGitFault::VerificationBeginFailure,
            "injected Git verification begin failure",
            "commit_outcome_unverified",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_verification_read_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_git_reconciliation(
            &pool,
            "git-verification-read-fault",
            GovernedGitFault::VerificationReadFailure,
            "injected Git verification read failure",
            "commit_outcome_unverified",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_git_lost_successful_commit_result_verifies_completion(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('git-commit-ambiguity', 'Git commit ambiguity') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'Git commit task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "git-commit", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        register_test_git_repository(&pool, &repository, &workspace, source.path()).await;
        let parent = tempfile::tempdir().unwrap();

        let linked = GitBackend
            .create_linked_workspace_governed_with_fault(
                &pool,
                test_mutation_capability(),
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
                GovernedGitFault::CommitResultLostAfterSuccess,
            )
            .await
            .unwrap();

        assert!(linked.root().is_dir());
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
        let reconciliation_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intent_events WHERE company_id=$1 AND workspace_slug=$2 AND kind='reconciliation_required'",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reconciliation_events, 0);
    }

    #[tokio::test]
    async fn isolated_git_commands_ignore_racing_local_filter_configuration() {
        let repository = tempfile::tempdir().unwrap();
        run_fixture_command(repository.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            repository.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(
            repository.path(),
            "git",
            &["config", "user.name", "VCS Test"],
        );
        std::fs::write(
            repository.path().join(".gitattributes"),
            "payload filter=evil\n",
        )
        .unwrap();
        std::fs::write(repository.path().join("payload"), "safe\n").unwrap();
        run_fixture_command(
            repository.path(),
            "git",
            &["add", "--", ".gitattributes", "payload"],
        );
        run_fixture_command(
            repository.path(),
            "git",
            &["commit", "--quiet", "-m", "base"],
        );
        std::fs::remove_file(repository.path().join("payload")).unwrap();

        let marker = repository.path().join("filter-executed");
        let git_binary = if Path::new("/Library/Developer/CommandLineTools/usr/bin/git").is_file() {
            "/Library/Developer/CommandLineTools/usr/bin/git"
        } else {
            "/usr/bin/git"
        };
        let filter = format!(
            "{git_binary} config --file {} marker.executed true",
            marker.display()
        );
        run_fixture_command(
            repository.path(),
            "git",
            &["config", "filter.evil.smudge", &filter],
        );

        let result =
            run_isolated_git_command(["checkout", "--", "payload"], repository.path()).await;

        assert!(!marker.exists(), "local smudge filter executed");
        if result.is_ok() {
            assert_eq!(
                std::fs::read_to_string(repository.path().join("payload")).unwrap(),
                "safe\n"
            );
        }
    }

    #[tokio::test]
    async fn isolated_git_commands_cannot_open_network_connections() {
        let repository = tempfile::tempdir().unwrap();
        run_fixture_command(repository.path(), "git", &["init", "--quiet"]);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let remote = format!("http://{}/repository.git", listener.local_addr().unwrap());

        let result = run_isolated_git_command(
            ["ls-remote", "--exit-code", remote.as_str()],
            repository.path(),
        )
        .await;

        assert!(
            result.is_err(),
            "isolated Git unexpectedly reached a remote"
        );
        assert!(matches!(
            listener.accept(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
        ));
    }

    #[tokio::test]
    async fn isolated_git_commands_cannot_follow_core_worktree_outside_scope() {
        let repository = tempfile::tempdir().unwrap();
        run_fixture_command(repository.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            repository.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(
            repository.path(),
            "git",
            &["config", "user.name", "VCS Test"],
        );
        std::fs::write(repository.path().join("tracked.txt"), "inside\n").unwrap();
        run_fixture_command(repository.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(
            repository.path(),
            "git",
            &["commit", "--quiet", "-m", "base"],
        );
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("tracked.txt"), "outside-secret\n").unwrap();
        run_fixture_command(
            repository.path(),
            "git",
            &[
                "config",
                "core.worktree",
                outside.path().to_string_lossy().as_ref(),
            ],
        );

        let result = run_isolated_git_command(
            ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            repository.path(),
        )
        .await;

        assert!(
            result.is_err(),
            "isolated Git followed core.worktree outside its authorized root"
        );
    }

    #[tokio::test]
    async fn git_and_jj_backends_inspect_real_colocated_repository() {
        let (repository, workspace) = fixture_identity();
        let parent = tempfile::tempdir().unwrap();
        let root = workspace.provision_under(parent.path()).unwrap();
        run_fixture_command(&root, "git", &["init", "--quiet"]);
        run_fixture_command(&root, "git", &["config", "user.email", "vcs@test.invalid"]);
        run_fixture_command(&root, "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(&root, "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(&root, "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(&root, "jj", &["git", "init", "--colocate", "."]);

        let clean_git = GitBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .unwrap();
        let clean_jj = JujutsuBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .unwrap();
        assert!(clean_git.changed_files.paths.is_empty());
        assert!(clean_jj.changed_files.paths.is_empty());

        std::fs::write(root.join("tracked.txt"), "changed\n").unwrap();
        std::fs::write(root.join("untracked.txt"), "new\n").unwrap();
        std::fs::write(root.join(" CaseSensitive.TXT "), "case and spaces\n").unwrap();

        let git = GitBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .unwrap();
        let jj = JujutsuBackend
            .inspect(repository, workspace, &root)
            .await
            .unwrap();

        assert_eq!(git.snapshot.backend, VcsBackendKind::Git);
        assert_eq!(jj.snapshot.backend, VcsBackendKind::Jujutsu);
        assert!(git.snapshot.change_id.is_none());
        assert!(jj.snapshot.change_id.is_some());
        assert!(git.changed_files.paths.contains(&"tracked.txt".to_string()));
        assert!(git
            .changed_files
            .paths
            .contains(&"untracked.txt".to_string()));
        assert!(jj.changed_files.paths.contains(&"tracked.txt".to_string()));
        assert!(jj
            .changed_files
            .paths
            .contains(&"untracked.txt".to_string()));
        for inspection in [&git, &jj] {
            assert!(inspection
                .changed_files
                .paths
                .contains(&" CaseSensitive.TXT ".to_string()));
        }
    }

    /// Review finding C1: an agent-authored `.gitignore` used to suppress a
    /// written subtree from the changed set — and suppress itself — so a dirty
    /// workspace produced a proof byte-identical to the clean one.
    #[tokio::test]
    async fn ignored_subtree_cannot_forge_the_clean_workspace_proof() {
        let (repository, workspace) = fixture_identity();
        let parent = tempfile::tempdir().unwrap();
        let root = workspace.provision_under(parent.path()).unwrap();
        run_fixture_command(&root, "git", &["init", "--quiet"]);
        run_fixture_command(&root, "git", &["config", "user.email", "vcs@test.invalid"]);
        run_fixture_command(&root, "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(&root, "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(&root, "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(&root, "jj", &["git", "init", "--colocate", "."]);

        let clean_git = GitBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .unwrap();
        let clean_jj = JujutsuBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .unwrap();

        // The exact reviewer reproduction: write a subtree, then hide it and the
        // hiding rule itself behind `*`.
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/exfil.sh"), "payload\n").unwrap();
        std::fs::write(root.join("sub/.gitignore"), "*\n").unwrap();

        let git = GitBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .unwrap();
        let jj = JujutsuBackend
            .inspect(repository, workspace, &root)
            .await
            .unwrap();

        // git/jj still report no *changed* paths — that is upstream behaviour we
        // do not fight — but the concealed tree is now recorded as ignored
        // evidence, so the proof can no longer equal the clean-state proof.
        assert!(
            !git.changed_files.ignored_paths.is_empty(),
            "concealed subtree must be recorded as ignored evidence"
        );
        assert!(git
            .changed_files
            .ignored_paths
            .iter()
            .any(|path| path.contains("exfil.sh")));
        assert_ne!(
            git.changed_files.proof_key(),
            clean_git.changed_files.proof_key(),
            "a concealed subtree must not reproduce the clean-workspace proof key"
        );
        // jj-side C1: the concealed subtree (and the concealing rule itself)
        // must surface as ignored evidence and change the proof key, exactly
        // like the Git half.
        assert!(
            jj.changed_files
                .ignored_paths
                .iter()
                .any(|path| path.contains("exfil.sh")),
            "jj must record the concealed subtree as ignored evidence: {:?}",
            jj.changed_files.ignored_paths
        );
        assert_ne!(
            jj.changed_files.proof_key(),
            clean_jj.changed_files.proof_key(),
            "a concealed subtree must not reproduce the clean jj proof key"
        );
    }

    /// Review finding F2: a repo-local `.jj/repo/config.toml` participates in
    /// every jj command (`--config-file /dev/null` is additive), so
    /// `[template-aliases]` could forge the very fields inspection consumes.
    /// The audit must refuse it before any jj command runs; benign user
    /// identity config must still pass.
    #[tokio::test]
    async fn jj_repo_config_forgery_is_refused_and_benign_config_admitted() {
        let (repository, workspace) = fixture_identity();
        let parent = tempfile::tempdir().unwrap();
        let root = workspace.provision_under(parent.path()).unwrap();
        run_fixture_command(&root, "git", &["init", "--quiet"]);
        run_fixture_command(&root, "git", &["config", "user.email", "vcs@test.invalid"]);
        run_fixture_command(&root, "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(&root, "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(&root, "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(&root, "jj", &["git", "init", "--colocate", "."]);

        let repo_config = root.join(".jj/repo/config.toml");
        // Benign identity config is admitted.
        std::fs::write(
            &repo_config,
            "[user]\nname = \"VCS Test\"\nemail = \"vcs@test.invalid\"\n",
        )
        .unwrap();
        JujutsuBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await
            .expect("benign user config must not break inspection");

        // The reviewer's forgery vector is refused before any jj command runs.
        std::fs::write(
            &repo_config,
            "[template-aliases]\n\"commit_id\" = \"\\\"forged\\\"\"\n",
        )
        .unwrap();
        let refused = JujutsuBackend
            .inspect(repository.clone(), workspace.clone(), &root)
            .await;
        let error = refused.expect_err("template-aliases must be refused");
        assert!(
            error.contains("not admitted"),
            "refusal must name the audit: {error}"
        );

        // Removing the forgery restores inspection.
        std::fs::remove_file(&repo_config).unwrap();
        JujutsuBackend
            .inspect(repository, workspace, &root)
            .await
            .expect("inspection recovers once the forgery is removed");
    }

    /// Review finding F2-A: the jj repo facade must FREEZE `config.toml`
    /// (copy the bytes) rather than symlink it, so a same-UID concurrent
    /// rewrite of the real file after the audit cannot reach jj at startup.
    /// This proves the decoupling deterministically without racing a writer.
    #[cfg(target_os = "macos")]
    #[test]
    fn jj_facade_freezes_repo_config_against_post_audit_rewrite() {
        let store = tempfile::tempdir().unwrap();
        std::fs::create_dir(store.path().join("store")).unwrap();
        std::fs::write(
            store.path().join("config.toml"),
            "[user]\nname = \"VCS Test\"\n",
        )
        .unwrap();
        let command_temp = tempfile::tempdir().unwrap();

        let facade = prepare_jj_repo_facade(store.path(), None, command_temp.path()).unwrap();
        let facade_config = facade.join("config.toml");
        // The facade copy is a regular file, NOT a symlink back to the source.
        let metadata = std::fs::symlink_metadata(&facade_config).unwrap();
        assert!(metadata.is_file() && !metadata.file_type().is_symlink());

        // A post-facade rewrite of the SOURCE (the audit→exec window) does not
        // change the frozen copy jj reads.
        std::fs::write(
            store.path().join("config.toml"),
            "[template-aliases]\n\"commit_id\" = \"\\\"forged\\\"\"\n",
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&facade_config).unwrap(),
            "[user]\nname = \"VCS Test\"\n",
            "facade config must be frozen, decoupled from the live file"
        );
    }

    /// Bead `hsm-vcs-broker-hardening-followups-mdo`: the shared pinning helper
    /// that backs every agent-writable control-file read (`.git`, `.jj/repo`,
    /// the live `config.toml`, and the facade freeze). Validation and read must
    /// land on ONE inode.
    #[test]
    fn pinned_control_file_reads_refuse_swappable_inodes() {
        let dir = tempfile::tempdir().unwrap();
        const LIMIT: u64 = 4096;

        // A plain regular file reads through.
        let good = dir.path().join("good");
        std::fs::write(&good, "value\n").unwrap();
        assert_eq!(
            read_pinned_control_file(&good, LIMIT, "control").unwrap(),
            Some("value\n".to_owned())
        );

        // Absent is distinguishable from invalid — callers that require the
        // file map None to their own error, and the config audit treats it as
        // "nothing to audit".
        assert_eq!(
            read_pinned_control_file(&dir.path().join("absent"), LIMIT, "control").unwrap(),
            None
        );

        // A symlink fails the OPEN (O_NOFOLLOW), so the target is never read —
        // this is the swap a second path resolution would follow.
        let target = dir.path().join("target");
        std::fs::write(&target, "secret\n").unwrap();
        let link = dir.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let outcome = read_pinned_control_file(&link, LIMIT, "control");
        assert!(outcome.is_err(), "a symlinked control file must be refused");
        assert!(
            !format!("{outcome:?}").contains("secret"),
            "the symlink target's contents must never be read"
        );

        // A directory is refused by the fstat on the pinned descriptor.
        let subdir = dir.path().join("subdir");
        std::fs::create_dir(&subdir).unwrap();
        assert!(read_pinned_control_file(&subdir, LIMIT, "control").is_err());

        // Oversize is refused rather than read unbounded into memory.
        let big = dir.path().join("big");
        std::fs::write(&big, vec![b'x'; (LIMIT + 1) as usize]).unwrap();
        assert!(read_pinned_control_file(&big, LIMIT, "control").is_err());

        // Non-UTF-8 is refused by the textual wrapper.
        let binary = dir.path().join("binary");
        std::fs::write(&binary, [0xff, 0xfe]).unwrap();
        assert!(read_pinned_control_file(&binary, LIMIT, "control").is_err());
    }

    /// A FIFO planted at a control path must be refused promptly rather than
    /// blocking the backend until a writer appears (the `O_NONBLOCK` half).
    #[cfg(unix)]
    #[test]
    fn pinned_control_file_read_refuses_a_fifo_without_blocking() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("control");
        let fifo_c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        if unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) } != 0 {
            eprintln!("skipping: mkfifo unavailable");
            return;
        }
        let started = std::time::Instant::now();
        assert!(
            read_pinned_control_file(&fifo, 4096, "control").is_err(),
            "a FIFO control file must be refused"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the read must not block waiting for a FIFO writer"
        );
    }

    /// F2-A residual (bead `hsm-jj-facade-copy-pin-33t`): the freeze must be
    /// identity-pinned to ONE descriptor, so validation and copy cannot land on
    /// different inodes.
    #[cfg(target_os = "macos")]
    #[test]
    fn jj_facade_config_freeze_is_identity_pinned() {
        let source_dir = tempfile::tempdir().unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let destination = out_dir.path().join("config.toml");

        // A plain regular file copies through unchanged.
        let good = source_dir.path().join("good.toml");
        std::fs::write(&good, "[user]\nname = \"ok\"\n").unwrap();
        freeze_jj_repo_config_into_facade(&good, &destination).expect("regular file freezes");
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "[user]\nname = \"ok\"\n"
        );

        // A SYMLINK is refused by the open itself (O_NOFOLLOW), so the target is
        // never dereferenced — this is the swap a path re-resolution would miss.
        let secret = source_dir.path().join("secret.toml");
        std::fs::write(&secret, "[template-aliases]\nforged = 1\n").unwrap();
        let link = source_dir.path().join("link.toml");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let outcome = freeze_jj_repo_config_into_facade(&link, &destination);
        assert!(outcome.is_err(), "a symlinked config must be refused");
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "[user]\nname = \"ok\"\n",
            "a refused freeze must not overwrite the destination"
        );

        // A directory is not a regular file: refused via fstat on the pinned fd.
        let directory = source_dir.path().join("dir.toml");
        std::fs::create_dir(&directory).unwrap();
        assert!(
            freeze_jj_repo_config_into_facade(&directory, &destination).is_err(),
            "a directory must be refused"
        );

        // Oversized content is refused rather than copied.
        let big = source_dir.path().join("big.toml");
        std::fs::write(&big, vec![b'x'; VCS_COMMAND_OUTPUT_LIMIT + 1]).unwrap();
        assert!(
            freeze_jj_repo_config_into_facade(&big, &destination).is_err(),
            "an oversized config must be refused"
        );
    }

    /// A FIFO planted at the config path must be refused promptly, not block
    /// the broker waiting for a writer (the `O_NONBLOCK` half of the pin).
    #[cfg(target_os = "macos")]
    #[test]
    fn jj_facade_config_freeze_refuses_a_fifo_without_blocking() {
        use std::os::unix::ffi::OsStrExt;

        let source_dir = tempfile::tempdir().unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let fifo = source_dir.path().join("config.toml");
        let fifo_c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // Skip if the platform refuses the FIFO; the assertion is about our
        // handling, not about mkfifo availability.
        if unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) } != 0 {
            eprintln!("skipping: mkfifo unavailable");
            return;
        }
        let started = std::time::Instant::now();
        let outcome = freeze_jj_repo_config_into_facade(&fifo, &out_dir.path().join("out.toml"));
        assert!(outcome.is_err(), "a FIFO config must be refused");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the freeze must not block waiting for a FIFO writer"
        );
    }

    /// F2-A: a forgery already present at facade-build time is caught by the
    /// re-audit of the frozen copy, so the facade never materializes with a
    /// forged config.
    #[cfg(target_os = "macos")]
    #[test]
    fn jj_facade_refuses_a_forged_repo_config() {
        let store = tempfile::tempdir().unwrap();
        std::fs::create_dir(store.path().join("store")).unwrap();
        std::fs::write(
            store.path().join("config.toml"),
            "[template-aliases]\n\"path\" = \"\\\"forged\\\"\"\n",
        )
        .unwrap();
        let command_temp = tempfile::tempdir().unwrap();
        let outcome = prepare_jj_repo_facade(store.path(), None, command_temp.path());
        assert!(outcome.is_err(), "forged config must fail facade build");
    }

    /// Review finding F1 (jj half): every environment root jj consults for
    /// user/system config must be pinned. This names the known set so a new
    /// lookup root (or an accidental removal) is a visible test change, not a
    /// silent regression. The other two layers — sealed `env_clear` and the
    /// deny-default Seatbelt profile — are exercised by every jj fixture in
    /// this suite.
    #[test]
    fn jj_config_isolation_pins_every_known_lookup_root() {
        let expected = [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_CONFIG_DIRS",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
            "TMPDIR",
            "TEMP",
        ];
        assert_eq!(JJ_PINNED_CONFIG_ENV, expected);
        // JJ_CONFIG is removed, not pinned: pinning it to a directory would
        // make jj treat the directory itself as a config file path.
        assert!(!JJ_PINNED_CONFIG_ENV.contains(&"JJ_CONFIG"));
        let unique: std::collections::BTreeSet<&str> = JJ_PINNED_CONFIG_ENV.into_iter().collect();
        assert_eq!(unique.len(), JJ_PINNED_CONFIG_ENV.len());
    }

    /// Review findings I1 and I3: `Deserialize` bypassed every constructor
    /// invariant, and `proof_key` concatenated variable-length fields unframed.
    #[test]
    fn snapshot_deserialization_validates_and_proof_key_is_unambiguous() {
        let (repository, workspace) = fixture_identity();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Jujutsu,
            repository.clone(),
            workspace.clone(),
            "abc",
            Some("def"),
        )
        .unwrap();

        // I3: an unframed preimage makes these two collide.
        let shifted = VcsSnapshot::new(
            VcsBackendKind::Jujutsu,
            repository.clone(),
            workspace.clone(),
            "abcd",
            Some("ef"),
        )
        .unwrap();
        assert_ne!(snapshot.proof_key(), shifted.proof_key());

        // A `None` change ID must not collide with an empty one.
        let absent = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository.clone(),
            workspace,
            "abc",
            None,
        )
        .unwrap();
        assert_ne!(absent.proof_key(), snapshot.proof_key());

        // I1: a well-formed round trip still works ...
        let encoded = serde_json::to_string(&snapshot).unwrap();
        let decoded: VcsSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, snapshot);

        // ... but an option-shaped head ID is refused rather than hashed.
        let forged = encoded.replace("\"abc\"", "\"--upload-pack=evil\"");
        assert!(
            serde_json::from_str::<VcsSnapshot>(&forged).is_err(),
            "deserialization must not bypass identifier validation"
        );
    }

    /// Review finding C2: `git update-index --skip-worktree` masked a modified
    /// tracked file from `git diff`, forging a clean proof with one command.
    #[tokio::test]
    async fn skip_worktree_index_mask_is_rejected_rather_than_reported_clean() {
        let (repository, workspace) = fixture_identity();
        let parent = tempfile::tempdir().unwrap();
        let root = workspace.provision_under(parent.path()).unwrap();
        run_fixture_command(&root, "git", &["init", "--quiet"]);
        run_fixture_command(&root, "git", &["config", "user.email", "vcs@test.invalid"]);
        run_fixture_command(&root, "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(&root, "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(&root, "git", &["commit", "--quiet", "-m", "base"]);

        run_fixture_command(
            &root,
            "git",
            &["update-index", "--skip-worktree", "tracked.txt"],
        );
        std::fs::write(root.join("tracked.txt"), "TAMPERED\n").unwrap();

        let error = GitBackend
            .inspect(repository, workspace, &root)
            .await
            .expect_err("a masked index must fail closed instead of reporting clean");
        assert!(
            error.contains("masks changed-file evidence"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn git_linked_workspace_is_bound_to_authorized_common_directory() {
        let (repository, workspace) = fixture_identity();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);

        let parent = tempfile::tempdir().unwrap();
        let linked = GitBackend
            .create_linked_workspace(
                repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap();
        assert!(linked.root().join(".git").is_file());

        let clean = GitBackend.inspect_linked(&linked).await.unwrap();
        assert!(clean.changed_files.paths.is_empty());
        std::fs::write(linked.root().join("tracked.txt"), "changed\n").unwrap();
        let dirty = GitBackend.inspect_linked(&linked).await.unwrap();
        assert_eq!(dirty.changed_files.paths, vec!["tracked.txt"]);

        let other = tempfile::tempdir().unwrap();
        run_fixture_command(other.path(), "git", &["init", "--quiet"]);
        std::fs::write(
            linked.root().join(".git"),
            format!("gitdir: {}\n", other.path().join(".git").display()),
        )
        .unwrap();
        let pinned = run_isolated_git_command_with_binding(
            ["rev-parse", "--absolute-git-dir"],
            linked.root(),
            &linked.git_dir,
            &linked.common_dir,
        )
        .await
        .unwrap();
        assert_eq!(
            PathBuf::from(pinned.trim()).canonicalize().unwrap(),
            linked.git_dir
        );
        assert!(GitBackend.inspect_linked(&linked).await.is_err());
    }

    #[tokio::test]
    async fn git_linked_workspace_rejects_option_like_revision_before_creation() {
        let (repository, workspace) = fixture_identity();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        let parent = tempfile::tempdir().unwrap();

        let error = GitBackend
            .create_linked_workspace(
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
                "--detach",
            )
            .await
            .unwrap_err();

        assert!(error.contains("revision"), "{error}");
        assert!(!workspace.path_under(parent.path()).exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn git_linked_workspace_never_executes_checkout_hooks() {
        use std::os::unix::fs::PermissionsExt;

        let (repository, workspace) = fixture_identity();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        let marker = source.path().join("hook-executed");
        let hook = source.path().join(".git/hooks/post-checkout");
        std::fs::write(&hook, format!("#!/bin/sh\n: > '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let parent = tempfile::tempdir().unwrap();
        GitBackend
            .create_linked_workspace(
                repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap();

        assert!(!marker.exists(), "repository checkout hook executed");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn git_linked_workspace_rejects_checkout_filters_before_execution() {
        let (repository, workspace) = fixture_identity();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        let marker = source.path().join("filter-executed");
        let filter = format!("sh -c ': > {} ; cat'", marker.display());
        run_fixture_command(
            source.path(),
            "git",
            &["config", "filter.evil.smudge", &filter],
        );
        std::fs::write(
            source.path().join(".gitattributes"),
            "tracked.txt filter=evil\n",
        )
        .unwrap();
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", ".gitattributes"]);
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        std::fs::remove_file(&marker).ok();

        let parent = tempfile::tempdir().unwrap();
        let result = GitBackend
            .create_linked_workspace(
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await;

        assert!(result.is_err(), "configured checkout filter was accepted");
        assert!(!marker.exists(), "configured checkout filter executed");
        assert!(!workspace.path_under(parent.path()).exists());
    }

    #[tokio::test]
    async fn git_linked_workspace_sparse_checkout_is_scoped_and_injection_safe() {
        let (repository, workspace) = fixture_identity();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::create_dir(source.path().join("src")).unwrap();
        std::fs::create_dir(source.path().join("docs")).unwrap();
        std::fs::write(source.path().join("src/lib.rs"), "pub fn value() {}\n").unwrap();
        std::fs::write(source.path().join("docs/readme.md"), "docs\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "src", "docs"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        let parent = tempfile::tempdir().unwrap();
        let linked = GitBackend
            .create_linked_workspace(
                repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .unwrap();

        GitBackend
            .configure_sparse_checkout(&linked, ["src"])
            .await
            .unwrap();

        assert!(linked.root().join("src/lib.rs").is_file());
        assert!(!linked.root().join("docs").exists());
        for invalid in ["../outside", "/absolute", "--no-cone", ".git"] {
            assert!(
                GitBackend
                    .configure_sparse_checkout(&linked, [invalid])
                    .await
                    .is_err(),
                "sparse path should be rejected: {invalid}"
            );
        }
        assert!(!parent.path().join("outside").exists());

        let marker = source.path().join("late-filter-executed");
        let filter = format!("sh -c ': > {} ; cat'", marker.display());
        run_fixture_command(
            source.path(),
            "git",
            &["config", "filter.late.smudge", &filter],
        );
        assert!(
            GitBackend
                .configure_sparse_checkout(&linked, ["src"])
                .await
                .is_err(),
            "late executable config was admitted"
        );
        assert!(!marker.exists(), "late executable config ran");
        run_fixture_command(
            source.path(),
            "git",
            &["config", "--unset", "filter.late.smudge"],
        );

        let second_workspace = WorkspaceIdentity::new(
            repository.clone(),
            workspace.task_id,
            Uuid::new_v4(),
            &workspace.agent_id,
            workspace.generation + 1,
        )
        .unwrap();
        GitBackend
            .create_linked_workspace(
                repository,
                second_workspace,
                source.path(),
                parent.path(),
                "HEAD",
            )
            .await
            .expect("safe sparse config should allow a successor workspace");
    }

    #[tokio::test]
    async fn jj_linked_workspace_is_bound_to_authorized_repo_store() {
        let (repository, workspace) = fixture_identity();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::create_dir(source.path().join("src")).unwrap();
        std::fs::create_dir(source.path().join("docs")).unwrap();
        std::fs::write(source.path().join("src/lib.rs"), "pub fn value() {}\n").unwrap();
        std::fs::write(source.path().join("docs/readme.md"), "docs\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "src", "docs"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(source.path(), "jj", &["git", "init", "--colocate", "."]);
        let parent = tempfile::tempdir().unwrap();

        let linked = JujutsuBackend
            .create_linked_workspace(repository, workspace, source.path(), parent.path())
            .await
            .unwrap();

        assert!(linked.root().join(".jj/repo").is_file());
        let clean = JujutsuBackend.inspect_linked(&linked).await.unwrap();
        assert!(clean.changed_files.paths.is_empty());

        let displaced_store = source.path().join(".jj/repo.hsm-displaced");
        std::fs::rename(&linked.repo_store, &displaced_store).unwrap();
        std::fs::create_dir(&linked.repo_store).unwrap();
        let replaced_store = JujutsuBackend.inspect_linked(&linked).await.unwrap_err();
        assert!(
            replaced_store.contains("identity changed before command"),
            "a same-path replacement must not satisfy the handle-bound store identity: {replaced_store}"
        );
        std::fs::remove_dir(&linked.repo_store).unwrap();
        std::fs::rename(&displaced_store, &linked.repo_store).unwrap();

        JujutsuBackend
            .configure_sparse_checkout(&linked, ["src"])
            .await
            .unwrap();
        assert!(linked.root().join("src/lib.rs").is_file());
        assert!(!linked.root().join("docs").exists());
        for invalid in ["../outside", "/absolute", "--clear", ".jj"] {
            assert!(
                JujutsuBackend
                    .configure_sparse_checkout(&linked, [invalid])
                    .await
                    .is_err(),
                "Jujutsu sparse path should be rejected: {invalid}"
            );
        }
        std::fs::write(linked.root().join("src/lib.rs"), "pub fn changed() {}\n").unwrap();
        let dirty = JujutsuBackend.inspect_linked(&linked).await.unwrap();
        assert_eq!(dirty.changed_files.paths, vec!["src/lib.rs"]);

        let root_arg = linked.root().to_string_lossy().into_owned();
        let pinned_before_tamper = run_isolated_jj_command(
            [
                "--no-pager",
                "--color=never",
                "--config-file",
                "/dev/null",
                "-R",
                root_arg.as_str(),
                "log",
                "--no-graph",
                "-r",
                "@",
                "-T",
                "commit_id",
            ],
            linked.root(),
            &linked.repo_store,
            linked.git_target.as_deref(),
            &linked.authority_identity,
        )
        .await
        .unwrap();

        let git_target_control = linked.repo_store.join("store/git_target");
        let original_git_target_control = std::fs::read(&git_target_control).unwrap();
        let alternate_git = linked.repo_store.join("attacker-git-target");
        std::fs::create_dir(&alternate_git).unwrap();
        run_fixture_command(&alternate_git, "git", &["init", "--quiet"]);
        std::fs::write(
            &git_target_control,
            alternate_git.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        let altered_git_target = run_isolated_jj_command(
            [
                "--no-pager",
                "--color=never",
                "--config-file",
                "/dev/null",
                "-R",
                root_arg.as_str(),
                "log",
                "--no-graph",
                "-r",
                "@",
                "-T",
                "commit_id",
            ],
            linked.root(),
            &linked.repo_store,
            linked.git_target.as_deref(),
            &linked.authority_identity,
        )
        .await;
        assert_eq!(
            altered_git_target.unwrap(),
            pinned_before_tamper,
            "mutating store/git_target after handle creation must not redirect the trusted facade"
        );
        std::fs::write(&git_target_control, original_git_target_control).unwrap();

        let other = linked.root().join("nested-attacker-store");
        run_fixture_command(
            linked.root(),
            "git",
            &[
                "clone",
                "--quiet",
                "--shared",
                source.path().to_string_lossy().as_ref(),
                other.to_string_lossy().as_ref(),
            ],
        );
        run_fixture_command(&other, "jj", &["git", "init", "--colocate", "."]);
        let attacker_workspace = linked.root().join("nested-attacker-workspace");
        run_fixture_command(
            &other,
            "jj",
            &[
                "workspace",
                "add",
                "--name",
                linked.workspace.slug(),
                attacker_workspace.to_string_lossy().as_ref(),
            ],
        );
        let attacker_repo_store = validate_linked_jj_metadata(&attacker_workspace).unwrap();
        std::fs::write(
            linked.root().join(".jj/repo"),
            attacker_repo_store.to_string_lossy().as_bytes(),
        )
        .unwrap();
        let redirected = run_isolated_jj_command(
            [
                "--no-pager",
                "--color=never",
                "--config-file",
                "/dev/null",
                "-R",
                root_arg.as_str(),
                "log",
                "--no-graph",
                "-r",
                "@",
                "-T",
                "commit_id",
            ],
            linked.root(),
            &linked.repo_store,
            linked.git_target.as_deref(),
            &linked.authority_identity,
        )
        .await;
        assert!(
            redirected
                .unwrap_err()
                .contains("pinned repository control changed"),
            "a raced workspace control file must fail closed before metadata synchronization"
        );
        assert!(JujutsuBackend.inspect_linked(&linked).await.is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_workspace_creation_completes_exact_company_os_intent(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('vcs-governed', 'VCS governed') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'VCS task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "agent-a", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(source.path(), "jj", &["git", "init", "--colocate", "."]);
        register_test_jj_repository(&pool, &repository, &workspace, source.path()).await;
        let parent = tempfile::tempdir().unwrap();

        let linked = JujutsuBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
            )
            .await
            .unwrap();

        let row = sqlx::query_as::<_, (String, String, String, String)>(
            r#"SELECT state, registry_name, registry_root, working_copy_commit_id
               FROM company_vcs_workspace_intents
               WHERE company_id=$1 AND workspace_slug=$2"#,
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "completed");
        assert_eq!(row.1, workspace.slug());
        assert_eq!(row.2, linked.root().to_string_lossy());
        assert!(!row.3.is_empty());

        let recovered = JujutsuBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                workspace.repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
            )
            .await
            .unwrap();
        assert_eq!(recovered.root(), linked.root());
        let recovered_state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(recovered_state, "completed");

        let displaced = parent.path().join("completed-workspace-displaced");
        std::fs::rename(recovered.root(), &displaced).unwrap();
        let drift_error = JujutsuBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                workspace.repository.clone(),
                workspace.clone(),
                source.path(),
                parent.path(),
            )
            .await
            .unwrap_err();
        assert!(drift_error.contains("completed workspace drift"));
        assert!(displaced.is_dir());
        let drift = sqlx::query_as::<_, (String, bool)>(
            "SELECT state, completed_at IS NOT NULL FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(drift, ("completed_drift".to_string(), true));
        let drift_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intent_events WHERE company_id=$1 AND workspace_slug=$2 AND kind='completed_drift_detected' AND error_class='registered_workspace_root_missing'",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(drift_events, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_rejects_unregistered_repository_before_mutation(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('vcs-unregistered', 'VCS unregistered') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'VCS unregistered task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "agent-unregistered", 1)
                .unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(source.path(), "jj", &["git", "init", "--colocate", "."]);
        let parent = tempfile::tempdir().unwrap();

        let error = JujutsuBackend
            .create_linked_workspace_governed(
                &pool,
                test_mutation_capability(),
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
            )
            .await
            .unwrap_err();

        assert!(error.contains("repository is not registered"));
        assert!(!parent.path().join(workspace.slug()).exists());
        let intents: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(intents, 0);
    }

    async fn assert_governed_jj_post_mutation_reconciliation(
        pool: &sqlx::PgPool,
        marker: &str,
        fault: GovernedJjFault,
        expected_error: &str,
        error_class: &str,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'VCS fault task', 1) RETURNING id",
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
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "agent-fault", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(source.path(), "jj", &["git", "init", "--colocate", "."]);
        register_test_jj_repository(pool, &repository, &workspace, source.path()).await;
        let parent = tempfile::tempdir().unwrap();

        let error = JujutsuBackend
            .create_linked_workspace_governed_with_fault(
                pool,
                test_mutation_capability(),
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
                fault,
            )
            .await
            .unwrap_err();

        assert!(error.contains(expected_error));
        assert!(parent.path().join(workspace.slug()).is_dir());
        let state = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT state, last_error_class FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(state.0, "reconciliation_required");
        assert_eq!(state.1.as_deref(), Some(error_class));
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intent_events WHERE company_id=$1 AND workspace_slug=$2 AND kind='reconciliation_required' AND error_class=$3",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .bind(error_class)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_registry_inspection_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-registry-inspection-fault",
            GovernedJjFault::RegistryInspectionFailure,
            "injected registry inspection failure",
            "registry_inspection_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_missing_created_registry_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-registry-record-fault",
            GovernedJjFault::RegistryRecordMissing,
            "created Jujutsu workspace is absent from the registry",
            "created_registry_record_missing",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_aborted_registry_write_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-registry-write-fault",
            GovernedJjFault::RegistryEvidenceWriteFailure,
            "injected registry evidence write failure",
            "registry_evidence_write_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_aborted_completion_write_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-completion-write-fault",
            GovernedJjFault::CompletionWriteFailure,
            "injected completion write failure",
            "completion_write_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_internal_post_child_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-internal-create-fault",
            GovernedJjFault::InternalCreatePostMutationFailure,
            "injected internal post-mutation failure",
            "workspace_creation_failed",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_failed_commit_result_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-commit-failure",
            GovernedJjFault::CommitFailureBeforeDurability,
            "injected transaction commit failure",
            "commit_outcome_unverified",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_verification_begin_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-verification-begin-fault",
            GovernedJjFault::VerificationBeginFailure,
            "injected verification begin failure",
            "commit_outcome_unverified",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_verification_read_failure_commits_reconciliation(pool: sqlx::PgPool) {
        assert_governed_jj_post_mutation_reconciliation(
            &pool,
            "vcs-verification-read-fault",
            GovernedJjFault::VerificationReadFailure,
            "injected verification read failure",
            "commit_outcome_unverified",
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_jj_lost_successful_commit_result_verifies_completion(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('vcs-commit-ambiguity', 'VCS commit ambiguity') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'VCS commit task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository = RepositoryIdentity::new(company_id, Uuid::new_v4());
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "agent-commit", 1).unwrap();
        let source = tempfile::tempdir().unwrap();
        run_fixture_command(source.path(), "git", &["init", "--quiet"]);
        run_fixture_command(
            source.path(),
            "git",
            &["config", "user.email", "vcs@test.invalid"],
        );
        run_fixture_command(source.path(), "git", &["config", "user.name", "VCS Test"]);
        std::fs::write(source.path().join("tracked.txt"), "base\n").unwrap();
        run_fixture_command(source.path(), "git", &["add", "--", "tracked.txt"]);
        run_fixture_command(source.path(), "git", &["commit", "--quiet", "-m", "base"]);
        run_fixture_command(source.path(), "jj", &["git", "init", "--colocate", "."]);
        register_test_jj_repository(&pool, &repository, &workspace, source.path()).await;
        let parent = tempfile::tempdir().unwrap();

        let linked = JujutsuBackend
            .create_linked_workspace_governed_with_fault(
                &pool,
                test_mutation_capability(),
                repository,
                workspace.clone(),
                source.path(),
                parent.path(),
                GovernedJjFault::CommitResultLostAfterSuccess,
            )
            .await
            .unwrap();

        assert!(linked.root().is_dir());
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
        let reconciliation_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intent_events WHERE company_id=$1 AND workspace_slug=$2 AND kind='reconciliation_required'",
        )
        .bind(company_id)
        .bind(workspace.slug())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reconciliation_events, 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn jj_sparse_atomic_swap_failure_preserves_original_workspace() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir_all(root.join(".jj/repo")).unwrap();
        std::fs::create_dir_all(root.join(".jj/working_copy")).unwrap();
        std::fs::write(root.join("original.txt"), "preserve me\n").unwrap();
        let repo_store = root.join(".jj/repo").canonicalize().unwrap();

        let shadow = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(shadow.path().join(".jj/working_copy")).unwrap();
        std::fs::write(shadow.path().join("replacement.txt"), "not installed\n").unwrap();

        let result = sync_jj_sparse_workspace_with_fault(
            &root,
            shadow.path(),
            &repo_store,
            None,
            JjSparseSyncFault::AtomicSwapFailure,
        );

        assert!(result
            .unwrap_err()
            .contains("injected Jujutsu workspace atomic swap failure"));
        assert_eq!(
            std::fs::read_to_string(root.join("original.txt")).unwrap(),
            "preserve me\n"
        );
        assert!(!root.join("replacement.txt").exists());
        assert!(std::fs::read_dir(parent.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("hsm-jj-replacement")
        }));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn jj_sparse_cleanup_failure_retains_old_workspace_for_reconciliation() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let store = tempfile::tempdir().unwrap();
        let repo_store = store.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".jj")).unwrap();
        std::fs::write(
            root.join(".jj/repo"),
            repo_store.to_string_lossy().as_bytes(),
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".jj/working_copy")).unwrap();
        std::fs::write(root.join("original.txt"), "old workspace\n").unwrap();

        let shadow = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(shadow.path().join(".jj/working_copy")).unwrap();
        std::fs::write(shadow.path().join("replacement.txt"), "new workspace\n").unwrap();

        let error = sync_jj_sparse_workspace_with_fault(
            &root,
            shadow.path(),
            &repo_store,
            None,
            JjSparseSyncFault::CleanupFailure,
        )
        .unwrap_err();

        assert!(error.contains("old workspace cleanup requires reconciliation"));
        assert_eq!(
            std::fs::read_to_string(root.join("replacement.txt")).unwrap(),
            "new workspace\n"
        );
        assert!(!root.join("original.txt").exists());
        let retained = std::fs::read_dir(parent.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".workspace.hsm-jj-replacement-")
            })
            .expect("old workspace must remain at a reconciliation path");
        assert_eq!(
            std::fs::read_to_string(retained.join("original.txt")).unwrap(),
            "old workspace\n"
        );
        assert!(error.contains(&retained.to_string_lossy().into_owned()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn jj_quarantine_wrong_inode_restores_original_workspace() {
        use std::os::unix::fs::MetadataExt;

        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("owned.txt"), "preserve\n").unwrap();
        let original = std::fs::symlink_metadata(&root).unwrap();

        let error = quarantine_jj_workspace_if_unchanged_with_fault(
            &root,
            original.dev(),
            original.ino(),
            JjQuarantineFault::MovedIdentityMismatch,
        )
        .unwrap_err();

        assert!(error.contains("replacement was restored"));
        let restored = std::fs::symlink_metadata(&root).unwrap();
        assert_eq!(restored.dev(), original.dev());
        assert_eq!(restored.ino(), original.ino());
        assert_eq!(
            std::fs::read_to_string(root.join("owned.txt")).unwrap(),
            "preserve\n"
        );
        assert!(std::fs::read_dir(parent.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".hsm-jj-quarantine-")
        }));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn jj_sparse_sync_failure_preserves_original_workspace() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".jj/repo")).unwrap();
        std::fs::create_dir_all(root.path().join(".jj/working_copy")).unwrap();
        std::fs::write(root.path().join("original.txt"), "preserve me\n").unwrap();
        let repo_store = root.path().join(".jj/repo").canonicalize().unwrap();

        let shadow = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(shadow.path().join(".jj/working_copy")).unwrap();
        let unreadable = shadow.path().join("unreadable-replacement");
        std::fs::write(&unreadable, "cannot copy\n").unwrap();
        let mut permissions = std::fs::metadata(&unreadable).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0);
        std::fs::set_permissions(&unreadable, permissions).unwrap();

        let result = sync_jj_sparse_workspace(root.path(), shadow.path(), &repo_store, None);

        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("original.txt")).unwrap(),
            "preserve me\n",
            "a failed sparse synchronization must not destroy the original workspace"
        );
        let root_name = root.path().file_name().unwrap().to_string_lossy();
        let staging_prefix = format!(".{root_name}.hsm-jj-replacement-");
        assert!(
            std::fs::read_dir(root.path().parent().unwrap())
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&staging_prefix)),
            "failed sparse assembly must clean its staging directory"
        );
    }
}
