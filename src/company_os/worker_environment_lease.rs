//! Durable per-bot computer resource lease.
//!
//! The database transition function is the only writer. Every operation is
//! bound to the exact tenant, company agent, task, and active run. Provider
//! handles are encrypted with a resource-specific context; receipts retain
//! provider names and digests only.

use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, types::Json as SqlxJson};
use uuid::Uuid;

const TRANSITION_SQL: &str = r#"
    SELECT public.company_worker_environment_lease_transition(
        $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14
    )
"#;

#[derive(Clone, Debug)]
pub(crate) struct LeaseOwner {
    pub(crate) company_id: Uuid,
    pub(crate) company_agent_id: Uuid,
    pub(crate) task_id: Uuid,
    pub(crate) run_id: Uuid,
    pub(crate) dispatch_generation: Uuid,
    pub(crate) lease_id: Option<Uuid>,
}

/// Trusted worker identity propagated only by the admitted worker host. Tool
/// calls must use this exact identity; model supplied parameters never create
/// or replace a lease context.
#[derive(Clone)]
pub(crate) struct WorkerEnvironmentLeaseContext {
    pub(crate) pool: PgPool,
    pub(crate) owner: LeaseOwner,
    pub(crate) workspace_root: std::path::PathBuf,
}

tokio::task_local! {
    static ACTIVE_WORKER_ENVIRONMENT_LEASE: WorkerEnvironmentLeaseContext;
}

pub(crate) fn current_context() -> Option<WorkerEnvironmentLeaseContext> {
    ACTIVE_WORKER_ENVIRONMENT_LEASE.try_with(Clone::clone).ok()
}

pub(crate) async fn with_context<F: std::future::Future>(
    context: WorkerEnvironmentLeaseContext,
    future: F,
) -> F::Output {
    ACTIVE_WORKER_ENVIRONMENT_LEASE.scope(context, future).await
}

impl WorkerEnvironmentLeaseContext {
    /// Check the durable lease and run fence at each shell/tool execution
    /// boundary. Settlement changes `active` to `cleanup_pending` before any
    /// provider cleanup, so stale calls are refused immediately.
    pub(crate) async fn validate_active(&self) -> Result<(), String> {
        let lease_id = self
            .owner
            .lease_id
            .ok_or_else(|| "worker environment lease id is required".to_owned())?;
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, self.owner.company_id)
                .await
                .map_err(|error| {
                    format!("worker environment lease fence transaction failed: {error}")
                })?;
        let active: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1
                     FROM public.company_worker_environment_leases lease
                     JOIN public.agent_runs_stored run
                       ON run.company_id=lease.company_id AND run.id=lease.run_id
                    WHERE lease.lease_id=$1
                      AND lease.company_id=$2
                      AND lease.company_agent_id=$3
                      AND lease.task_id=$4
                      AND lease.run_id=$5
                      AND lease.dispatch_generation=$6
                      AND lease.state='active'
                      AND run.company_agent_id=lease.company_agent_id
                      AND run.task_id=lease.task_id
                      AND run.status='running'
                      AND run.meta->>'dispatch_generation'=lease.dispatch_generation::text
               )"#,
        )
        .bind(lease_id)
        .bind(self.owner.company_id)
        .bind(self.owner.company_agent_id)
        .bind(self.owner.task_id)
        .bind(self.owner.run_id)
        .bind(self.owner.dispatch_generation)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("worker environment lease fence lookup failed: {error}"))?;
        tx.commit()
            .await
            .map_err(|error| format!("worker environment lease fence commit failed: {error}"))?;
        if !active {
            return Err("worker environment lease is not active for this exact run".to_owned());
        }
        let canonical = self
            .workspace_root
            .canonicalize()
            .map_err(|error| format!("worker environment workspace is unavailable: {error}"))?;
        if canonical != self.workspace_root {
            return Err("worker environment workspace root changed after admission".to_owned());
        }
        Ok(())
    }
}

pub(crate) fn canonical_tool_allowlist_digest(tool_keys: &[String]) -> String {
    let mut sorted = tool_keys.to_vec();
    sorted.sort();
    sorted.dedup();
    let encoded = serde_json::to_vec(&sorted).expect("serializing string tool keys cannot fail");
    format!("sha256:{:x}", Sha256::digest(encoded))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeaseResourceKind {
    Workspace,
    Terminal,
    Browser,
}

impl LeaseResourceKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Terminal => "terminal",
            Self::Browser => "browser",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LeaseResourceHandle {
    pub(crate) kind: LeaseResourceKindValue,
    pub(crate) provider: String,
    pub(crate) handle: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LeaseResourceKindValue {
    Workspace,
    Terminal,
    Browser,
}

#[derive(Debug, sqlx::FromRow)]
struct LeaseResourcesRow {
    workspace_provider: Option<String>,
    workspace_ref_envelope: Option<String>,
    terminal_provider: Option<String>,
    terminal_ref_envelope: Option<String>,
    browser_provider: Option<String>,
    browser_ref_envelope: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct PendingLeaseOwnerRow {
    lease_id: Uuid,
    company_agent_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    state: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CleanupEntry {
    Begin,
    Resume,
    Complete,
}

fn cleanup_entry_for_state(state: &str) -> Result<CleanupEntry, String> {
    match state {
        "provisioning" | "active" | "failed" => Ok(CleanupEntry::Begin),
        "cleanup_pending" => Ok(CleanupEntry::Resume),
        "released" => Ok(CleanupEntry::Complete),
        _ => Err("worker environment lease cannot be reconciled from this state".to_owned()),
    }
}

fn resource_context(owner: &LeaseOwner, kind: LeaseResourceKind) -> Result<String, String> {
    let lease_id = owner
        .lease_id
        .ok_or_else(|| "worker environment lease id is required".to_owned())?;
    Ok(format!(
        "worker-environment-lease:{}:{}:{}",
        owner.company_id,
        lease_id,
        kind.as_str()
    ))
}

fn resource_digest(handle: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(handle.as_bytes()))
}

async fn transition(
    pool: &PgPool,
    owner: &LeaseOwner,
    action: &str,
    resource: Option<(LeaseResourceKind, &str, &str, &str)>,
    tool_allowlist_digest: Option<&str>,
    policy_revision: Option<&str>,
    terminal_reason: Option<&str>,
) -> Result<Uuid, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner.company_id)
        .await
        .map_err(|error| format!("worker environment lease transaction failed: {error}"))?;
    let (kind, provider, envelope, digest) = resource
        .map(|(kind, provider, envelope, digest)| {
            (
                Some(kind.as_str()),
                Some(provider),
                Some(envelope),
                Some(digest),
            )
        })
        .unwrap_or((None, None, None, None));
    let lease_id: Uuid = sqlx::query_scalar(TRANSITION_SQL)
        .bind(action)
        .bind(owner.company_id)
        .bind(owner.company_agent_id)
        .bind(owner.task_id)
        .bind(owner.run_id)
        .bind(owner.dispatch_generation)
        .bind(owner.lease_id)
        .bind(kind)
        .bind(provider)
        .bind(envelope)
        .bind(digest)
        .bind(tool_allowlist_digest)
        .bind(policy_revision)
        .bind(terminal_reason)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("worker environment lease {action} failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("worker environment lease commit failed: {error}"))?;
    Ok(lease_id)
}

pub(crate) async fn acquire(
    pool: &PgPool,
    owner: &LeaseOwner,
    tool_allowlist_digest: &str,
    policy_revision: &str,
) -> Result<Uuid, String> {
    let lease_id = transition(
        pool,
        owner,
        "acquire",
        None,
        Some(tool_allowlist_digest),
        Some(policy_revision),
        None,
    )
    .await?;
    Ok(lease_id)
}

pub(crate) async fn attach_resource(
    pool: &PgPool,
    owner: &LeaseOwner,
    kind: LeaseResourceKind,
    provider: &str,
    opaque_handle: &str,
) -> Result<(), String> {
    if provider.trim().is_empty() || opaque_handle.is_empty() {
        return Err("worker environment resource provider and handle are required".into());
    }
    let context = resource_context(owner, kind)?;
    let envelope =
        super::workspace_catalog::encrypt_credential_secret_for(&context, opaque_handle)?;
    if !envelope.starts_with("enc:v2:") {
        return Err("worker environment resource handle was not encrypted".into());
    }
    let digest = resource_digest(opaque_handle);
    transition(
        pool,
        owner,
        "attach_resource",
        Some((kind, provider, &envelope, &digest)),
        None,
        None,
        None,
    )
    .await?;
    Ok(())
}

pub(crate) async fn set_tool_grants(
    pool: &PgPool,
    owner: &LeaseOwner,
    tool_keys: &[String],
) -> Result<(), String> {
    let lease_id = owner
        .lease_id
        .ok_or_else(|| "worker environment lease id is required".to_owned())?;
    let mut sorted = tool_keys.to_vec();
    sorted.sort();
    sorted.dedup();
    let digest = canonical_tool_allowlist_digest(&sorted);
    let keys = serde_json::to_value(&sorted)
        .map_err(|error| format!("serialize worker tool grants: {error}"))?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner.company_id)
        .await
        .map_err(|error| format!("worker tool grant transaction failed: {error}"))?;
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT public.company_worker_environment_lease_set_tool_grants(
               $1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(owner.company_id)
    .bind(owner.company_agent_id)
    .bind(owner.task_id)
    .bind(owner.run_id)
    .bind(owner.dispatch_generation)
    .bind(lease_id)
    .bind(digest)
    .bind(SqlxJson(keys))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("persist worker tool grants failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("worker tool grant commit failed: {error}"))
}

pub(crate) async fn set_browser_profile(
    pool: &PgPool,
    owner: &LeaseOwner,
    profile: &Value,
) -> Result<(), String> {
    let lease_id = owner
        .lease_id
        .ok_or_else(|| "worker environment lease id is required".to_owned())?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner.company_id)
        .await
        .map_err(|error| format!("worker browser profile transaction failed: {error}"))?;
    sqlx::query(
        r#"SELECT public.company_worker_environment_lease_set_browser_profile(
               $1,$2,$3,$4,$5,$6,$7)"#,
    )
    .bind(owner.company_id)
    .bind(owner.company_agent_id)
    .bind(owner.task_id)
    .bind(owner.run_id)
    .bind(owner.dispatch_generation)
    .bind(lease_id)
    .bind(SqlxJson(profile.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("persist worker browser profile failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("worker browser profile commit failed: {error}"))
}

async fn cleanup_partial_provisioning(
    pool: &PgPool,
    owner: &LeaseOwner,
    reason: &str,
) -> Result<(), String> {
    begin_cleanup(pool, owner, reason).await?;
    let resources = cleanup_resources(pool, owner).await?;
    for resource in resources {
        if matches!(resource.kind, LeaseResourceKindValue::Browser) {
            if let Err(error) = crate::tools::browser_tools::close_browser_resource(
                &resource.provider,
                &resource.handle,
            )
            .await
            {
                let _ = cleanup_retry_required(pool, owner, "browser_close_failed").await;
                return Err(error);
            }
        }
    }
    finish_cleanup(pool, owner).await
}

/// Acquire and activate the exact worker lease before any worker computation
/// starts. Existing resource state is reconciled and refused instead of being
/// silently rebound during a restart.
pub(crate) async fn acquire_and_activate(
    pool: &PgPool,
    owner: &LeaseOwner,
    workspace_root: &std::path::Path,
    tool_keys: &[String],
    policy_revision: &str,
) -> Result<LeaseOwner, String> {
    if owner.lease_id.is_some() || policy_revision.trim().is_empty() {
        return Err("worker environment lease acquisition identity is invalid".to_owned());
    }
    if let Err(error) = reconcile_pending_for_company(pool, owner.company_id, 20).await {
        tracing::warn!(target: "hsm_worker_receipts", company_id=%owner.company_id, %error, "worker environment cleanup sweep did not complete before admission");
    }
    let digest = canonical_tool_allowlist_digest(tool_keys);
    let lease_id = acquire(pool, owner, &digest, policy_revision).await?;
    let mut owner = owner.clone();
    owner.lease_id = Some(lease_id);

    if let Some(status) = status(pool, &owner).await? {
        let state = status
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if state != "provisioning"
            || status["workspace_attached"] == true
            || status["terminal_attached"] == true
            || status["browser_attached"] == true
        {
            // A duplicate dispatch for the same generation must not tear down
            // resources that an already admitted worker may still be using.
            // Stale generations and terminal runs are reconciled by the
            // supervised sweep after their run fence or task lease expires.
            return Err(
                "existing worker environment lease is already provisioned; retry only after the run is reconciled and receives a new generation"
                    .into(),
            );
        }
    }

    let setup = async {
        attach_resource(
            pool,
            &owner,
            LeaseResourceKind::Workspace,
            "company_os_run_workspace",
            &workspace_root.to_string_lossy(),
        )
        .await?;
        let terminal_handle = format!("docker-shell:{lease_id}");
        attach_resource(
            pool,
            &owner,
            LeaseResourceKind::Terminal,
            "company_os_docker_shell",
            &terminal_handle,
        )
        .await?;
        set_tool_grants(pool, &owner, tool_keys).await?;

        let browser = crate::tools::browser_tools::acquire_browser_resource(&Value::Object(
            serde_json::Map::new(),
        ))
        .await?;
        if let Err(error) = attach_resource(
            pool,
            &owner,
            LeaseResourceKind::Browser,
            &browser.provider,
            &browser.session_handle,
        )
        .await
        {
            let _ = crate::tools::browser_tools::close_browser_resource(
                &browser.provider,
                &browser.session_handle,
            )
            .await;
            return Err(error);
        }
        set_browser_profile(pool, &owner, &browser.capability_profile).await?;
        activate(pool, &owner).await?;
        Ok::<(), String>(())
    }
    .await;
    if let Err(error) = setup {
        if let Err(cleanup_error) =
            cleanup_partial_provisioning(pool, &owner, "provisioning_failed").await
        {
            let _ = cleanup_retry_required(pool, &owner, "provisioning_cleanup_failed").await;
            return Err(format!(
                "{error}; lease cleanup requires reconciliation: {cleanup_error}"
            ));
        }
        let _ = fail_provisioning(pool, &owner, "provisioning_failed").await;
        return Err(error);
    }
    Ok(owner)
}

pub(crate) async fn activate(pool: &PgPool, owner: &LeaseOwner) -> Result<(), String> {
    transition(pool, owner, "activate", None, None, None, None).await?;
    Ok(())
}

pub(crate) async fn begin_cleanup(
    pool: &PgPool,
    owner: &LeaseOwner,
    reason: &str,
) -> Result<(), String> {
    transition(pool, owner, "begin_cleanup", None, None, None, Some(reason)).await?;
    Ok(())
}

pub(crate) async fn cleanup_retry_required(
    pool: &PgPool,
    owner: &LeaseOwner,
    reason_code: &str,
) -> Result<(), String> {
    transition(
        pool,
        owner,
        "cleanup_retry_required",
        None,
        None,
        None,
        Some(reason_code),
    )
    .await?;
    Ok(())
}

pub(crate) async fn finish_cleanup(pool: &PgPool, owner: &LeaseOwner) -> Result<(), String> {
    transition(pool, owner, "finish_cleanup", None, None, None, None).await?;
    Ok(())
}

pub(crate) async fn fail_provisioning(
    pool: &PgPool,
    owner: &LeaseOwner,
    reason_code: &str,
) -> Result<(), String> {
    transition(pool, owner, "fail", None, None, None, Some(reason_code)).await?;
    Ok(())
}

/// Return provider handles only to the exact owner while cleanup is pending.
/// This read path is internal and must never be projected to tool output.
async fn resources_for_owner(
    pool: &PgPool,
    owner: &LeaseOwner,
    required_state: &str,
) -> Result<Vec<LeaseResourceHandle>, String> {
    let lease_id = owner
        .lease_id
        .ok_or_else(|| "worker environment lease id is required".to_owned())?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner.company_id)
        .await
        .map_err(|error| format!("worker environment lease lookup transaction failed: {error}"))?;
    let row = sqlx::query_as::<_, LeaseResourcesRow>(
        r#"SELECT workspace_provider, workspace_ref_envelope,
                  terminal_provider, terminal_ref_envelope,
                  browser_provider, browser_ref_envelope
             FROM public.company_worker_environment_leases
            WHERE lease_id=$1 AND company_id=$2 AND company_agent_id=$3
              AND task_id=$4 AND run_id=$5 AND dispatch_generation=$6
              AND state=$7"#,
    )
    .bind(lease_id)
    .bind(owner.company_id)
    .bind(owner.company_agent_id)
    .bind(owner.task_id)
    .bind(owner.run_id)
    .bind(owner.dispatch_generation)
    .bind(required_state)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("worker environment lease lookup failed: {error}"))?
    .ok_or_else(|| "cleanup requires the exact owner of a cleanup-pending lease".to_owned())?;
    tx.commit()
        .await
        .map_err(|error| format!("worker environment lease lookup commit failed: {error}"))?;

    let mut resources = Vec::new();
    for (kind, provider, envelope) in [
        (
            LeaseResourceKind::Workspace,
            row.workspace_provider,
            row.workspace_ref_envelope,
        ),
        (
            LeaseResourceKind::Terminal,
            row.terminal_provider,
            row.terminal_ref_envelope,
        ),
        (
            LeaseResourceKind::Browser,
            row.browser_provider,
            row.browser_ref_envelope,
        ),
    ] {
        if let (Some(provider), Some(envelope)) = (provider, envelope) {
            let context = resource_context(owner, kind)?;
            let handle =
                super::workspace_catalog::decrypt_company_secret_stored_for(&context, &envelope)?;
            let kind = match kind {
                LeaseResourceKind::Workspace => LeaseResourceKindValue::Workspace,
                LeaseResourceKind::Terminal => LeaseResourceKindValue::Terminal,
                LeaseResourceKind::Browser => LeaseResourceKindValue::Browser,
            };
            resources.push(LeaseResourceHandle {
                kind,
                provider,
                handle,
            });
        }
    }
    Ok(resources)
}

/// Return provider handles only to the exact owner while cleanup is pending.
pub(crate) async fn cleanup_resources(
    pool: &PgPool,
    owner: &LeaseOwner,
) -> Result<Vec<LeaseResourceHandle>, String> {
    resources_for_owner(pool, owner, "cleanup_pending").await
}

async fn owner_for_run(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
) -> Result<Option<LeaseOwner>, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("worker environment owner lookup transaction failed: {error}"))?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT company_agent_id, lease_id
             FROM public.company_worker_environment_leases
            WHERE company_id=$1 AND task_id=$2 AND run_id=$3
              AND dispatch_generation=$4"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(dispatch_generation)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("worker environment owner lookup failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("worker environment owner lookup commit failed: {error}"))?;
    Ok(row.map(|(company_agent_id, lease_id)| LeaseOwner {
        company_id,
        company_agent_id,
        task_id,
        run_id,
        dispatch_generation,
        lease_id: Some(lease_id),
    }))
}

/// Fence a terminal run, close its provider browser, and release the lease.
/// The workspace is deliberately retained as the bot's durable scratch state;
/// the terminal provider is per-command Docker and has already exited.
pub(crate) async fn reconcile_after_terminal(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    reason: &str,
) -> Result<(), String> {
    let Some(owner) = owner_for_run(pool, company_id, task_id, run_id, dispatch_generation).await?
    else {
        return Ok(());
    };
    let existing_state = status(pool, &owner)
        .await?
        .and_then(|row| row.get("state").and_then(Value::as_str).map(str::to_owned))
        .ok_or_else(|| "worker environment lease status is unavailable".to_owned())?;
    match cleanup_entry_for_state(&existing_state)? {
        CleanupEntry::Complete => return Ok(()),
        CleanupEntry::Resume => {}
        CleanupEntry::Begin => begin_cleanup(pool, &owner, reason).await?,
    }
    let resources = match cleanup_resources(pool, &owner).await {
        Ok(resources) => resources,
        Err(error) => {
            let _ = cleanup_retry_required(pool, &owner, "resource_lookup_failed").await;
            return Err(error);
        }
    };
    for resource in resources {
        match resource.kind {
            LeaseResourceKindValue::Browser => {
                if let Err(error) = crate::tools::browser_tools::close_browser_resource(
                    &resource.provider,
                    &resource.handle,
                )
                .await
                {
                    let _ = cleanup_retry_required(pool, &owner, "browser_close_failed").await;
                    return Err(error);
                }
            }
            LeaseResourceKindValue::Workspace | LeaseResourceKindValue::Terminal => {}
        }
    }
    if let Err(error) = finish_cleanup(pool, &owner).await {
        let _ = cleanup_retry_required(pool, &owner, "cleanup_commit_failed").await;
        return Err(error);
    }
    Ok(())
}

/// Bounded tenant-scoped cleanup sweep. Safe to call at worker admission and
/// from a boot reconciler; every provider handle is decrypted only after the
/// exact pending owner tuple has been selected under tenant context.
pub(crate) async fn reconcile_pending_for_company(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<usize, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("worker lease cleanup sweep transaction failed: {error}"))?;
    let rows = sqlx::query_as::<_, PendingLeaseOwnerRow>(
        r#"SELECT lease.lease_id, lease.company_agent_id, lease.task_id, lease.run_id,
                  lease.dispatch_generation, lease.state
             FROM public.company_worker_environment_leases lease
             JOIN public.agent_runs_stored run
               ON run.company_id=lease.company_id AND run.id=lease.run_id
             JOIN public.tasks task
               ON task.company_id=lease.company_id AND task.id=lease.task_id
            WHERE lease.company_id=$1
              AND (lease.state='cleanup_pending'
                   OR (lease.state IN ('active','provisioning')
                       AND (run.status <> 'running'
                            OR run.meta->>'dispatch_generation' IS DISTINCT FROM lease.dispatch_generation::text
                            OR (task.worker_lease_expires_at IS NOT NULL
                                AND task.worker_lease_expires_at <= clock_timestamp()))))
            ORDER BY lease.updated_at ASC, lease.lease_id ASC
            LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit.clamp(1, 100))
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| format!("worker lease cleanup sweep lookup failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("worker lease cleanup sweep commit failed: {error}"))?;

    let mut released = 0usize;
    for row in rows {
        let owner = LeaseOwner {
            company_id,
            company_agent_id: row.company_agent_id,
            task_id: row.task_id,
            run_id: row.run_id,
            dispatch_generation: row.dispatch_generation,
            lease_id: Some(row.lease_id),
        };
        let cleanup = async {
            if cleanup_entry_for_state(&row.state)? == CleanupEntry::Begin {
                begin_cleanup(pool, &owner, "restart_stale_run_reconcile").await?;
            }
            let resources = cleanup_resources(pool, &owner).await?;
            for resource in resources {
                if matches!(resource.kind, LeaseResourceKindValue::Browser) {
                    crate::tools::browser_tools::close_browser_resource(
                        &resource.provider,
                        &resource.handle,
                    )
                    .await?;
                }
            }
            finish_cleanup(pool, &owner).await
        }
        .await;
        match cleanup {
            Ok(()) => released = released.saturating_add(1),
            Err(error) => {
                let _ = cleanup_retry_required(pool, &owner, "restart_cleanup_failed").await;
                tracing::warn!(target: "hsm_worker_receipts", %company_id, lease_id=%row.lease_id, %error, "worker environment lease cleanup remains pending after sweep");
            }
        }
    }
    Ok(released)
}

pub(crate) async fn status(pool: &PgPool, owner: &LeaseOwner) -> Result<Option<Value>, String> {
    let lease_id = owner
        .lease_id
        .ok_or_else(|| "worker environment lease id is required".to_owned())?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner.company_id)
        .await
        .map_err(|error| format!("worker environment lease status transaction failed: {error}"))?;
    let status = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT jsonb_build_object(
                 'lease_id', lease_id, 'state', state,
                 'workspace_provider', workspace_provider,
                 'workspace_attached', workspace_ref_digest IS NOT NULL,
                 'terminal_provider', terminal_provider,
                 'terminal_attached', terminal_ref_digest IS NOT NULL,
                 'browser_provider', browser_provider,
                 'browser_attached', browser_ref_digest IS NOT NULL,
                 'tool_allowlist_digest', tool_allowlist_digest,
                 'policy_revision', policy_revision,
                 'created_at', created_at, 'updated_at', updated_at,
                 'heartbeat_at', heartbeat_at, 'terminal_reason', terminal_reason
             )
             FROM public.company_worker_environment_leases
            WHERE lease_id=$1 AND company_id=$2 AND company_agent_id=$3
              AND task_id=$4 AND run_id=$5 AND dispatch_generation=$6"#,
    )
    .bind(lease_id)
    .bind(owner.company_id)
    .bind(owner.company_agent_id)
    .bind(owner.task_id)
    .bind(owner.run_id)
    .bind(owner.dispatch_generation)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("worker environment lease status lookup failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("worker environment lease status commit failed: {error}"))?;
    Ok(status.map(|value| value.0))
}

#[cfg(test)]
mod tests {
    use super::{CleanupEntry, canonical_tool_allowlist_digest, cleanup_entry_for_state};

    #[test]
    fn tool_allowlist_digest_is_order_independent_and_deduplicated() {
        assert_eq!(
            canonical_tool_allowlist_digest(&["calendar.create".into(), "crm.read".into()]),
            canonical_tool_allowlist_digest(&["crm.read".into(), "calendar.create".into()]),
        );
        assert_eq!(
            canonical_tool_allowlist_digest(&["crm.read".into(), "crm.read".into()]),
            canonical_tool_allowlist_digest(&["crm.read".into()]),
        );
    }

    #[test]
    fn cleanup_pending_reconciliation_resumes_without_rebeginning_or_releasing_twice() {
        assert_eq!(
            cleanup_entry_for_state("cleanup_pending").expect("resume cleanup"),
            CleanupEntry::Resume
        );
        assert_eq!(
            cleanup_entry_for_state("released").expect("idempotent release"),
            CleanupEntry::Complete
        );
        assert_eq!(
            cleanup_entry_for_state("active").expect("fence active lease"),
            CleanupEntry::Begin
        );
    }
}
