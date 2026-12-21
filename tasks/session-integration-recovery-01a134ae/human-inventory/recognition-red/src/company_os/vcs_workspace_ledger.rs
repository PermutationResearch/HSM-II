use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub struct VcsWorkspaceMutationCapability {
    bearer_hash: String,
}

impl VcsWorkspaceMutationCapability {
    pub fn from_bearer_hash(value: &str) -> Result<Self, String> {
        Self::from_bearer_hash_owned(value.to_string())
    }

    pub(crate) fn from_bearer_hash_owned(mut value: String) -> Result<Self, String> {
        if !is_bearer_hash(&value) {
            zeroize_secret_string(&mut value);
            return Err(
                "VCS workspace capability must be a lowercase SHA-256 bearer hash".to_string(),
            );
        }
        Ok(Self { bearer_hash: value })
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.bearer_hash
    }
}

impl Drop for VcsWorkspaceMutationCapability {
    fn drop(&mut self) {
        zeroize_secret_string(&mut self.bearer_hash);
    }
}

fn is_bearer_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Clear capability material before its owned allocation is released.
/// The all-zero byte sequence remains valid UTF-8.
fn zeroize_secret_string(value: &mut String) {
    // SAFETY: replacing each byte with NUL preserves String's UTF-8 invariant.
    let bytes = unsafe { value.as_mut_vec() };
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned `&mut u8` for this write.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl std::fmt::Debug for VcsWorkspaceMutationCapability {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("VcsWorkspaceMutationCapability([REDACTED])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcsWorkspaceIntentRequest {
    pub mutation_capability: VcsWorkspaceMutationCapability,
    pub company_id: Uuid,
    pub repository_id: Uuid,
    pub repository_generation: i64,
    pub repository_root_device: i64,
    pub repository_root_inode: i64,
    pub backend: String,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub agent_id: String,
    pub generation: i64,
    pub workspace_slug: String,
    pub source_root: String,
    pub target_root: String,
    pub repo_store: String,
    pub repo_store_device: i64,
    pub repo_store_inode: i64,
    pub git_target: Option<String>,
    pub git_target_device: Option<i64>,
    pub git_target_inode: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct JjWorkspaceRegistryRecord {
    pub name: String,
    pub root: String,
    pub working_copy_commit_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcsWorkspaceIntentSnapshot {
    pub state: String,
    pub registry: Option<JjWorkspaceRegistryRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthorizedVcsRepository {
    pub canonical_root: String,
    pub backend: String,
    pub root_device: i64,
    pub root_inode: i64,
    pub generation: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VcsRewindPhaseBoundary {
    Signal,
    Frame,
    Execute,
    Gate,
}

impl VcsRewindPhaseBoundary {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Signal => "signal",
            Self::Frame => "frame",
            Self::Execute => "execute",
            Self::Gate => "gate",
        }
    }
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow, PartialEq, Eq)]
pub struct VcsRewindPoint {
    pub snapshot_id: Uuid,
    pub company_id: Uuid,
    pub workspace_slug: String,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub phase_boundary: String,
    pub repository_generation: i64,
    pub workspace_generation: i64,
    pub content_digest: String,
    pub artifact_key: String,
    pub backend: String,
    pub vcs_commit_id: String,
    pub vcs_change_id: Option<String>,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub restored_at: Option<chrono::DateTime<chrono::Utc>>,
    pub restored_by: Option<String>,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrokerProducedRewindSnapshot {
    pub snapshot_id: Uuid,
    pub phase_boundary: VcsRewindPhaseBoundary,
    pub content_digest: String,
    pub artifact_key: String,
    pub vcs_commit_id: String,
    pub vcs_change_id: Option<String>,
}

#[cfg(test)]
fn validate_rewind_snapshot(snapshot: &BrokerProducedRewindSnapshot) -> Result<(), sqlx::Error> {
    let lowercase_hex = |value: &str, length: usize| {
        value.len() == length
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    let expected_artifact = format!("rewind-{}", snapshot.snapshot_id.simple());
    if snapshot.snapshot_id.is_nil()
        || !lowercase_hex(&snapshot.content_digest, 64)
        || snapshot.artifact_key != expected_artifact
        || !matches!(snapshot.vcs_commit_id.len(), 40 | 64)
        || !snapshot
            .vcs_commit_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || snapshot
            .vcs_change_id
            .as_ref()
            .is_some_and(|value| value.is_empty() || value.len() > 128)
    {
        return Err(sqlx::Error::Protocol(
            "invalid broker-produced VCS rewind snapshot".to_string(),
        ));
    }
    Ok(())
}

/// Persists proof for a snapshot already produced inside the VCS broker vault.
/// This is crate-private so HTTP callers cannot manufacture artifact keys or
/// substitute filesystem paths for broker-owned identities.
#[cfg(test)]
pub(crate) async fn record_vcs_rewind_point(
    pool: &PgPool,
    request: &VcsWorkspaceIntentRequest,
    snapshot: &BrokerProducedRewindSnapshot,
) -> Result<VcsRewindPoint, sqlx::Error> {
    validate_request(request)?;
    validate_rewind_snapshot(snapshot)?;
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(&request.workspace_slug)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        r#"SELECT company_vcs_workspace_assert_capability(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(request.mutation_capability.as_str())
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(request.repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(&request.agent_id)
    .bind(request.generation)
    .bind(&request.backend)
    .bind(&request.workspace_slug)
    .execute(&mut *transaction)
    .await?;

    let point = sqlx::query_as::<_, VcsRewindPoint>(
        r#"INSERT INTO company_vcs_rewind_points
             (snapshot_id, company_id, workspace_slug, task_id, run_id,
              phase_boundary, repository_generation, workspace_generation,
              content_digest, artifact_key, backend, vcs_commit_id, vcs_change_id)
           SELECT $1, i.company_id, i.workspace_slug, i.task_id, i.run_id,
                  $2, i.repository_generation, i.generation,
                  $3, $4, i.backend, $5, $6
             FROM company_vcs_workspace_intents i
            WHERE i.company_id=$7 AND i.workspace_slug=$8
              AND i.repository_id=$9 AND i.repository_generation=$10
              AND i.task_id=$11 AND i.run_id=$12 AND i.agent_id=$13
              AND i.generation=$14 AND i.backend=$15 AND i.state='completed'
           RETURNING snapshot_id, company_id, workspace_slug, task_id, run_id,
                     phase_boundary, repository_generation, workspace_generation,
                     content_digest, artifact_key, backend, vcs_commit_id,
                     vcs_change_id, status, created_at, restored_at, restored_by"#,
    )
    .bind(snapshot.snapshot_id)
    .bind(snapshot.phase_boundary.as_str())
    .bind(&snapshot.content_digest)
    .bind(&snapshot.artifact_key)
    .bind(&snapshot.vcs_commit_id)
    .bind(&snapshot.vcs_change_id)
    .bind(request.company_id)
    .bind(&request.workspace_slug)
    .bind(request.repository_id)
    .bind(request.repository_generation)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(&request.agent_id)
    .bind(request.generation)
    .bind(&request.backend)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or_else(|| {
        sqlx::Error::Protocol(
            "VCS rewind snapshot refused: workspace identity or generation drifted".to_string(),
        )
    })?;
    sqlx::query(
        r#"INSERT INTO company_vcs_rewind_events
             (company_id, snapshot_id, event, evidence)
           VALUES ($1,$2,'snapshot_recorded',jsonb_build_object(
             'schema','hsm.company_os.vcs_rewind_event.v1',
             'phase_boundary',$3,'workspace_generation',$4,
             'content_digest',$5,'artifact_key',$6))"#,
    )
    .bind(point.company_id)
    .bind(point.snapshot_id)
    .bind(&point.phase_boundary)
    .bind(point.workspace_generation)
    .bind(&point.content_digest)
    .bind(&point.artifact_key)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(point)
}

pub async fn list_vcs_rewind_points(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Vec<VcsRewindPoint>, sqlx::Error> {
    sqlx::query_as::<_, VcsRewindPoint>(
        r#"SELECT snapshot_id, company_id, workspace_slug, task_id, run_id,
                  phase_boundary, repository_generation, workspace_generation,
                  content_digest, artifact_key, backend, vcs_commit_id,
                  vcs_change_id, status, created_at, restored_at, restored_by
             FROM company_vcs_rewind_points
            WHERE company_id=$1 AND run_id=$2
            ORDER BY created_at DESC, snapshot_id DESC"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug)]
pub enum VcsRewindRestoreError {
    Database(sqlx::Error),
    NotFound,
    GenerationDrift,
    ActiveLeases(i64),
    AlreadyRestored,
}

impl std::fmt::Display for VcsRewindRestoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "VCS rewind database error: {error}"),
            Self::NotFound => formatter.write_str("VCS rewind point was not found"),
            Self::GenerationDrift => {
                formatter.write_str("VCS rewind refused because workspace generation drifted")
            }
            Self::ActiveLeases(count) => write!(
                formatter,
                "VCS rewind conflicts with {count} active shared-workspace lease(s)"
            ),
            Self::AlreadyRestored => formatter.write_str("VCS rewind point was already restored"),
        }
    }
}

impl std::error::Error for VcsRewindRestoreError {}

impl From<sqlx::Error> for VcsRewindRestoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Debug)]
pub struct AuthorizedVcsRewindRestore<'a> {
    transaction: Transaction<'a, Postgres>,
    point: VcsRewindPoint,
}

#[derive(sqlx::FromRow)]
struct VcsRewindRestoreRow {
    snapshot_id: Uuid,
    company_id: Uuid,
    workspace_slug: String,
    task_id: Uuid,
    run_id: Uuid,
    phase_boundary: String,
    repository_generation: i64,
    workspace_generation: i64,
    content_digest: String,
    artifact_key: String,
    backend: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    restored_at: Option<chrono::DateTime<chrono::Utc>>,
    restored_by: Option<String>,
    repository_id: Uuid,
    agent_id: String,
}

impl VcsRewindRestoreRow {
    fn into_parts(self) -> (VcsRewindPoint, Uuid, String) {
        let repository_id = self.repository_id;
        let agent_id = self.agent_id;
        (
            VcsRewindPoint {
                snapshot_id: self.snapshot_id,
                company_id: self.company_id,
                workspace_slug: self.workspace_slug,
                task_id: self.task_id,
                run_id: self.run_id,
                phase_boundary: self.phase_boundary,
                repository_generation: self.repository_generation,
                workspace_generation: self.workspace_generation,
                content_digest: self.content_digest,
                artifact_key: self.artifact_key,
                backend: self.backend,
                vcs_commit_id: self.vcs_commit_id,
                vcs_change_id: self.vcs_change_id,
                status: self.status,
                created_at: self.created_at,
                restored_at: self.restored_at,
                restored_by: self.restored_by,
            },
            repository_id,
            agent_id,
        )
    }
}

impl AuthorizedVcsRewindRestore<'_> {
    pub fn point(&self) -> &VcsRewindPoint {
        &self.point
    }

    /// Releases a successful preflight without mutating the rewind point. The
    /// dedicated broker repeats the checks and owns durable completion.
    pub async fn release(self) -> Result<(), VcsRewindRestoreError> {
        self.transaction.rollback().await?;
        Ok(())
    }

    /// Commits ledger state and a governance receipt only after the broker has
    /// atomically published and digest-verified the selected artifact.
    pub async fn complete(
        mut self,
        actor: &str,
        restored_digest: &str,
    ) -> Result<VcsRewindPoint, VcsRewindRestoreError> {
        if actor.trim().is_empty() || restored_digest != self.point.content_digest {
            return Err(VcsRewindRestoreError::GenerationDrift);
        }
        let point = sqlx::query_as::<_, VcsRewindPoint>(
            r#"UPDATE company_vcs_rewind_points
                  SET status='restored', restored_at=now(), restored_by=$3
                WHERE company_id=$1 AND snapshot_id=$2 AND status='active'
                RETURNING snapshot_id, company_id, workspace_slug, task_id, run_id,
                          phase_boundary, repository_generation, workspace_generation,
                          content_digest, artifact_key, backend, vcs_commit_id,
                          vcs_change_id, status, created_at, restored_at, restored_by"#,
        )
        .bind(self.point.company_id)
        .bind(self.point.snapshot_id)
        .bind(actor.trim())
        .fetch_optional(&mut *self.transaction)
        .await?
        .ok_or(VcsRewindRestoreError::AlreadyRestored)?;
        let evidence = serde_json::json!({
            "schema": "hsm.company_os.vcs_rewind_event.v1",
            "phase_boundary": point.phase_boundary,
            "repository_generation": point.repository_generation,
            "workspace_generation": point.workspace_generation,
            "content_digest": point.content_digest,
            "artifact_key": point.artifact_key,
        });
        sqlx::query(
            "INSERT INTO company_vcs_rewind_events (company_id,snapshot_id,event,evidence) VALUES ($1,$2,'restore_completed',$3)",
        )
        .bind(point.company_id)
        .bind(point.snapshot_id)
        .bind(sqlx::types::Json(&evidence))
        .execute(&mut *self.transaction)
        .await?;
        sqlx::query(
            r#"INSERT INTO governance_events
                 (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES ($1,$2,'vcs_rewind_restore','vcs_rewind_point',$3,$4,'warning','system')"#,
        )
        .bind(point.company_id)
        .bind(actor.trim())
        .bind(point.snapshot_id.to_string())
        .bind(sqlx::types::Json(&evidence))
        .execute(&mut *self.transaction)
        .await?;
        self.transaction.commit().await?;
        Ok(point)
    }
}

pub async fn authorize_vcs_rewind_restore<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    snapshot_id: Uuid,
    capability: &VcsWorkspaceMutationCapability,
) -> Result<AuthorizedVcsRewindRestore<'a>, VcsRewindRestoreError> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(company_id.to_string())
        .bind(snapshot_id.to_string())
        .execute(&mut *transaction)
        .await?;
    let row = sqlx::query_as::<_, VcsRewindRestoreRow>(
        r#"SELECT p.snapshot_id, p.company_id, p.workspace_slug, p.task_id, p.run_id,
                  p.phase_boundary, p.repository_generation, p.workspace_generation,
                  p.content_digest, p.artifact_key, p.backend, p.vcs_commit_id,
                  p.vcs_change_id, p.status, p.created_at, p.restored_at, p.restored_by,
                  i.repository_id, i.agent_id
             FROM company_vcs_rewind_points p
             JOIN company_vcs_workspace_intents i
               ON i.company_id=p.company_id AND i.workspace_slug=p.workspace_slug
            WHERE p.company_id=$1 AND p.snapshot_id=$2
            FOR UPDATE OF p, i"#,
    )
    .bind(company_id)
    .bind(snapshot_id)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(row) = row else {
        return Err(VcsRewindRestoreError::NotFound);
    };
    let (point, repository_id, agent_id) = row.into_parts();
    if point.status != "active" {
        return Err(VcsRewindRestoreError::AlreadyRestored);
    }
    let current_generation: Option<(i64, i64)> = sqlx::query_as(
        r#"SELECT repository_generation, generation
             FROM company_vcs_workspace_intents
            WHERE company_id=$1 AND workspace_slug=$2 AND task_id=$3 AND run_id=$4
              AND backend=$5 AND state='completed'"#,
    )
    .bind(company_id)
    .bind(&point.workspace_slug)
    .bind(point.task_id)
    .bind(point.run_id)
    .bind(&point.backend)
    .fetch_optional(&mut *transaction)
    .await?;
    if current_generation != Some((point.repository_generation, point.workspace_generation)) {
        return Err(VcsRewindRestoreError::GenerationDrift);
    }
    sqlx::query(
        r#"SELECT company_vcs_workspace_assert_capability(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(capability.as_str())
    .bind(company_id)
    .bind(repository_id)
    .bind(point.repository_generation)
    .bind(point.task_id)
    .bind(point.run_id)
    .bind(&agent_id)
    .bind(point.workspace_generation)
    .bind(&point.backend)
    .bind(&point.workspace_slug)
    .execute(&mut *transaction)
    .await?;
    let active_leases: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_os_agent_file_leases
            WHERE company_id=$1 AND released_at IS NULL AND expires_at > now()
              AND (run_id=$2 OR task_id=$3)"#,
    )
    .bind(company_id)
    .bind(point.run_id)
    .bind(point.task_id)
    .fetch_one(&mut *transaction)
    .await?;
    if active_leases > 0 {
        let evidence = serde_json::json!({
            "schema": "hsm.company_os.vcs_rewind_event.v1",
            "active_lease_count": active_leases,
        });
        sqlx::query(
            "INSERT INTO company_vcs_rewind_events (company_id,snapshot_id,event,reason_code,evidence) VALUES ($1,$2,'restore_refused','active_leases',$3)",
        )
        .bind(company_id)
        .bind(snapshot_id)
        .bind(sqlx::types::Json(evidence))
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        return Err(VcsRewindRestoreError::ActiveLeases(active_leases));
    }
    Ok(AuthorizedVcsRewindRestore { transaction, point })
}

pub async fn load_authorized_vcs_repository(
    pool: &PgPool,
    company_id: Uuid,
    repository_id: Uuid,
    backend: &str,
) -> Result<AuthorizedVcsRepository, sqlx::Error> {
    let row = sqlx::query_as::<_, (String, String, i64, i64, i64)>(
        r#"SELECT canonical_root, backend, root_device, root_inode, generation
           FROM company_vcs_repositories
           WHERE company_id=$1 AND repository_id=$2
             AND backend=$3 AND status='active'"#,
    )
    .bind(company_id)
    .bind(repository_id)
    .bind(backend)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        sqlx::Error::Protocol("Company OS VCS repository is not registered and active".to_string())
    })?;
    Ok(AuthorizedVcsRepository {
        canonical_root: row.0,
        backend: row.1,
        root_device: row.2,
        root_inode: row.3,
        generation: row.4,
    })
}

pub fn parse_jj_workspace_registry(output: &str) -> Result<Vec<JjWorkspaceRegistryRecord>, String> {
    let mut records = Vec::new();
    for encoded in output.split_terminator('\0') {
        let fields = encoded.split('\t').collect::<Vec<_>>();
        if fields.len() != 3
            || fields.iter().any(|value| value.is_empty())
            || fields
                .iter()
                .any(|value| value.chars().any(|character| character.is_control()))
            || !Path::new(fields[1]).is_absolute()
        {
            return Err(format!(
                "Jujutsu workspace registry record is invalid: {}",
                encoded.escape_debug()
            ));
        }
        if records
            .iter()
            .any(|record: &JjWorkspaceRegistryRecord| record.name == fields[0])
        {
            return Err("Jujutsu workspace registry contains a duplicate name".to_string());
        }
        records.push(JjWorkspaceRegistryRecord {
            name: fields[0].to_string(),
            root: fields[1].to_string(),
            working_copy_commit_id: fields[2].to_string(),
        });
    }
    Ok(records)
}

fn validate_request(request: &VcsWorkspaceIntentRequest) -> Result<(), sqlx::Error> {
    let required = [
        request.backend.as_str(),
        request.agent_id.as_str(),
        request.workspace_slug.as_str(),
        request.source_root.as_str(),
        request.target_root.as_str(),
        request.repo_store.as_str(),
    ];
    let git_shape = matches!(
        (
            &request.git_target,
            request.git_target_device,
            request.git_target_inode
        ),
        (None, None, None) | (Some(_), Some(_), Some(_))
    );
    if required.iter().any(|value| value.trim().is_empty())
        || request.generation < 0
        || request.repository_generation <= 0
        || request.repository_root_device < 0
        || request.repository_root_inode <= 0
        || !matches!(request.backend.as_str(), "git" | "jujutsu")
        || request.repo_store_device < 0
        || request.repo_store_inode <= 0
        || !git_shape
    {
        return Err(sqlx::Error::Protocol(
            "invalid Company OS VCS workspace intent".to_string(),
        ));
    }
    Ok(())
}

async fn ensure_vcs_workspace_intent(
    pool: &PgPool,
    request: &VcsWorkspaceIntentRequest,
) -> Result<(), sqlx::Error> {
    validate_request(request)?;
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(&request.workspace_slug)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        r#"SELECT company_vcs_workspace_ensure_intent(
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)"#,
    )
    .bind(request.company_id)
    .bind(&request.workspace_slug)
    .bind(request.repository_id)
    .bind(request.repository_generation)
    .bind(request.repository_root_device)
    .bind(request.repository_root_inode)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(&request.agent_id)
    .bind(request.generation)
    .bind(&request.backend)
    .bind(&request.source_root)
    .bind(&request.target_root)
    .bind(&request.repo_store)
    .bind(request.repo_store_device)
    .bind(request.repo_store_inode)
    .bind(&request.git_target)
    .bind(request.git_target_device)
    .bind(request.git_target_inode)
    .bind(request.mutation_capability.as_str())
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

pub async fn begin_vcs_workspace_intent<'a>(
    pool: &'a PgPool,
    request: &VcsWorkspaceIntentRequest,
) -> Result<Transaction<'a, Postgres>, sqlx::Error> {
    ensure_vcs_workspace_intent(pool, request).await?;
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(&request.workspace_slug)
        .execute(&mut *transaction)
        .await?;
    let repository_authorized: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
             SELECT 1 FROM company_vcs_repositories
             WHERE company_id=$1 AND repository_id=$2 AND generation=$3
               AND canonical_root=$4 AND backend=$5
               AND root_device=$6 AND root_inode=$7 AND status='active'
             FOR SHARE
           )"#,
    )
    .bind(request.company_id)
    .bind(request.repository_id)
    .bind(request.repository_generation)
    .bind(&request.source_root)
    .bind(&request.backend)
    .bind(request.repository_root_device)
    .bind(request.repository_root_inode)
    .fetch_one(&mut *transaction)
    .await?;
    if !repository_authorized {
        return Err(sqlx::Error::Protocol(
            "Company OS VCS repository authorization changed before operation".to_string(),
        ));
    }
    let exact: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
             SELECT 1 FROM company_vcs_workspace_intents
             WHERE company_id=$1 AND workspace_slug=$2
               AND repository_id=$3 AND repository_generation=$4
               AND repository_root_device=$5 AND repository_root_inode=$6
               AND backend=$7 AND task_id=$8 AND run_id=$9
               AND agent_id=$10 AND generation=$11
               AND source_root=$12 AND target_root=$13 AND repo_store=$14
               AND repo_store_device=$15 AND repo_store_inode=$16
               AND git_target IS NOT DISTINCT FROM $17
               AND git_target_device IS NOT DISTINCT FROM $18
               AND git_target_inode IS NOT DISTINCT FROM $19
             FOR UPDATE
           )"#,
    )
    .bind(request.company_id)
    .bind(&request.workspace_slug)
    .bind(request.repository_id)
    .bind(request.repository_generation)
    .bind(request.repository_root_device)
    .bind(request.repository_root_inode)
    .bind(&request.backend)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(&request.agent_id)
    .bind(request.generation)
    .bind(&request.source_root)
    .bind(&request.target_root)
    .bind(&request.repo_store)
    .bind(request.repo_store_device)
    .bind(request.repo_store_inode)
    .bind(&request.git_target)
    .bind(request.git_target_device)
    .bind(request.git_target_inode)
    .fetch_one(&mut *transaction)
    .await?;
    if !exact {
        return Err(sqlx::Error::Protocol(
            "Company OS VCS workspace intent changed before operation".to_string(),
        ));
    }
    Ok(transaction)
}

pub async fn record_vcs_workspace_registry(
    transaction: &mut Transaction<'_, Postgres>,
    request: &VcsWorkspaceIntentRequest,
    registry: &JjWorkspaceRegistryRecord,
) -> Result<(), sqlx::Error> {
    if registry.name != request.workspace_slug
        || registry.root != request.target_root
        || registry.working_copy_commit_id.trim().is_empty()
        || registry
            .working_copy_commit_id
            .chars()
            .any(char::is_control)
    {
        return Err(sqlx::Error::Protocol(
            "Jujutsu registry evidence does not match the authenticated workspace intent"
                .to_string(),
        ));
    }
    sqlx::query("SELECT company_vcs_workspace_record_registry($1,$2,$3,$4,$5,$6)")
        .bind(request.company_id)
        .bind(&request.workspace_slug)
        .bind(&registry.name)
        .bind(&registry.root)
        .bind(&registry.working_copy_commit_id)
        .bind(request.mutation_capability.as_str())
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub async fn load_vcs_workspace_intent(
    transaction: &mut Transaction<'_, Postgres>,
    request: &VcsWorkspaceIntentRequest,
) -> Result<VcsWorkspaceIntentSnapshot, sqlx::Error> {
    let row = sqlx::query_as::<_, (String, Option<String>, Option<String>, Option<String>)>(
        r#"SELECT state, registry_name, registry_root, working_copy_commit_id
           FROM company_vcs_workspace_intents
           WHERE company_id=$1 AND workspace_slug=$2
           FOR UPDATE"#,
    )
    .bind(request.company_id)
    .bind(&request.workspace_slug)
    .fetch_one(&mut **transaction)
    .await?;
    let registry = match (row.1, row.2, row.3) {
        (None, None, None) => None,
        (Some(name), Some(root), Some(working_copy_commit_id)) => Some(JjWorkspaceRegistryRecord {
            name,
            root,
            working_copy_commit_id,
        }),
        _ => {
            return Err(sqlx::Error::Protocol(
                "Company OS VCS registry evidence has an invalid shape".to_string(),
            ));
        }
    };
    Ok(VcsWorkspaceIntentSnapshot {
        state: row.0,
        registry,
    })
}

pub async fn mark_vcs_workspace_reconciliation(
    transaction: &mut Transaction<'_, Postgres>,
    request: &VcsWorkspaceIntentRequest,
    error_class: &str,
) -> Result<(), sqlx::Error> {
    if error_class.is_empty()
        || error_class.len() > 128
        || error_class.chars().any(char::is_control)
    {
        return Err(sqlx::Error::Protocol(
            "invalid VCS reconciliation error class".to_string(),
        ));
    }
    sqlx::query("SELECT company_vcs_workspace_mark_reconciliation($1,$2,$3,$4)")
        .bind(request.company_id)
        .bind(&request.workspace_slug)
        .bind(error_class)
        .bind(request.mutation_capability.as_str())
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub async fn persist_vcs_workspace_reconciliation(
    pool: &PgPool,
    request: &VcsWorkspaceIntentRequest,
    error_class: &str,
) -> Result<(), sqlx::Error> {
    let mut transaction = begin_vcs_workspace_intent(pool, request).await?;
    mark_vcs_workspace_reconciliation(&mut transaction, request, error_class).await?;
    transaction.commit().await
}

pub async fn mark_completed_vcs_workspace_drift(
    transaction: &mut Transaction<'_, Postgres>,
    request: &VcsWorkspaceIntentRequest,
    error_class: &str,
) -> Result<(), sqlx::Error> {
    if error_class.is_empty()
        || error_class.len() > 128
        || error_class.chars().any(char::is_control)
    {
        return Err(sqlx::Error::Protocol(
            "invalid completed VCS drift error class".to_string(),
        ));
    }
    sqlx::query("SELECT company_vcs_workspace_mark_completed_drift($1,$2,$3,$4)")
        .bind(request.company_id)
        .bind(&request.workspace_slug)
        .bind(error_class)
        .bind(request.mutation_capability.as_str())
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub async fn complete_vcs_workspace_intent(
    transaction: &mut Transaction<'_, Postgres>,
    request: &VcsWorkspaceIntentRequest,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_vcs_workspace_complete($1,$2,$3,$4)")
        .bind(request.company_id)
        .bind(&request.workspace_slug)
        .bind(&request.target_root)
        .bind(request.mutation_capability.as_str())
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;
    use uuid::Uuid;

    #[test]
    fn mutation_capability_is_validated_and_debug_redacted() {
        assert!(VcsWorkspaceMutationCapability::from_bearer_hash("not-a-hash").is_err());
        let bearer_hash = "a".repeat(64);
        let capability = VcsWorkspaceMutationCapability::from_bearer_hash(&bearer_hash).unwrap();
        let debug = format!("{capability:?}");
        assert!(!debug.contains(&bearer_hash));
        assert!(debug.contains("REDACTED"));
    }

    async fn seed_company_task_run(pool: &PgPool, marker: &str) -> (Uuid, Uuid, Uuid) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(marker)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'VCS task', 1) RETURNING id"#,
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
        (company_id, task_id, run_id)
    }

    fn request(company_id: Uuid, task_id: Uuid, run_id: Uuid) -> VcsWorkspaceIntentRequest {
        VcsWorkspaceIntentRequest {
            mutation_capability: VcsWorkspaceMutationCapability::from_bearer_hash(&"a".repeat(64))
                .unwrap(),
            company_id,
            repository_id: Uuid::new_v4(),
            repository_generation: 1,
            repository_root_device: 42,
            repository_root_inode: 98,
            backend: "jujutsu".to_string(),
            task_id,
            run_id,
            agent_id: "agent-a".to_string(),
            generation: 3,
            workspace_slug: "workspace-0123456789abcdef0123456789abcdef".to_string(),
            source_root: "/owned/source".to_string(),
            target_root: "/owned/workspaces/workspace-0123456789abcdef0123456789abcdef".to_string(),
            repo_store: "/owned/source/.jj/repo".to_string(),
            repo_store_device: 42,
            repo_store_inode: 99,
            git_target: Some("/owned/source/.git".to_string()),
            git_target_device: Some(42),
            git_target_inode: Some(100),
        }
    }

    async fn register_request_repository_without_capability(
        pool: &PgPool,
        request: &VcsWorkspaceIntentRequest,
    ) {
        let mut transaction = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'jujutsu',$4,$5,$6)")
            .bind(request.company_id)
            .bind(request.repository_id)
            .bind(&request.source_root)
            .bind(request.repository_root_device)
            .bind(request.repository_root_inode)
            .bind(request.repository_generation)
            .execute(&mut *transaction)
            .await
            .unwrap();
        transaction.commit().await.unwrap();
    }

    async fn issue_request_capability(
        pool: &PgPool,
        request: &VcsWorkspaceIntentRequest,
    ) -> Result<(), sqlx::Error> {
        let mut transaction = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *transaction)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,now() + interval '1 hour')"#,
        )
        .bind(request.mutation_capability.as_str())
        .bind(request.company_id)
        .bind(request.repository_id)
        .bind(request.repository_generation)
        .bind(request.task_id)
        .bind(request.run_id)
        .bind(&request.agent_id)
        .bind(request.generation)
        .bind(&request.backend)
        .bind(&request.workspace_slug)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await
    }

    async fn register_request_repository(pool: &PgPool, request: &VcsWorkspaceIntentRequest) {
        register_request_repository_without_capability(pool, request).await;
        issue_request_capability(pool, request).await.unwrap();
    }

    async fn complete_request_workspace(pool: &PgPool, request: &VcsWorkspaceIntentRequest) {
        let mut transaction = begin_vcs_workspace_intent(pool, request).await.unwrap();
        record_vcs_workspace_registry(
            &mut transaction,
            request,
            &JjWorkspaceRegistryRecord {
                name: request.workspace_slug.clone(),
                root: request.target_root.clone(),
                working_copy_commit_id: "abc123".to_string(),
            },
        )
        .await
        .unwrap();
        complete_vcs_workspace_intent(&mut transaction, request)
            .await
            .unwrap();
        transaction.commit().await.unwrap();
    }

    fn rewind_snapshot(phase_boundary: VcsRewindPhaseBoundary) -> BrokerProducedRewindSnapshot {
        let snapshot_id = Uuid::new_v4();
        BrokerProducedRewindSnapshot {
            snapshot_id,
            phase_boundary,
            content_digest: "d".repeat(64),
            artifact_key: format!("rewind-{}", snapshot_id.simple()),
            vcs_commit_id: "e".repeat(40),
            vcs_change_id: Some("change-a".to_string()),
        }
    }

    #[test]
    fn registry_parser_requires_exact_name_root_and_commit_tuple() {
        let records = parse_jj_workspace_registry(
            "workspace-a\t/owned/a\tabc123\0workspace-b\t/owned/b\tdef456\0",
        )
        .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].name, "workspace-a");
        assert_eq!(records[0].root, "/owned/a");
        assert_eq!(records[0].working_copy_commit_id, "abc123");
        assert!(parse_jj_workspace_registry("workspace-a\t/owned/a\0").is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_binds_intent_to_company_task_run_and_appends_evidence(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_company_task_run(&pool, "vcs-intent-ledger").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;

        let mut transaction = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        let mismatched = record_vcs_workspace_registry(
            &mut transaction,
            &request,
            &JjWorkspaceRegistryRecord {
                name: request.workspace_slug.clone(),
                root: "/owned/wrong-root".to_string(),
                working_copy_commit_id: "abc123".to_string(),
            },
        )
        .await;
        assert!(
            mismatched.is_err(),
            "registry evidence must exactly match the authenticated target root"
        );
        record_vcs_workspace_registry(
            &mut transaction,
            &request,
            &JjWorkspaceRegistryRecord {
                name: request.workspace_slug.clone(),
                root: request.target_root.clone(),
                working_copy_commit_id: "abc123".to_string(),
            },
        )
        .await
        .unwrap();
        complete_vcs_workspace_intent(&mut transaction, &request)
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intent_events WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, "completed");
        assert_eq!(events, 3);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rewind_restore_after_failed_execute_emits_exact_governance_receipt(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-rewind-failed-execute").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        complete_request_workspace(&pool, &request).await;
        let snapshot = rewind_snapshot(VcsRewindPhaseBoundary::Execute);
        let recorded = record_vcs_rewind_point(&pool, &request, &snapshot)
            .await
            .unwrap();

        let restore = authorize_vcs_rewind_restore(
            &pool,
            company_id,
            recorded.snapshot_id,
            &request.mutation_capability,
        )
        .await
        .unwrap();
        let restored = restore
            .complete("repair-controller", &recorded.content_digest)
            .await
            .unwrap();
        assert_eq!(restored.status, "restored");

        let receipt: serde_json::Value = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='vcs_rewind_restore' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(recorded.snapshot_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipt["schema"], "hsm.company_os.vcs_rewind_event.v1");
        assert_eq!(receipt["phase_boundary"], "execute");
        assert_eq!(receipt["workspace_generation"], request.generation);
        assert_eq!(receipt["content_digest"], recorded.content_digest);
        assert_eq!(receipt["artifact_key"], recorded.artifact_key);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rewind_restore_fails_closed_on_generation_drift(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-rewind-generation-drift").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        complete_request_workspace(&pool, &request).await;
        let snapshot = rewind_snapshot(VcsRewindPhaseBoundary::Execute);
        let recorded = record_vcs_rewind_point(&pool, &request, &snapshot)
            .await
            .unwrap();
        let mut drift = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        mark_completed_vcs_workspace_drift(&mut drift, &request, "workspace_generation_replaced")
            .await
            .unwrap();
        drift.commit().await.unwrap();

        let error = authorize_vcs_rewind_restore(
            &pool,
            company_id,
            recorded.snapshot_id,
            &request.mutation_capability,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, VcsRewindRestoreError::GenerationDrift));
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='vcs_rewind_restore'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 0, "drift refusal must not claim a restore");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rewind_restore_reports_active_shared_workspace_leases(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-rewind-active-lease").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        complete_request_workspace(&pool, &request).await;
        let snapshot = rewind_snapshot(VcsRewindPhaseBoundary::Frame);
        let recorded = record_vcs_rewind_point(&pool, &request, &snapshot)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO company_os_agent_file_leases
                 (company_id,task_id,run_id,agent_id,path,path_key,mode,fence,generation,expires_at)
               VALUES ($1,$2,$3,'other-agent','src/lib.rs','src/lib.rs','exclusive',$4,1,now()+interval '1 hour')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(format!("fence-{}", Uuid::new_v4()))
        .execute(&pool)
        .await
        .unwrap();

        let error = authorize_vcs_rewind_restore(
            &pool,
            company_id,
            recorded.snapshot_id,
            &request.mutation_capability,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, VcsRewindRestoreError::ActiveLeases(1)));
        let refusal: (String, serde_json::Value) = sqlx::query_as(
            "SELECT reason_code, evidence FROM company_vcs_rewind_events WHERE snapshot_id=$1 AND event='restore_refused'",
        )
        .bind(recorded.snapshot_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(refusal.0, "active_leases");
        assert_eq!(refusal.1["active_lease_count"], 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn completed_workspace_drift_preserves_completion_evidence(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-completed-drift").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        let registry = JjWorkspaceRegistryRecord {
            name: request.workspace_slug.clone(),
            root: request.target_root.clone(),
            working_copy_commit_id: "abc123".to_string(),
        };
        let mut transaction = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        record_vcs_workspace_registry(&mut transaction, &request, &registry)
            .await
            .unwrap();
        complete_vcs_workspace_intent(&mut transaction, &request)
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        let mut drift = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        mark_completed_vcs_workspace_drift(
            &mut drift,
            &request,
            "registered_workspace_root_missing",
        )
        .await
        .unwrap();
        drift.commit().await.unwrap();

        let row = sqlx::query_as::<_, (String, bool)>(
            "SELECT state, completed_at IS NOT NULL FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row, ("completed_drift".to_string(), true));
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_workspace_intent_events WHERE company_id=$1 AND workspace_slug=$2 AND kind='completed_drift_detected' AND error_class='registered_workspace_root_missing'",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_cross_company_task_and_run_identity(pool: PgPool) {
        let (company_a, _, _) = seed_company_task_run(&pool, "vcs-intent-a").await;
        let (_, foreign_task, foreign_run) = seed_company_task_run(&pool, "vcs-intent-b").await;
        let request = request(company_a, foreign_task, foreign_run);
        register_request_repository_without_capability(&pool, &request).await;

        assert!(issue_request_capability(&pool, &request).await.is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_run_owned_by_another_task_in_same_company(pool: PgPool) {
        let (company_id, _, run_id) =
            seed_company_task_run(&pool, "vcs-intent-same-company-run").await;
        let other_task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'Other task', 2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let request = request(company_id, other_task_id, run_id);
        register_request_repository_without_capability(&pool, &request).await;

        assert!(issue_request_capability(&pool, &request).await.is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_serializes_the_complete_workspace_transaction(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_company_task_run(&pool, "vcs-intent-lock").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        let first = begin_vcs_workspace_intent(&pool, &request).await.unwrap();

        let blocked = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            begin_vcs_workspace_intent(&pool, &request),
        )
        .await;
        assert!(
            blocked.is_err(),
            "second transaction must wait for the first"
        );

        first.commit().await.unwrap();
        let second = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        second.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn durable_intent_survives_operation_transaction_rollback(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_company_task_run(&pool, "vcs-intent-crash").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;

        let transaction = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        transaction.rollback().await.unwrap();

        let state: Option<String> = sqlx::query_scalar(
            "SELECT state FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_optional(&pool)
        .await
        .unwrap();
        assert_eq!(state.as_deref(), Some("pending"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_mutation_of_intent_identity_and_nonce(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-intent-immutable").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        begin_vcs_workspace_intent(&pool, &request)
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();

        let changed = sqlx::query(
            "UPDATE company_vcs_workspace_intents SET agent_id='attacker', operation_nonce=gen_random_uuid() WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .execute(&pool)
        .await;

        assert!(
            changed.is_err(),
            "intent identity and nonce must be immutable"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_illegal_state_transition(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-intent-transition").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        begin_vcs_workspace_intent(&pool, &request)
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();

        let changed = sqlx::query(
            "UPDATE company_vcs_workspace_intents SET state='completed', completed_at=now() WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .execute(&pool)
        .await;

        assert!(
            changed.is_err(),
            "pending must not transition directly to completed"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_created_state_without_registry_evidence(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-created-without-evidence").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        begin_vcs_workspace_intent(&pool, &request)
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();

        let changed = sqlx::query(
            "UPDATE company_vcs_workspace_intents SET state='created' WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .execute(&pool)
        .await;

        assert!(
            changed.is_err(),
            "created state requires exact registry evidence"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_registry_evidence_rewrite_after_observation(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-registry-evidence-immutable").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        let registry = JjWorkspaceRegistryRecord {
            name: request.workspace_slug.clone(),
            root: request.target_root.clone(),
            working_copy_commit_id: "abc123".to_string(),
        };
        let mut transaction = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        record_vcs_workspace_registry(&mut transaction, &request, &registry)
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        let changed = sqlx::query(
            "UPDATE company_vcs_workspace_intents SET working_copy_commit_id='forged' WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .execute(&pool)
        .await;

        assert!(
            changed.is_err(),
            "observed registry evidence must be immutable"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_event_nonce_not_bound_to_parent_intent(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-intent-event-nonce").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        begin_vcs_workspace_intent(&pool, &request)
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();

        let inserted = sqlx::query(
            r#"INSERT INTO company_vcs_workspace_intent_events
               (company_id, workspace_slug, sequence, operation_nonce, kind)
               VALUES ($1, $2, 99, gen_random_uuid(), 'reconciliation_required')"#,
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .execute(&pool)
        .await;

        assert!(
            inserted.is_err(),
            "event nonce must equal its parent intent nonce"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_direct_well_formed_event_insertion(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-direct-event-forgery").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        begin_vcs_workspace_intent(&pool, &request)
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();

        let operation_nonce: Uuid = sqlx::query_scalar(
            "SELECT operation_nonce FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        let inserted = sqlx::query(
            r#"INSERT INTO company_vcs_workspace_intent_events
               (company_id, workspace_slug, sequence, operation_nonce, kind, evidence)
               VALUES ($1, $2, 99, $3, 'reconciliation_required',
                       '{"schema":"forged"}'::jsonb)"#,
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .bind(operation_nonce)
        .execute(&pool)
        .await;

        assert!(
            inserted.is_err(),
            "runtime callers must not be able to forge a well-formed ledger event"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_definer_api_cannot_replace_observed_registry_after_reconciliation(
        pool: PgPool,
    ) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-definer-registry-forgery").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        let registry = JjWorkspaceRegistryRecord {
            name: request.workspace_slug.clone(),
            root: request.target_root.clone(),
            working_copy_commit_id: "trusted-head".to_string(),
        };
        let mut transaction = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        record_vcs_workspace_registry(&mut transaction, &request, &registry)
            .await
            .unwrap();
        mark_vcs_workspace_reconciliation(&mut transaction, &request, "inspection_failed")
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        let forged = sqlx::query("SELECT company_vcs_workspace_record_registry($1,$2,$3,$4,$5)")
            .bind(company_id)
            .bind(&request.workspace_slug)
            .bind(&request.workspace_slug)
            .bind(&request.target_root)
            .bind("forged-head")
            .execute(&pool)
            .await;

        assert!(
            forged.is_err(),
            "the granted definer API must not replace registry evidence after observation"
        );
        let row = sqlx::query_as::<_, (String, String)>(
            "SELECT state, working_copy_commit_id FROM company_vcs_workspace_intents WHERE company_id=$1 AND workspace_slug=$2",
        )
        .bind(company_id)
        .bind(&request.workspace_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            row,
            (
                "reconciliation_required".to_string(),
                "trusted-head".to_string()
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn repository_authority_rejects_direct_runtime_registration(pool: PgPool) {
        let (company_id, _, _) =
            seed_company_task_run(&pool, "vcs-direct-repository-forgery").await;
        let forged = sqlx::query(
            r#"INSERT INTO company_vcs_repositories
               (company_id, repository_id, canonical_root, backend,
                root_device, root_inode, generation, status)
               VALUES ($1,$2,'/forged/repository','git',42,999,1,'active')"#,
        )
        .bind(company_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await;

        assert!(
            forged.is_err(),
            "runtime callers must not be able to mint repository authority with direct DML"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_unissued_mutation_capability(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-unissued-capability").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository_without_capability(&pool, &request).await;

        let result = begin_vcs_workspace_intent(&pool, &request).await;
        assert!(
            result.is_err(),
            "a syntactically valid but unissued bearer hash must not mutate the ledger"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ledger_rejects_foreign_capability_after_intent_creation(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-foreign-capability").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        let mut transaction = begin_vcs_workspace_intent(&pool, &request).await.unwrap();
        let mut foreign = request.clone();
        foreign.mutation_capability =
            VcsWorkspaceMutationCapability::from_bearer_hash(&"c".repeat(64)).unwrap();

        let result = record_vcs_workspace_registry(
            &mut transaction,
            &foreign,
            &JjWorkspaceRegistryRecord {
                name: request.workspace_slug.clone(),
                root: request.target_root.clone(),
                working_copy_commit_id: "forged-head".to_string(),
            },
        )
        .await;
        assert!(
            result.is_err(),
            "a foreign bearer must not mutate an already-created intent transaction"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoked_capability_cannot_continue_an_existing_intent(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_company_task_run(&pool, "vcs-revoked-capability").await;
        let request = request(company_id, task_id, run_id);
        register_request_repository(&pool, &request).await;
        begin_vcs_workspace_intent(&pool, &request)
            .await
            .unwrap()
            .commit()
            .await
            .unwrap();

        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_workspace_admin_revoke_capability($1,$2)")
            .bind(request.mutation_capability.as_str())
            .bind(company_id)
            .execute(&mut *admin)
            .await
            .unwrap();
        admin.commit().await.unwrap();

        let result = begin_vcs_workspace_intent(&pool, &request).await;
        assert!(
            result.is_err(),
            "revocation must stop retries and all later ledger mutations"
        );
    }
}
