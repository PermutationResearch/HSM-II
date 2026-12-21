//! Broker-backed workspace leases for delegated execution.
//!
//! Ordinary subagents use the same digest-verified copy-on-write clone ledger
//! as run-fork branches. The canonical worker admission binds the child run
//! first; this module then derives one deterministic workspace from that bound
//! spawn and returns its verified canonical root. No caller supplies a path.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, PgPool};
use std::path::PathBuf;
use uuid::Uuid;

use super::subagent_delegation::SubagentExecutionDispatch;
use super::vcs_backend::VcsBackendKind;
use super::vcs_broker::{
    deprovision_governed_workspace_clone, provision_governed_workspace_clone,
    reconcile_governed_workspace_clone_at_parent_digest, VcsBrokerCloneRequest, VcsBrokerVault,
};

/// Create/recover the durable, empty writable workspace owned by one bot. Its
/// name is derived only from the admitted tenant/bot identity. The lease table
/// permits one live run lease per bot, so sequential runs reuse this root while
/// separate bots never share it.
pub(crate) async fn ensure_worker_workspace(
    owner: &super::worker_environment_lease::LeaseOwner,
) -> Result<PathBuf, String> {
    if owner.company_id.is_nil()
        || owner.company_agent_id.is_nil()
        || owner.task_id.is_nil()
        || owner.run_id.is_nil()
        || owner.dispatch_generation.is_nil()
    {
        return Err("worker workspace requires a complete admitted run identity".to_owned());
    }
    let workspace_id = worker_workspace_id(owner);
    let home = crate::harness::appliance_home();
    let root = crate::harness::ensure_thread_workspace_on_disk(&home, &workspace_id)
        .await
        .map_err(|error| format!("durable worker workspace provisioning failed: {error}"))?;
    let canonical_home = tokio::fs::canonicalize(&home)
        .await
        .map_err(|error| format!("worker workspace home is unavailable: {error}"))?;
    let canonical_root = tokio::fs::canonicalize(&root)
        .await
        .map_err(|error| format!("worker workspace root is unavailable: {error}"))?;
    let workspaces_root = canonical_home.join("workspaces");
    let canonical_workspaces = tokio::fs::canonicalize(&workspaces_root)
        .await
        .map_err(|error| format!("worker workspace parent is unavailable: {error}"))?;
    if canonical_workspaces.parent() != Some(canonical_home.as_path())
        || canonical_root.parent() != Some(canonical_workspaces.as_path())
    {
        return Err("worker workspace root escaped the managed workspaces directory".to_owned());
    }
    Ok(canonical_root)
}

fn worker_workspace_id(owner: &super::worker_environment_lease::LeaseOwner) -> String {
    format!(
        "worker-{}-{}",
        owner.company_id.simple(),
        owner.company_agent_id.simple()
    )
}

#[derive(Clone)]
pub(crate) struct WorkspaceLease {
    pub(crate) workspace_slug: String,
    pub(crate) canonical_root: PathBuf,
    pub(crate) base_content_digest: String,
    pub(crate) isolation_receipt_digest: String,
    pub(crate) generation: u64,
    pub(crate) reused: bool,
    clone_request: VcsBrokerCloneRequest,
}

#[derive(Debug, sqlx::FromRow)]
struct ParentWorkspace {
    repository_id: Uuid,
    repository_generation: i64,
    workspace_generation: i64,
    workspace_slug: String,
    backend: String,
    /// Immutable publication digest. A live parent clone deliberately has no
    /// fixed digest because nested children fork its current working state.
    content_digest: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExistingClone {
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    generation: i64,
    backend: String,
    parent_workspace_slug: String,
    clone_backend: String,
    content_digest: String,
    state: String,
}

fn subagent_workspace_slug(spawn_id: Uuid) -> String {
    format!("workspace-{}", spawn_id.simple())
}

fn valid_agent_id(actor: &str) -> bool {
    actor == actor.trim()
        && !actor.is_empty()
        && actor.len() <= 128
        && !actor.starts_with('-')
        && !actor.chars().any(char::is_control)
}

#[cfg(unix)]
fn broker_vault_from_environment() -> Result<VcsBrokerVault, String> {
    use std::os::unix::fs::MetadataExt;

    let published_root = std::env::var("HSM_CODING_WORKER_PUBLICATION_ROOT")
        .map(PathBuf::from)
        .map_err(|_| {
            "HSM_CODING_WORKER_PUBLICATION_ROOT is required for subagent isolation".to_owned()
        })?;
    if !published_root.is_absolute() {
        return Err("subagent workspace publication root must be absolute".to_owned());
    }
    let published_root = published_root
        .canonicalize()
        .map_err(|error| format!("subagent workspace publication root is unavailable: {error}"))?;
    let vault_root = published_root
        .parent()
        .ok_or("subagent workspace publication root has no broker vault parent")?;
    let metadata = std::fs::metadata(vault_root)
        .map_err(|error| format!("subagent workspace broker vault is unavailable: {error}"))?;
    VcsBrokerVault::open(vault_root, metadata.uid(), metadata.gid())
}

#[cfg(not(unix))]
fn broker_vault_from_environment() -> Result<VcsBrokerVault, String> {
    Err("subagent workspace provisioning requires a Unix VCS broker vault".to_owned())
}

async fn load_existing_clone(
    pool: &PgPool,
    company_id: Uuid,
    workspace_slug: &str,
) -> Result<Option<ExistingClone>, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent workspace lookup transaction failed: {error}"))?;
    let clone = sqlx::query_as::<_, ExistingClone>(
        r#"SELECT repository_id,repository_generation,task_id,run_id,agent_id,
                  generation,backend,parent_workspace_slug,
                  clone_backend,content_digest,state
             FROM company_vcs_broker_workspace_clones
            WHERE company_id=$1 AND clone_workspace_slug=$2"#,
    )
    .bind(company_id)
    .bind(workspace_slug)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("subagent workspace clone lookup failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("subagent workspace lookup commit failed: {error}"))?;
    Ok(clone)
}

async fn load_parent_workspace(
    pool: &PgPool,
    dispatch: &SubagentExecutionDispatch,
) -> Result<ParentWorkspace, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, dispatch.company_id)
        .await
        .map_err(|error| format!("subagent parent workspace transaction failed: {error}"))?;

    let nested_parent: Option<ParentWorkspace> = sqlx::query_as(
        r#"SELECT clone.repository_id,
                  clone.repository_generation,
                  clone.generation AS workspace_generation,
                  clone.clone_workspace_slug AS workspace_slug,
                  clone.backend,
                  NULL::text AS content_digest
             FROM company_vcs_broker_workspace_clones clone
             JOIN company_os_subagent_spawns parent_spawn
               ON parent_spawn.company_id=clone.company_id
              AND parent_spawn.child_task_id=clone.task_id
              AND parent_spawn.child_run_id=clone.run_id
              AND clone.clone_workspace_slug =
                  'workspace-' || replace(parent_spawn.id::text, '-', '')
            WHERE clone.company_id=$1
              AND parent_spawn.child_task_id=(SELECT parent_task_id
                                                FROM company_os_subagent_spawns
                                               WHERE company_id=$1 AND id=$2)
              AND clone.run_id=$3
              AND clone.state='created'
            ORDER BY clone.created_at DESC,clone.clone_workspace_slug DESC
            LIMIT 1"#,
    )
    .bind(dispatch.company_id)
    .bind(dispatch.spawn_id)
    .bind(dispatch.parent_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("nested subagent parent clone lookup failed: {error}"))?;

    let parent_is_subagent: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_os_subagent_spawns
          WHERE company_id=$1 AND child_run_id=$2)",
    )
    .bind(dispatch.company_id)
    .bind(dispatch.parent_run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent parent lineage lookup failed: {error}"))?;

    let parent = match nested_parent {
        Some(parent) => parent,
        None if parent_is_subagent => {
            return Err("nested delegation requires the live governed parent clone".to_owned());
        }
        None => sqlx::query_as::<_, ParentWorkspace>(
            r#"SELECT publication.repository_id,
                      publication.repository_generation,
                      publication.workspace_generation,
                      publication.workspace_slug,
                      publication.backend,
                      publication.content_digest
                 FROM company_vcs_broker_publications publication
                WHERE publication.company_id=$1
                  AND publication.task_id=(SELECT parent_task_id
                                             FROM company_os_subagent_spawns
                                            WHERE company_id=$1 AND id=$2)
                  AND publication.run_id=$3
                  AND publication.state='completed'
                ORDER BY publication.completed_at DESC,publication.request_id DESC
                LIMIT 1"#,
        )
        .bind(dispatch.company_id)
        .bind(dispatch.spawn_id)
        .bind(dispatch.parent_run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("subagent parent publication lookup failed: {error}"))?
        .ok_or("subagent execution requires a managed parent workspace")?,
    };
    tx.commit()
        .await
        .map_err(|error| format!("subagent parent workspace commit failed: {error}"))?;
    Ok(parent)
}

#[allow(clippy::too_many_arguments)]
async fn issue_subagent_clone_capability(
    pool: &PgPool,
    dispatch: &SubagentExecutionDispatch,
    admitted_run_id: Uuid,
    admitted_dispatch_generation: Uuid,
    parent: &ParentWorkspace,
    workspace_slug: &str,
) -> Result<String, String> {
    let capability_hash = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "company_os.subagent.workspace_capability.v1|{}|{}|{}|{}|{}|{}",
                dispatch.company_id,
                dispatch.spawn_id,
                parent.repository_id,
                admitted_run_id,
                workspace_slug,
                Uuid::new_v4()
            )
            .as_bytes(),
        )
    );
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, dispatch.company_id)
        .await
        .map_err(|error| format!("subagent workspace capability transaction failed: {error}"))?;
    let capability: String = sqlx::query_scalar(
        r#"SELECT company_vcs_workspace_issue_bound_subagent_capability(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,
               clock_timestamp() + interval '1 hour')"#,
    )
    .bind(&capability_hash)
    .bind(dispatch.company_id)
    .bind(dispatch.spawn_id)
    .bind(admitted_run_id)
    .bind(admitted_dispatch_generation)
    .bind(&dispatch.actor)
    .bind(parent.repository_id)
    .bind(parent.repository_generation)
    .bind(dispatch.child_task_id)
    .bind(parent.workspace_generation)
    .bind(&parent.backend)
    .bind(&parent.workspace_slug)
    .bind(workspace_slug)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent workspace capability issuance failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("subagent workspace capability commit failed: {error}"))?;
    Ok(capability)
}

fn clone_request(
    dispatch: &SubagentExecutionDispatch,
    admitted_run_id: Uuid,
    capability_hash: String,
    parent: &ParentWorkspace,
    workspace_slug: &str,
) -> Result<VcsBrokerCloneRequest, String> {
    let backend = match parent.backend.as_str() {
        "git" => VcsBackendKind::Git,
        "jujutsu" => VcsBackendKind::Jujutsu,
        _ => return Err("parent VCS publication backend is unsupported".to_owned()),
    };
    Ok(VcsBrokerCloneRequest {
        capability_hash,
        company_id: dispatch.company_id,
        repository_id: parent.repository_id,
        repository_generation: u64::try_from(parent.repository_generation)
            .map_err(|_| "parent VCS repository generation is invalid".to_owned())?,
        task_id: dispatch.child_task_id,
        run_id: admitted_run_id,
        agent_id: dispatch.actor.clone(),
        generation: u64::try_from(parent.workspace_generation)
            .map_err(|_| "parent VCS workspace generation is invalid".to_owned())?,
        backend,
        parent_slug: parent.workspace_slug.clone(),
        clone_slug: workspace_slug.to_owned(),
        force_fallback: false,
    })
}

fn isolation_receipt_digest(
    dispatch: &SubagentExecutionDispatch,
    run_id: Uuid,
    generation: u64,
    parent_slug: &str,
    workspace_slug: &str,
    content_digest: &str,
    clone_backend: &str,
) -> String {
    let receipt = json!({
        "schema": "hsm.company_os.subagent_workspace_isolation.v1",
        "company_id": dispatch.company_id,
        "spawn_id": dispatch.spawn_id,
        "child_task_id": dispatch.child_task_id,
        "run_id": run_id,
        "dispatch_generation": dispatch.dispatch_generation,
        "workspace_generation": generation,
        "parent_workspace_slug": parent_slug,
        "workspace_slug": workspace_slug,
        "base_content_digest": format!("sha256:{content_digest}"),
        "clone_backend": clone_backend,
    });
    format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&receipt).expect("static isolation receipt serializes"))
    )
}

#[allow(clippy::too_many_arguments)]
async fn record_isolation_receipt(
    pool: &PgPool,
    dispatch: &SubagentExecutionDispatch,
    run_id: Uuid,
    generation: u64,
    parent_slug: &str,
    workspace_slug: &str,
    content_digest: &str,
    clone_backend: &str,
    receipt_digest: &str,
    reused: bool,
) -> Result<(), String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, dispatch.company_id)
        .await
        .map_err(|error| format!("subagent isolation receipt transaction failed: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(receipt_digest)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("subagent isolation receipt lock failed: {error}"))?;
    let exists: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
              SELECT 1 FROM governance_events
               WHERE company_id=$1 AND action='subagent_workspace_isolated'
                 AND subject_type='subagent_spawn' AND subject_id=$2
                 AND payload->>'receipt_digest'=$3)"#,
    )
    .bind(dispatch.company_id)
    .bind(dispatch.spawn_id.to_string())
    .bind(receipt_digest)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("subagent isolation receipt lookup failed: {error}"))?;
    if !exists {
        let payload: Value = json!({
            "schema": "hsm.company_os.subagent_workspace_isolation.v1",
            "spawn_id": dispatch.spawn_id,
            "child_task_id": dispatch.child_task_id,
            "run_id": run_id,
            "dispatch_generation": dispatch.dispatch_generation,
            "workspace_generation": generation,
            "parent_workspace_slug": parent_slug,
            "workspace_slug": workspace_slug,
            "base_content_digest": format!("sha256:{content_digest}"),
            "clone_backend": clone_backend,
            "receipt_digest": receipt_digest,
            "reused": reused,
        });
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'subagent_workspace_isolated','subagent_spawn',$3,$4,'info','system')"#,
        )
        .bind(dispatch.company_id)
        .bind(&dispatch.actor)
        .bind(dispatch.spawn_id.to_string())
        .bind(SqlxJson(payload))
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("subagent isolation receipt insert failed: {error}"))?;
    }
    tx.commit()
        .await
        .map_err(|error| format!("subagent isolation receipt commit failed: {error}"))
}

/// Provision or recover the exact isolated workspace for one canonically
/// admitted subagent. The returned root has been checked against both the
/// clone ledger and the filesystem identity/digest proof.
pub(crate) async fn ensure_subagent_workspace(
    pool: &PgPool,
    dispatch: &SubagentExecutionDispatch,
    admitted_run_id: Uuid,
    admitted_dispatch_generation: Uuid,
) -> Result<WorkspaceLease, String> {
    if admitted_run_id.is_nil()
        || admitted_dispatch_generation.is_nil()
        || admitted_run_id != dispatch.run_id
        || admitted_dispatch_generation != dispatch.dispatch_generation
        || !valid_agent_id(&dispatch.actor)
    {
        return Err("subagent workspace identity changed during canonical admission".to_owned());
    }
    let workspace_slug = subagent_workspace_slug(dispatch.spawn_id);

    let (existing, reused, clone_request) =
        match load_existing_clone(pool, dispatch.company_id, &workspace_slug).await? {
            Some(existing) => {
                if existing.task_id != dispatch.child_task_id
                    || existing.run_id != admitted_run_id
                    || existing.agent_id != dispatch.actor
                    || existing.state != "created"
                {
                    return Err(
                        "subagent workspace clone is bound to a different execution".to_owned()
                    );
                }
                let parent = load_parent_workspace(pool, dispatch).await?;
                if existing.repository_id != parent.repository_id
                    || existing.repository_generation != parent.repository_generation
                    || existing.generation != parent.workspace_generation
                    || existing.backend != parent.backend
                    || existing.parent_workspace_slug != parent.workspace_slug
                    || parent
                        .content_digest
                        .as_ref()
                        .is_some_and(|digest| existing.content_digest != *digest)
                {
                    return Err("subagent workspace clone changed its parent binding".to_owned());
                }
                let capability_hash = issue_subagent_clone_capability(
                    pool,
                    dispatch,
                    admitted_run_id,
                    admitted_dispatch_generation,
                    &parent,
                    &workspace_slug,
                )
                .await?;
                let clone_request = clone_request(
                    dispatch,
                    admitted_run_id,
                    capability_hash,
                    &parent,
                    &workspace_slug,
                )?;
                (existing, true, clone_request)
            }
            None => {
                let parent = load_parent_workspace(pool, dispatch).await?;
                let repository_generation = u64::try_from(parent.repository_generation)
                    .map_err(|_| "parent VCS repository generation is invalid".to_owned())?;
                let generation = u64::try_from(parent.workspace_generation)
                    .map_err(|_| "parent VCS workspace generation is invalid".to_owned())?;
                let backend = match parent.backend.as_str() {
                    "git" => VcsBackendKind::Git,
                    "jujutsu" => VcsBackendKind::Jujutsu,
                    _ => return Err("parent VCS publication backend is unsupported".to_owned()),
                };
                let expected_content_digest = parent.content_digest.clone();
                let capability_hash = issue_subagent_clone_capability(
                    pool,
                    dispatch,
                    admitted_run_id,
                    admitted_dispatch_generation,
                    &parent,
                    &workspace_slug,
                )
                .await?;
                let request = VcsBrokerCloneRequest {
                    capability_hash,
                    company_id: dispatch.company_id,
                    repository_id: parent.repository_id,
                    repository_generation,
                    task_id: dispatch.child_task_id,
                    run_id: admitted_run_id,
                    agent_id: dispatch.actor.clone(),
                    generation,
                    backend,
                    parent_slug: parent.workspace_slug,
                    clone_slug: workspace_slug.clone(),
                    force_fallback: false,
                };
                let vault = broker_vault_from_environment()?;
                provision_governed_workspace_clone(&vault, pool, &request)
                    .await
                    .map_err(|error| format!("subagent workspace provisioning failed: {error}"))?;
                let clone = load_existing_clone(pool, dispatch.company_id, &workspace_slug)
                    .await?
                    .ok_or("provisioned subagent workspace has no clone ledger evidence")?;
                if expected_content_digest
                    .as_ref()
                    .is_some_and(|digest| clone.content_digest != *digest)
                {
                    return Err(
                        "provisioned subagent workspace changed the parent content digest"
                            .to_owned(),
                    );
                }
                (clone, false, request)
            }
        };

    let canonical_root = super::coding_worker_runtime::resolve_branch_workspace(
        pool,
        dispatch.company_id,
        dispatch.child_task_id,
        admitted_run_id,
        &dispatch.actor,
        &workspace_slug,
    )
    .await
    .map_err(|error| format!("subagent workspace verification failed: {error}"))?;
    let generation = u64::try_from(existing.generation)
        .map_err(|_| "subagent workspace generation is invalid".to_owned())?;
    let receipt_digest = isolation_receipt_digest(
        dispatch,
        admitted_run_id,
        generation,
        &existing.parent_workspace_slug,
        &workspace_slug,
        &existing.content_digest,
        &existing.clone_backend,
    );
    record_isolation_receipt(
        pool,
        dispatch,
        admitted_run_id,
        generation,
        &existing.parent_workspace_slug,
        &workspace_slug,
        &existing.content_digest,
        &existing.clone_backend,
        &receipt_digest,
        reused,
    )
    .await?;
    Ok(WorkspaceLease {
        workspace_slug,
        canonical_root,
        base_content_digest: format!("sha256:{}", existing.content_digest),
        isolation_receipt_digest: receipt_digest,
        generation,
        reused,
        clone_request,
    })
}

/// Settle one delegated workspace without ever applying child changes to its
/// parent. Unchanged clones are torn down. Divergent worker clones remain as
/// explicit reconciliation evidence; divergence from a read-only role is a
/// security event and is likewise preserved for inspection.
pub(crate) async fn finalize_subagent_workspace(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    actor: &str,
    role: super::subagent_delegation::SubagentRole,
    lease: &WorkspaceLease,
) -> Result<&'static str, String> {
    finalize_subagent_workspace_inner(pool, company_id, spawn_id, actor, role, lease, None).await
}

async fn finalize_subagent_workspace_inner(
    pool: &PgPool,
    company_id: Uuid,
    spawn_id: Uuid,
    actor: &str,
    role: super::subagent_delegation::SubagentRole,
    lease: &WorkspaceLease,
    releasing_ttsr_session_id: Option<Uuid>,
) -> Result<&'static str, String> {
    let mut ownership_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("TTSR cleanup ownership lookup failed: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!(
            "company-os:ttsr-workspace:{company_id}:{}",
            lease.workspace_slug
        ))
        .execute(&mut *ownership_tx)
        .await
        .map_err(|error| format!("TTSR cleanup ownership lock failed: {error}"))?;
    let ttsr_workspace_owned: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
              SELECT 1 FROM company_ttsr_sessions
               WHERE company_id=$1 AND workspace_slug=$2
                 AND workspace_release_state='pending'
                 AND ($3::uuid IS NULL OR id<>$3))"#,
    )
    .bind(company_id)
    .bind(&lease.workspace_slug)
    .bind(releasing_ttsr_session_id)
    .fetch_one(&mut *ownership_tx)
    .await
    .map_err(|error| format!("TTSR cleanup ownership check failed: {error}"))?;
    if ttsr_workspace_owned {
        return Err(
            "subagent workspace is owned by a nonterminal governed TTSR session".to_owned(),
        );
    }
    let vault = broker_vault_from_environment()?;
    let expected_parent_digest = lease
        .base_content_digest
        .strip_prefix("sha256:")
        .ok_or("subagent workspace base digest is malformed")?;
    let diff = reconcile_governed_workspace_clone_at_parent_digest(
        &vault,
        pool,
        &lease.clone_request,
        expected_parent_digest,
    )
    .await?;
    let (action, severity, outcome) = if diff.is_unchanged() {
        deprovision_governed_workspace_clone(&vault, pool, &lease.clone_request).await?;
        ("subagent_workspace_torn_down", "info", "torn_down")
    } else if role == super::subagent_delegation::SubagentRole::Worker {
        (
            "subagent_workspace_reconciliation_required",
            "medium",
            "reconciliation_required",
        )
    } else {
        (
            "subagent_read_only_workspace_diverged",
            "critical",
            "reconciliation_required",
        )
    };
    ownership_tx
        .commit()
        .await
        .map_err(|error| format!("TTSR cleanup ownership commit failed: {error}"))?;

    let changed_paths = diff
        .changes()
        .iter()
        .take(200)
        .map(|change| change.path())
        .collect::<Vec<_>>();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("subagent workspace settlement transaction failed: {error}"))?;
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           SELECT $1,$2,$3,'subagent_spawn',$4,$5,$6,'system'
            WHERE NOT EXISTS (
              SELECT 1 FROM governance_events
               WHERE company_id=$1 AND action=$3
                 AND subject_type='subagent_spawn' AND subject_id=$4
                 AND payload->>'isolation_receipt_digest'=$7)"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(spawn_id.to_string())
    .bind(SqlxJson(json!({
        "schema":"hsm.company_os.subagent_workspace_settlement.v1",
        "spawn_id":spawn_id,
        "workspace_slug":lease.workspace_slug,
        "isolation_receipt_digest":lease.isolation_receipt_digest,
        "outcome":outcome,
        "parent_digest":diff.parent_digest(),
        "clone_digest":diff.clone_digest(),
        "changed_paths":changed_paths,
        "changed_path_count":diff.changes().len(),
        "auto_apply":false,
    })))
    .bind(severity)
    .bind(&lease.isolation_receipt_digest)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("subagent workspace settlement receipt failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("subagent workspace settlement commit failed: {error}"))?;
    Ok(outcome)
}

/// Durable TTSR release path. It reconstructs the exact broker clone binding,
/// mints a session-scoped teardown capability only for a terminal, cleaned
/// session, and reuses the normal reconcile/deprovision logic while excluding
/// only that claimed session from the workspace ownership count.
pub(crate) async fn release_ttsr_workspace(
    pool: &PgPool,
    company_id: Uuid,
    session_id: Uuid,
    workspace_slug: &str,
    worker_id: &str,
    claim_token: &str,
    actor: &str,
) -> Result<&'static str, String> {
    let existing = load_existing_clone(pool, company_id, workspace_slug)
        .await?
        .ok_or("TTSR workspace release clone is unavailable")?;
    if existing.state == "torn_down" {
        return Ok("already_torn_down");
    }
    if !matches!(
        existing.state.as_str(),
        "created" | "reconciliation_required"
    ) {
        return Err("TTSR workspace release clone state is invalid".to_owned());
    }
    let backend = match existing.backend.as_str() {
        "git" => VcsBackendKind::Git,
        "jujutsu" => VcsBackendKind::Jujutsu,
        _ => return Err("TTSR workspace release backend is unsupported".to_owned()),
    };
    let repository_generation = u64::try_from(existing.repository_generation)
        .map_err(|_| "TTSR release repository generation is invalid".to_owned())?;
    let generation = u64::try_from(existing.generation)
        .map_err(|_| "TTSR release workspace generation is invalid".to_owned())?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("TTSR release binding transaction failed: {error}"))?;
    let spawn: Option<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id,role FROM company_os_subagent_spawns
            WHERE company_id=$1 AND child_task_id=$2 AND child_run_id=$3"#,
    )
    .bind(company_id)
    .bind(existing.task_id)
    .bind(existing.run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("TTSR release spawn lookup failed: {error}"))?;
    let (spawn_id, role) = spawn.ok_or("TTSR release spawn binding is unavailable")?;
    let role = super::subagent_delegation::SubagentRole::parse(&role)?;
    let isolation_receipt_digest: Option<String> = sqlx::query_scalar(
        r#"SELECT payload->>'receipt_digest' FROM governance_events
            WHERE company_id=$1 AND action='subagent_workspace_isolated'
              AND payload->>'workspace_slug'=$2
            ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(workspace_slug)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("TTSR release isolation receipt lookup failed: {error}"))?;
    let isolation_receipt_digest = isolation_receipt_digest
        .filter(|digest| {
            digest
                .strip_prefix("sha256:")
                .is_some_and(|hex| hex.len() == 64)
        })
        .ok_or("TTSR release isolation receipt is unavailable")?;
    let capability_hash = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "company_os.ttsr.workspace_release.v1|{company_id}|{session_id}|{workspace_slug}|{}",
                Uuid::new_v4()
            )
            .as_bytes()
        )
    );
    let capability_hash: String = sqlx::query_scalar(
        r#"SELECT company_vcs_workspace_issue_ttsr_release_capability(
               $1,$2,$3,$4,$5,clock_timestamp()+interval '60 seconds')"#,
    )
    .bind(&capability_hash)
    .bind(company_id)
    .bind(session_id)
    .bind(worker_id)
    .bind(claim_token)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("TTSR release capability issuance failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("TTSR release binding commit failed: {error}"))?;
    let canonical_root = super::coding_worker_runtime::resolve_branch_workspace(
        pool,
        company_id,
        existing.task_id,
        existing.run_id,
        &existing.agent_id,
        workspace_slug,
    )
    .await?;
    let lease = WorkspaceLease {
        workspace_slug: workspace_slug.to_owned(),
        canonical_root,
        base_content_digest: format!("sha256:{}", existing.content_digest),
        isolation_receipt_digest,
        generation,
        reused: true,
        clone_request: VcsBrokerCloneRequest {
            capability_hash,
            company_id,
            repository_id: existing.repository_id,
            repository_generation,
            task_id: existing.task_id,
            run_id: existing.run_id,
            agent_id: existing.agent_id,
            generation,
            backend,
            parent_slug: existing.parent_workspace_slug,
            clone_slug: workspace_slug.to_owned(),
            force_fallback: false,
        },
    };
    finalize_subagent_workspace_inner(
        pool,
        company_id,
        spawn_id,
        actor,
        role,
        &lease,
        Some(session_id),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_workspace_slug_is_deterministic_and_governed() {
        let spawn_id = Uuid::parse_str("6d880612-910b-4a06-95f0-2a160317a2df").unwrap();
        assert_eq!(
            subagent_workspace_slug(spawn_id),
            "workspace-6d880612910b4a0695f02a160317a2df"
        );
    }

    #[test]
    fn worker_workspaces_are_bot_owned_and_distinct_between_bots() {
        let owner = |company_id, agent_id, task_id, run_id, generation| {
            super::super::worker_environment_lease::LeaseOwner {
                company_id,
                company_agent_id: agent_id,
                task_id,
                run_id,
                dispatch_generation: generation,
                lease_id: None,
            }
        };
        let company = Uuid::new_v4();
        let task = Uuid::new_v4();
        let run = Uuid::new_v4();
        let generation = Uuid::new_v4();
        let bot_a = owner(company, Uuid::new_v4(), task, run, generation);
        let bot_b = owner(company, Uuid::new_v4(), task, run, generation);
        let next_generation = owner(company, bot_a.company_agent_id, task, run, Uuid::new_v4());

        assert_ne!(worker_workspace_id(&bot_a), worker_workspace_id(&bot_b));
        assert_eq!(
            worker_workspace_id(&bot_a),
            worker_workspace_id(&next_generation)
        );
        assert_eq!(worker_workspace_id(&bot_a), worker_workspace_id(&bot_a));
    }

    #[test]
    fn vcs_agent_ids_are_bounded_before_capability_issuance() {
        assert!(valid_agent_id("worker.alpha-1"));
        assert!(valid_agent_id("agent:codex"));
        assert!(!valid_agent_id(" worker"));
        assert!(!valid_agent_id("-worker"));
        assert!(!valid_agent_id(""));
    }
}
