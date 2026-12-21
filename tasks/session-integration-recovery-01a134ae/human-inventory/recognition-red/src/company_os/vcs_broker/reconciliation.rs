//! Publication ledger and crash reconciliation.
//!
//! WHAT THIS OWNS. Two halves of one problem. The **ledger** is the Postgres
//! state machine every governed publication moves through — begin, verify
//! prepared, record published, complete, or mark for reconciliation. The
//! **recovery session** is what runs afterwards when a publication did not
//! reach a terminal state, reconstructs the workspace it was mid-way through,
//! and either finishes or refuses it.
//!
//! WHY THEY BELONG TOGETHER AND APART FROM THE BROKER. A publication spans a
//! filesystem commit and a database row, and there is no transaction across
//! both. Everything here exists to make that gap survivable: the ledger records
//! intent before the filesystem acts, and recovery reads that intent back after
//! a crash. Splitting them would put the writer and its reader in different
//! files while leaving neither self-contained.
//!
//! Extracted from `vcs_broker.rs` on 2026-08-07 (bead `hsm-th1.2`). It was the
//! loosest-coupled seam in the file by a wide margin — 1,208 lines with 23
//! definitions, reaching outward to only five parent helpers (digest, directory
//! open, publication-intent read, snapshot identity).
//!
//! CONCURRENCY NOTE. Recovery serialises on a dedicated advisory lock
//! (`VCS_BROKER_RECOVERY_LOCK_*`) rather than the per-workspace lock the normal
//! publication path uses. Two recovery sessions racing over the same orphaned
//! publication would each believe they owned it.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VcsBrokerLedgerFault {
    None,
    #[cfg(test)]
    LostSuccessfulCommit,
    #[cfg(test)]
    CommitFailureBeforeDurability,
}

const VCS_BROKER_RECOVERY_LOCK_NAMESPACE: i32 = 0x4853_4d56;
const VCS_BROKER_RECOVERY_LOCK_ID: i32 = 0x4252_4f4b;

pub struct VcsBrokerRecoverySession {
    connection: sqlx::pool::PoolConnection<sqlx::Postgres>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VcsBrokerRecoveryReport {
    recovered: u64,
    reconciliation_required: u64,
}

impl VcsBrokerRecoveryReport {
    pub fn recovered(&self) -> u64 {
        self.recovered
    }

    pub fn reconciliation_required(&self) -> u64 {
        self.reconciliation_required
    }
}

impl std::fmt::Debug for VcsBrokerRecoverySession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VcsBrokerRecoverySession")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, sqlx::FromRow)]
pub(super) struct VcsBrokerRecoveryRow {
    company_id: Uuid,
    request_id: Uuid,
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: i64,
    workspace_slug: String,
    backend: String,
    state: String,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    successor_device: i64,
    successor_inode: i64,
    predecessor_device: Option<i64>,
    predecessor_inode: Option<i64>,
    last_error_class: Option<String>,
}

#[derive(Debug)]
pub struct VcsBrokerRecoverablePublication {
    company_id: Uuid,
    request_id: Uuid,
    repository_id: Uuid,
    repository_generation: u64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: u64,
    workspace_slug: String,
    backend: VcsBackendKind,
    state: String,
    content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    successor_device: u64,
    successor_inode: u64,
    predecessor_identity: Option<(u64, u64)>,
    last_error_class: Option<String>,
}

impl VcsBrokerRecoverablePublication {
    pub fn company_id(&self) -> Uuid {
        self.company_id
    }

    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn repository_id(&self) -> Uuid {
        self.repository_id
    }

    pub fn repository_generation(&self) -> u64 {
        self.repository_generation
    }

    pub fn task_id(&self) -> Uuid {
        self.task_id
    }

    pub fn run_id(&self) -> Uuid {
        self.run_id
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    pub fn workspace_generation(&self) -> u64 {
        self.workspace_generation
    }

    pub fn workspace_slug(&self) -> &str {
        &self.workspace_slug
    }

    pub fn backend(&self) -> VcsBackendKind {
        self.backend
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    pub fn content_digest(&self) -> &str {
        &self.content_digest
    }

    pub fn vcs_commit_id(&self) -> &str {
        &self.vcs_commit_id
    }

    pub fn vcs_change_id(&self) -> Option<&str> {
        self.vcs_change_id.as_deref()
    }

    pub fn successor_identity(&self) -> (u64, u64) {
        (self.successor_device, self.successor_inode)
    }

    pub fn predecessor_identity(&self) -> Option<(u64, u64)> {
        self.predecessor_identity
    }

    pub fn last_error_class(&self) -> Option<&str> {
        self.last_error_class.as_deref()
    }
}

impl TryFrom<VcsBrokerRecoveryRow> for VcsBrokerRecoverablePublication {
    type Error = String;

    fn try_from(row: VcsBrokerRecoveryRow) -> Result<Self, Self::Error> {
        let repository_generation = u64::try_from(row.repository_generation)
            .map_err(|_| "VCS broker recovery repository generation is invalid".to_string())?;
        let workspace_generation = u64::try_from(row.workspace_generation)
            .map_err(|_| "VCS broker recovery workspace generation is invalid".to_string())?;
        let successor_device = u64::try_from(row.successor_device)
            .map_err(|_| "VCS broker recovery successor device is invalid".to_string())?;
        let successor_inode = u64::try_from(row.successor_inode)
            .map_err(|_| "VCS broker recovery successor inode is invalid".to_string())?;
        if repository_generation == 0 || successor_inode == 0 {
            return Err("VCS broker recovery identity is invalid".to_string());
        }
        let predecessor_identity = match (row.predecessor_device, row.predecessor_inode) {
            (None, None) => None,
            (Some(device), Some(inode)) => {
                let device = u64::try_from(device)
                    .map_err(|_| "VCS broker recovery predecessor device is invalid".to_string())?;
                let inode = u64::try_from(inode)
                    .map_err(|_| "VCS broker recovery predecessor inode is invalid".to_string())?;
                if inode == 0 {
                    return Err("VCS broker recovery predecessor inode is invalid".to_string());
                }
                Some((device, inode))
            }
            _ => return Err("VCS broker recovery predecessor identity is incomplete".to_string()),
        };
        let backend = match row.backend.as_str() {
            "git" => VcsBackendKind::Git,
            "jujutsu" => VcsBackendKind::Jujutsu,
            _ => return Err("VCS broker recovery backend is invalid".to_string()),
        };
        if !matches!(
            row.state.as_str(),
            "prepared" | "published" | "reconciliation_required" | "commit_outcome_unverified"
        ) {
            return Err("VCS broker recovery state is invalid".to_string());
        }
        if row.content_digest.len() != 64
            || !row
                .content_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("VCS broker recovery content digest is invalid".to_string());
        }
        let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
            row.company_id,
            row.repository_id,
        );
        let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
            repository,
            row.task_id,
            row.run_id,
            &row.agent_id,
            workspace_generation,
        )?;
        if workspace.slug() != row.workspace_slug {
            return Err("VCS broker recovery workspace slug is not deterministic".to_string());
        }
        validate_broker_snapshot_identity(
            backend,
            &row.vcs_commit_id,
            row.vcs_change_id.as_deref(),
        )?;
        Ok(Self {
            company_id: row.company_id,
            request_id: row.request_id,
            repository_id: row.repository_id,
            repository_generation,
            task_id: row.task_id,
            run_id: row.run_id,
            agent_id: row.agent_id,
            workspace_generation,
            workspace_slug: row.workspace_slug,
            backend,
            state: row.state,
            content_digest: row.content_digest,
            vcs_commit_id: row.vcs_commit_id,
            vcs_change_id: row.vcs_change_id,
            successor_device,
            successor_inode,
            predecessor_identity,
            last_error_class: row.last_error_class,
        })
    }
}

impl VcsBrokerRecoverySession {
    pub async fn acquire(pool: &sqlx::PgPool) -> Result<Self, String> {
        let mut connection = pool
            .acquire()
            .await
            .map_err(|error| format!("VCS broker recovery connection failed: {error}"))?;
        connection.close_on_drop();
        sqlx::query("SET ROLE hsm_vcs_broker")
            .execute(&mut *connection)
            .await
            .map_err(|error| format!("VCS broker recovery role is unavailable: {error}"))?;
        let acquired = sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1, $2)")
            .bind(VCS_BROKER_RECOVERY_LOCK_NAMESPACE)
            .bind(VCS_BROKER_RECOVERY_LOCK_ID)
            .fetch_one(&mut *connection)
            .await
            .map_err(|error| format!("VCS broker recovery lock failed: {error}"))?;
        if !acquired {
            return Err("VCS broker startup recovery is already active".to_string());
        }
        Ok(Self { connection })
    }

    pub async fn load_batch(
        &mut self,
        limit: u16,
    ) -> Result<Vec<VcsBrokerRecoverablePublication>, String> {
        if limit == 0 || limit > 1000 {
            return Err("VCS broker recovery batch limit is invalid".to_string());
        }
        let rows = sqlx::query_as::<_, VcsBrokerRecoveryRow>(
            "SELECT * FROM company_vcs_broker_list_recoverable_publications($1)",
        )
        .bind(i32::from(limit) + 1)
        .fetch_all(&mut *self.connection)
        .await
        .map_err(|error| format!("VCS broker recovery enumeration failed: {error}"))?;
        if rows.len() > usize::from(limit) {
            return Err("VCS broker recovery backlog exceeds the bounded startup pass".to_string());
        }
        rows.into_iter().map(TryInto::try_into).collect()
    }

    pub async fn reconcile_all(
        &mut self,
        vault: &VcsBrokerVault,
        limit: u16,
    ) -> Result<VcsBrokerRecoveryReport, String> {
        let publications = self.load_batch(limit).await?;
        let mut report = VcsBrokerRecoveryReport::default();
        for publication in publications {
            let requires_published_transition =
                match (publication.state(), publication.last_error_class()) {
                    ("prepared" | "reconciliation_required", _) => Some(true),
                    ("published", _) => Some(false),
                    ("commit_outcome_unverified", Some("published_commit_outcome_unverified")) => {
                        Some(true)
                    }
                    ("commit_outcome_unverified", Some("completed_commit_outcome_unverified")) => {
                        Some(false)
                    }
                    _ => None,
                };
            let recovered = requires_published_transition
                .ok_or_else(|| "VCS broker startup recovery state is not provable".to_string())
                .and_then(|_| {
                    if publication.predecessor_identity().is_none() {
                        recover_initial_broker_publication(vault, &publication).and_then(
                            |receipt| {
                                if receipt.content_digest() != publication.content_digest()
                                    || receipt.vcs_commit_id() != publication.vcs_commit_id()
                                    || receipt.vcs_change_id() != publication.vcs_change_id()
                                {
                                    return Err("VCS broker recovered initial proof is ambiguous"
                                        .to_string());
                                }
                                Ok(())
                            },
                        )
                    } else {
                        recover_successor_broker_publication(vault, &publication).and_then(
                            |receipt| {
                                if receipt.content_digest() != publication.content_digest()
                                    || receipt.vcs_commit_id() != publication.vcs_commit_id()
                                    || receipt.vcs_change_id() != publication.vcs_change_id()
                                    || receipt.published_inode() != publication.successor_inode
                                    || Some(receipt.retired_inode())
                                        != publication
                                            .predecessor_identity()
                                            .map(|(_, inode)| inode)
                                {
                                    return Err(
                                        "VCS broker recovered successor proof is ambiguous"
                                            .to_string(),
                                    );
                                }
                                Ok(())
                            },
                        )
                    }
                });
            if recovered.is_err() {
                if publication.state() != "reconciliation_required" {
                    self.mark_reconciliation(&publication, "startup_filesystem_state_ambiguous")
                        .await?;
                }
                report.reconciliation_required = report
                    .reconciliation_required
                    .checked_add(1)
                    .ok_or_else(|| "VCS broker recovery counter overflowed".to_string())?;
                continue;
            }
            if requires_published_transition.unwrap_or(false) {
                self.record_published(&publication).await?;
            }
            self.complete(&publication).await?;
            report.recovered = report
                .recovered
                .checked_add(1)
                .ok_or_else(|| "VCS broker recovery counter overflowed".to_string())?;
        }
        self.cleanup_terminal_and_orphan_stages(vault).await?;
        Ok(report)
    }

    async fn cleanup_terminal_and_orphan_stages(
        &mut self,
        vault: &VcsBrokerVault,
    ) -> Result<(), String> {
        let mut stages = std::fs::read_dir(vault.staging_root())
            .map_err(|error| format!("VCS broker recovery staging scan failed: {error}"))?
            .map(|entry| {
                entry.map_err(|error| format!("VCS broker recovery stage failed: {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        stages.sort_by_key(std::fs::DirEntry::file_name);
        if stages.len() > VCS_BROKER_MAX_STAGING_ENTRIES {
            return Err("VCS broker recovery staging quota is already exceeded".to_string());
        }
        for entry in stages {
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|error| format!("VCS broker recovery stage metadata failed: {error}"))?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err("VCS broker recovery found a non-directory stage".to_string());
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "VCS broker recovery stage name is not UTF-8".to_string())?;
            let request_id = name
                .strip_prefix("stage-")
                .ok_or_else(|| "VCS broker recovery stage name is invalid".to_string())?
                .parse::<Uuid>()
                .map_err(|_| "VCS broker recovery stage request ID is invalid".to_string())?;
            let state = sqlx::query_scalar::<_, String>(
                "SELECT company_vcs_broker_stage_cleanup_state($1)",
            )
            .bind(request_id)
            .fetch_one(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery stage lookup failed: {error}"))?;
            match state.as_str() {
                "orphan" | "completed" => vault.remove_stage_path(&entry.path())?,
                "prepared"
                | "published"
                | "reconciliation_required"
                | "commit_outcome_unverified" => {}
                "ambiguous" => {
                    return Err(
                        "VCS broker recovery stage request identity is ambiguous".to_string()
                    );
                }
                _ => return Err("VCS broker recovery stage state is invalid".to_string()),
            }
        }
        Ok(())
    }

    async fn record_published(
        &mut self,
        publication: &VcsBrokerRecoverablePublication,
    ) -> Result<(), String> {
        let (successor_device, successor_inode) = recovery_sql_identity(publication)?;
        sqlx::query("SELECT company_vcs_broker_recovery_record_published($1,$2,$3,$4,$5)")
            .bind(publication.company_id)
            .bind(publication.request_id)
            .bind(&publication.content_digest)
            .bind(successor_device)
            .bind(successor_inode)
            .execute(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery published transition failed: {error}"))?;
        Ok(())
    }

    async fn complete(
        &mut self,
        publication: &VcsBrokerRecoverablePublication,
    ) -> Result<(), String> {
        let (successor_device, successor_inode) = recovery_sql_identity(publication)?;
        sqlx::query("SELECT company_vcs_broker_recovery_complete($1,$2,$3,$4,$5)")
            .bind(publication.company_id)
            .bind(publication.request_id)
            .bind(&publication.content_digest)
            .bind(successor_device)
            .bind(successor_inode)
            .execute(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery completion failed: {error}"))?;
        Ok(())
    }

    async fn mark_reconciliation(
        &mut self,
        publication: &VcsBrokerRecoverablePublication,
        error_class: &str,
    ) -> Result<(), String> {
        let (successor_device, successor_inode) = recovery_sql_identity(publication)?;
        sqlx::query("SELECT company_vcs_broker_recovery_mark_reconciliation($1,$2,$3,$4,$5,$6)")
            .bind(publication.company_id)
            .bind(publication.request_id)
            .bind(&publication.content_digest)
            .bind(successor_device)
            .bind(successor_inode)
            .bind(error_class)
            .execute(&mut *self.connection)
            .await
            .map_err(|error| format!("VCS broker recovery evidence failed: {error}"))?;
        Ok(())
    }
}

pub(super) fn recovery_sql_identity(
    publication: &VcsBrokerRecoverablePublication,
) -> Result<(i64, i64), String> {
    Ok((
        i64::try_from(publication.successor_device)
            .map_err(|_| "VCS broker recovery successor device exceeds SQL range".to_string())?,
        i64::try_from(publication.successor_inode)
            .map_err(|_| "VCS broker recovery successor inode exceeds SQL range".to_string())?,
    ))
}

pub(super) fn reconstruct_broker_recovery_workspace(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<VcsBrokerPrivateWorkspace, String> {
    let stage_root = vault
        .staging
        .join(format!("stage-{}", publication.request_id));
    let metadata_root = stage_root.join("metadata");
    let worktree_root = stage_root.join("worktree");
    for (path, label) in [
        (&stage_root, "recovery staging entry"),
        (&metadata_root, "recovery staging metadata"),
        (&worktree_root, "recovery staging worktree"),
    ] {
        validate_private_broker_directory(path, vault.broker_uid, vault.broker_gid, label)?;
    }
    let mut repository_hasher = Sha256::new();
    repository_hasher.update(publication.company_id.as_bytes());
    repository_hasher.update(publication.repository_id.as_bytes());
    repository_hasher.update(publication.repository_generation.to_be_bytes());
    repository_hasher.update(match publication.backend {
        VcsBackendKind::Git => b"git".as_slice(),
        VcsBackendKind::Jujutsu => b"jujutsu".as_slice(),
    });
    Ok(VcsBrokerPrivateWorkspace {
        request_id: publication.request_id,
        backend: publication.backend,
        repository_root: vault
            .repositories
            .join(format!("repository-{:x}", repository_hasher.finalize())),
        stage_root,
        metadata_root,
        worktree_root,
        published_root: vault.published.join(&publication.workspace_slug),
    })
}

pub(super) fn recover_initial_broker_publication(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<VcsBrokerInitialPublicationReceipt, String> {
    let workspace = reconstruct_broker_recovery_workspace(vault, publication)?;
    let prepared_root = vault
        .published
        .join(format!(".publish-{}", publication.request_id));
    let published_exists = std::fs::symlink_metadata(&workspace.published_root).is_ok();
    let prepared_exists = std::fs::symlink_metadata(&prepared_root).is_ok();
    if published_exists {
        if prepared_exists {
            return Err("VCS broker initial recovery has two successor candidates".to_string());
        }
        verify_published_broker_recovery(vault, publication)?;
        return Ok(VcsBrokerInitialPublicationReceipt {
            published_root: workspace.published_root,
            content_digest: publication.content_digest.clone(),
            vcs_commit_id: publication.vcs_commit_id.clone(),
            vcs_change_id: publication.vcs_change_id.clone(),
        });
    }
    if !prepared_exists {
        return Err("VCS broker initial recovery successor is unavailable".to_string());
    }
    validate_private_broker_directory(
        &prepared_root,
        vault.broker_uid,
        vault.broker_gid,
        "recovery prepared publication",
    )?;
    let prepared_metadata = std::fs::symlink_metadata(&prepared_root)
        .map_err(|error| format!("VCS broker recovery successor metadata failed: {error}"))?;
    if prepared_metadata.dev() != publication.successor_device
        || prepared_metadata.ino() != publication.successor_inode
        || digest_broker_content_root(&prepared_root)? != publication.content_digest
    {
        return Err("VCS broker initial recovery successor proof is ambiguous".to_string());
    }
    let publication_directory = open_broker_directory(&vault.published, "publication parent")?;
    let published_name = direct_child_c_string(
        &workspace.published_root,
        &vault.published,
        "published workspace",
    )?;
    let prepared_name =
        direct_child_c_string(&prepared_root, &vault.published, "prepared publication")?;
    vault.promote_prepared_initial(
        &workspace,
        VcsBrokerPreparedInitial {
            publication_directory,
            prepared_root,
            published_name,
            prepared_name,
            successor_device: publication.successor_device,
            successor_inode: publication.successor_inode,
            content_digest: publication.content_digest.clone(),
            snapshot: VcsBrokerVerifiedSnapshot {
                backend: publication.backend,
                commit_id: publication.vcs_commit_id.clone(),
                change_id: publication.vcs_change_id.clone(),
            },
        },
    )
}

pub(super) fn recover_successor_broker_publication(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<VcsBrokerPublicationReceipt, String> {
    let workspace = reconstruct_broker_recovery_workspace(vault, publication)?;
    let intent = read_broker_publication_intent(&workspace)?;
    let predecessor_identity = publication
        .predecessor_identity
        .ok_or_else(|| "VCS broker successor recovery predecessor is unavailable".to_string())?;
    if intent.version != 1
        || intent.request_id != publication.request_id
        || (intent.predecessor_device, intent.predecessor_inode) != predecessor_identity
        || intent.successor_device != publication.successor_device
        || intent.successor_inode != publication.successor_inode
        || intent.content_digest != publication.content_digest
        || intent.backend != publication.backend
        || intent.vcs_commit_id != publication.vcs_commit_id
        || intent.vcs_change_id != publication.vcs_change_id
    {
        return Err("VCS broker successor recovery intent does not match ledger proof".to_string());
    }
    vault.reconcile_successor_publication(&workspace)
}

pub(super) fn verify_published_broker_recovery(
    vault: &VcsBrokerVault,
    publication: &VcsBrokerRecoverablePublication,
) -> Result<(), String> {
    let published_root = vault.published.join(&publication.workspace_slug);
    validate_private_broker_directory(
        &published_root,
        vault.broker_uid,
        vault.broker_gid,
        "recovery published workspace",
    )?;
    let metadata = std::fs::symlink_metadata(&published_root)
        .map_err(|error| format!("VCS broker recovery publication metadata failed: {error}"))?;
    if metadata.dev() != publication.successor_device
        || metadata.ino() != publication.successor_inode
        || digest_broker_content_root(&published_root)? != publication.content_digest
    {
        return Err("VCS broker recovered publication proof is ambiguous".to_string());
    }
    Ok(())
}

pub(super) async fn begin_broker_publication_ledger(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    successor_device: u64,
    successor_inode: u64,
    predecessor: Option<(u64, u64)>,
) -> Result<(), String> {
    begin_broker_publication_ledger_inner(
        pool,
        envelope,
        snapshot,
        content_digest,
        successor_device,
        successor_inode,
        predecessor,
        VcsBrokerLedgerFault::None,
    )
    .await
}

#[cfg(test)]
pub(super) async fn begin_broker_publication_ledger_with_fault(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    successor_device: u64,
    successor_inode: u64,
    predecessor: Option<(u64, u64)>,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    begin_broker_publication_ledger_inner(
        pool,
        envelope,
        snapshot,
        content_digest,
        successor_device,
        successor_inode,
        predecessor,
        fault,
    )
    .await
}

pub(super) async fn begin_broker_publication_ledger_inner(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    successor_device: u64,
    successor_inode: u64,
    predecessor: Option<(u64, u64)>,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    #[cfg(not(test))]
    let _ = fault;
    if envelope.authorization.request_id() != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    if snapshot.backend != authorization.backend {
        return Err("VCS broker publication snapshot backend does not match request".to_string());
    }
    if content_digest.len() != 64
        || !content_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || successor_inode == 0
        || predecessor.is_some_and(|(_, inode)| inode == 0)
    {
        return Err("VCS broker publication ledger evidence is invalid".to_string());
    }
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let successor_device = i64::try_from(successor_device)
        .map_err(|_| "VCS broker successor device exceeds the database range".to_string())?;
    let successor_inode = i64::try_from(successor_inode)
        .map_err(|_| "VCS broker successor inode exceeds the database range".to_string())?;
    let (predecessor_device, predecessor_inode) = match predecessor {
        Some((device, inode)) => (
            Some(i64::try_from(device).map_err(|_| {
                "VCS broker predecessor device exceeds the database range".to_string()
            })?),
            Some(i64::try_from(inode).map_err(|_| {
                "VCS broker predecessor inode exceeds the database range".to_string()
            })?),
        ),
        None => (None, None),
    };
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker publication transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_prepare_publication(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace.slug())
    .bind(content_digest)
    .bind(&snapshot.commit_id)
    .bind(snapshot.change_id.as_deref())
    .bind(successor_device)
    .bind(successor_inode)
    .bind(predecessor_device)
    .bind(predecessor_inode)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker publication prepare failed: {error}"))?;
    #[cfg(test)]
    let injected_commit_failure = fault == VcsBrokerLedgerFault::CommitFailureBeforeDurability;
    #[cfg(not(test))]
    let injected_commit_failure = false;
    let commit_result = if injected_commit_failure {
        transaction.rollback().await
    } else {
        transaction.commit().await
    };
    #[cfg(test)]
    let injected_lost_result = fault == VcsBrokerLedgerFault::LostSuccessfulCommit;
    #[cfg(not(test))]
    let injected_lost_result = false;
    if commit_result.is_ok() && !injected_lost_result && !injected_commit_failure {
        return Ok(());
    }
    let verified = verify_prepared_broker_publication(
        pool,
        envelope,
        snapshot,
        content_digest,
        repository_generation,
        workspace_generation,
        backend,
        workspace.slug(),
        successor_device,
        successor_inode,
        predecessor_device,
        predecessor_inode,
    )
    .await?;
    if verified {
        Ok(())
    } else {
        Err(match commit_result {
            Ok(()) => "VCS broker publication prepare result was lost and exact durability could not be verified".to_string(),
            Err(error) => format!(
                "VCS broker publication prepare commit was ambiguous and exact durability could not be verified: {error}"
            ),
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn verify_prepared_broker_publication(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    snapshot: &VcsBrokerVerifiedSnapshot,
    content_digest: &str,
    repository_generation: i64,
    workspace_generation: i64,
    backend: &str,
    workspace_slug: &str,
    successor_device: i64,
    successor_inode: i64,
    predecessor_device: Option<i64>,
    predecessor_inode: Option<i64>,
) -> Result<bool, String> {
    let authorization = envelope.request.authorization();
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker publication verification failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let verified = sqlx::query_scalar::<_, bool>(
        r#"SELECT company_vcs_broker_verify_prepared_publication(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace_slug)
    .bind(content_digest)
    .bind(&snapshot.commit_id)
    .bind(snapshot.change_id.as_deref())
    .bind(successor_device)
    .bind(successor_inode)
    .bind(predecessor_device)
    .bind(predecessor_inode)
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker publication verification failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker publication verification commit was ambiguous: {error}")
    })?;
    Ok(verified)
}

#[derive(Clone, Copy)]
pub(super) enum VcsBrokerPublicationTransition {
    Published,
    Completed,
}

pub(super) async fn record_broker_publication_published(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Published,
        VcsBrokerLedgerFault::None,
    )
    .await
}

#[cfg(test)]
pub(super) async fn record_broker_publication_published_with_fault(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Published,
        fault,
    )
    .await
}

pub(super) async fn complete_broker_publication_ledger(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Completed,
        VcsBrokerLedgerFault::None,
    )
    .await
}

#[cfg(test)]
pub(super) async fn complete_broker_publication_ledger_with_fault(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    transition_broker_publication_ledger(
        pool,
        envelope,
        VcsBrokerPublicationTransition::Completed,
        fault,
    )
    .await
}

pub(super) async fn mark_broker_publication_reconciliation(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    error_class: &str,
) -> Result<(), String> {
    if error_class.is_empty()
        || error_class.len() > 128
        || !error_class
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err("VCS broker reconciliation error class is invalid".to_string());
    }
    if envelope.authorization.request_id() != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker reconciliation transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_mark_publication_reconciliation(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace.slug())
    .bind(error_class)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker reconciliation evidence failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker reconciliation evidence commit was ambiguous: {error}")
    })
}

pub(super) async fn transition_broker_publication_ledger(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    transition: VcsBrokerPublicationTransition,
    fault: VcsBrokerLedgerFault,
) -> Result<(), String> {
    #[cfg(not(test))]
    let _ = fault;
    if envelope.authorization.request_id() != envelope.request.request_id {
        return Err("VCS broker authorization does not match the request".to_string());
    }
    let authorization = envelope.request.authorization();
    let repository = crate::company_os::vcs_backend::RepositoryIdentity::new(
        authorization.company_id,
        authorization.repository_id,
    );
    let workspace = crate::company_os::vcs_backend::WorkspaceIdentity::new(
        repository,
        authorization.task_id,
        authorization.run_id,
        &authorization.agent_id,
        authorization.workspace_generation,
    )?;
    let repository_generation = i64::try_from(authorization.repository_generation)
        .map_err(|_| "VCS broker repository generation exceeds the database range".to_string())?;
    let workspace_generation = i64::try_from(authorization.workspace_generation)
        .map_err(|_| "VCS broker workspace generation exceeds the database range".to_string())?;
    let backend = match authorization.backend {
        VcsBackendKind::Git => "git",
        VcsBackendKind::Jujutsu => "jujutsu",
    };
    let (query, label) = match transition {
        VcsBrokerPublicationTransition::Published => (
            r#"SELECT company_vcs_broker_record_publication_published(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
            "published",
        ),
        VcsBrokerPublicationTransition::Completed => (
            r#"SELECT company_vcs_broker_complete_publication(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
            "completed",
        ),
    };
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker publication {label} transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(query)
        .bind(authorization.capability_hash.as_str())
        .bind(authorization.company_id)
        .bind(envelope.request.request_id)
        .bind(authorization.repository_id)
        .bind(repository_generation)
        .bind(authorization.task_id)
        .bind(authorization.run_id)
        .bind(&authorization.agent_id)
        .bind(workspace_generation)
        .bind(backend)
        .bind(workspace.slug())
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker publication {label} transition failed: {error}"))?;
    #[cfg(test)]
    let injected_commit_failure = fault == VcsBrokerLedgerFault::CommitFailureBeforeDurability;
    #[cfg(not(test))]
    let injected_commit_failure = false;
    let commit_result = if injected_commit_failure {
        transaction.rollback().await
    } else {
        transaction.commit().await
    };
    #[cfg(test)]
    let injected_lost_result = fault == VcsBrokerLedgerFault::LostSuccessfulCommit;
    #[cfg(not(test))]
    let injected_lost_result = false;
    if commit_result.is_ok() && !injected_lost_result && !injected_commit_failure {
        return Ok(());
    }
    let verified = verify_broker_publication_state(
        pool,
        envelope,
        repository_generation,
        workspace_generation,
        backend,
        workspace.slug(),
        label,
    )
    .await?;
    if verified {
        Ok(())
    } else {
        mark_broker_publication_commit_unverified(
            pool,
            envelope,
            repository_generation,
            workspace_generation,
            backend,
            workspace.slug(),
            label,
        )
        .await?;
        Err(match commit_result {
            Ok(()) => format!(
                "VCS broker publication {label} result was lost and exact durability could not be verified"
            ),
            Err(error) => format!(
                "VCS broker publication {label} commit was ambiguous and exact durability could not be verified: {error}"
            ),
        })
    }
}

pub(super) async fn mark_broker_publication_commit_unverified(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    repository_generation: i64,
    workspace_generation: i64,
    backend: &str,
    workspace_slug: &str,
    transition: &str,
) -> Result<(), String> {
    let authorization = envelope.request.authorization();
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker commit reconciliation failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    sqlx::query(
        r#"SELECT company_vcs_broker_mark_publication_commit_unverified(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace_slug)
    .bind(transition)
    .execute(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker commit reconciliation evidence failed: {error}"))?;
    transaction.commit().await.map_err(|error| {
        format!("VCS broker commit reconciliation evidence was ambiguous: {error}")
    })
}

pub(super) async fn verify_broker_publication_state(
    pool: &sqlx::PgPool,
    envelope: &AuthorizedVcsBrokerEnvelope,
    repository_generation: i64,
    workspace_generation: i64,
    backend: &str,
    workspace_slug: &str,
    expected_state: &str,
) -> Result<bool, String> {
    let authorization = envelope.request.authorization();
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| format!("VCS broker state verification failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *transaction)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let verified = sqlx::query_scalar::<_, bool>(
        r#"SELECT company_vcs_broker_verify_publication_state(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(authorization.capability_hash.as_str())
    .bind(authorization.company_id)
    .bind(envelope.request.request_id)
    .bind(authorization.repository_id)
    .bind(repository_generation)
    .bind(authorization.task_id)
    .bind(authorization.run_id)
    .bind(&authorization.agent_id)
    .bind(workspace_generation)
    .bind(backend)
    .bind(workspace_slug)
    .bind(expected_state)
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| format!("VCS broker state verification failed: {error}"))?;
    transaction
        .commit()
        .await
        .map_err(|error| format!("VCS broker state verification commit was ambiguous: {error}"))?;
    Ok(verified)
}
