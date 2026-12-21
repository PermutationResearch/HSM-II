//! Durable store for governed diff-review annotations (bead `hsm-fle`,
//! Task 21B persistence arc).
//!
//! Binding and fail-closed revalidation live in
//! [`super::governed_diff_review`], which is pure. This module is the thin
//! durable half: it persists an already-BOUND [`GovernedAnnotation`], so a
//! comment can only reach the table after it passed provenance, range,
//! collision-safety and bounds checks. There is deliberately no
//! "persist arbitrary text" entry point.
//!
//! Properties this layer owns:
//!
//! - **Bounded scope on every row.** company/task/run/attempt/agent/bead are
//!   stored, and reads are tenant-filtered. Nothing here is global.
//! - **Explicit idempotency.** A bounded, tenant-scoped idempotency key returns
//!   the original annotation only when the complete redacted request matches;
//!   reusing the key for a changed request fails closed.
//! - **Redacted body.** Secret-shaped content is removed before persistence and
//!   before idempotency comparison.
//! - **Atomic authored receipts.** Each new draft and draft-to-submitted
//!   transition commits with an explicit system-origin `governance_events`
//!   row. A receipt failure rolls the annotation mutation back.
//! - **No authority.** Persisting or reading an annotation grants nothing.
//!   Draft/submitted describes annotation delivery readiness only; neither
//!   state is an approval or a capability.

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use hsm_hashline::AnchorRef;
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::agent_channel::{acknowledge_tx, send_message_tx, EnvelopeScope};
#[cfg(test)]
use super::agent_channel::{wait_for_test_barrier, MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER};
use super::agent_file_leases::active_lease_tx;
use super::governed_diff_review::{
    file_lease_fence_digest, AnnotationRefusal, GovernedAnnotation, ReviewProvenance, ReviewScope,
};
use super::work_package_governance::redact_secret_text;

const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;

/// Inert annotation delivery lifecycle. Neither variant conveys approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationLifecycle {
    Draft,
    Submitted,
}

/// Canonical coordination state derived from the linked channel message and
/// the intended recipient's append-only acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnnotationDelivery {
    NotDelivered,
    Delivered {
        channel_id: Uuid,
        message_id: Uuid,
        recipient: String,
        idempotency_key: String,
    },
    Acknowledged {
        channel_id: Uuid,
        message_id: Uuid,
        recipient: String,
        idempotency_key: String,
    },
}

impl AnnotationLifecycle {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "draft" => Ok(Self::Draft),
            "submitted" => Ok(Self::Submitted),
            other => Err(anyhow!("unknown review annotation lifecycle {other:?}")),
        }
    }
}

/// One stored annotation, as read back for a reviewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAnnotation {
    pub id: Uuid,
    pub review_artifact_id: Option<Uuid>,
    pub idempotency_key: String,
    pub principal: String,
    pub lifecycle: AnnotationLifecycle,
    pub submission_idempotency_key: Option<String>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub delivery: AnnotationDelivery,
    pub delivered_at: Option<DateTime<Utc>>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    /// Complete stored provenance and anchors, suitable for fail-closed
    /// [`super::governed_diff_review::revalidate`] after reload.
    pub annotation: GovernedAnnotation,
}

/// Outcome of a persist: whether this call created the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistOutcome {
    pub id: Uuid,
    /// `false` when an identical annotation already existed (idempotent
    /// re-post). No second receipt is authored in that case.
    pub created: bool,
}

/// Outcome of an idempotent draft-to-submitted transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmitOutcome {
    pub id: Uuid,
    /// `false` when this exact submission request already completed.
    pub transitioned: bool,
}

/// Outcome of linking one submitted annotation to its canonical channel message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryOutcome {
    pub message_id: Uuid,
    /// `false` when this exact annotation delivery was already linked.
    pub delivered: bool,
}

#[derive(sqlx::FromRow)]
struct AnnotationRow {
    id: Uuid,
    review_artifact_id: Option<Uuid>,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    attempt_id: Option<Uuid>,
    agent_id: String,
    bead_id: Option<String>,
    workspace_generation: i64,
    file_lease_generation: i64,
    file_lease_fence_digest: String,
    backend: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    path: String,
    file_digest: String,
    start_line: i32,
    start_anchor: String,
    end_line: i32,
    end_anchor: String,
    body: String,
    idempotency_key: String,
    principal: String,
    lifecycle_state: String,
    submission_idempotency_key: Option<String>,
    submitted_at: Option<DateTime<Utc>>,
    delivery_channel_id: Option<Uuid>,
    delivery_message_id: Option<Uuid>,
    delivery_recipient: Option<String>,
    delivery_idempotency_key: Option<String>,
    delivered_at: Option<DateTime<Utc>>,
    delivery_acknowledged_at: Option<DateTime<Utc>>,
}

impl TryFrom<AnnotationRow> for StoredAnnotation {
    type Error = anyhow::Error;

    fn try_from(row: AnnotationRow) -> Result<Self> {
        let workspace_generation = u64::try_from(row.workspace_generation)
            .map_err(|_| anyhow!("stored review workspace generation is negative"))?;
        let file_lease_generation = u64::try_from(row.file_lease_generation)
            .map_err(|_| anyhow!("stored review file-lease generation is negative"))?;
        let start_line = u32::try_from(row.start_line)
            .map_err(|_| anyhow!("stored review start line is invalid"))?;
        let end_line = u32::try_from(row.end_line)
            .map_err(|_| anyhow!("stored review end line is invalid"))?;
        let scope = ReviewScope {
            company_id: row.company_id,
            task_id: row.task_id,
            run_id: row.run_id,
            attempt_id: row.attempt_id,
            agent_id: row.agent_id,
            bead_id: row.bead_id,
        };
        let provenance = ReviewProvenance {
            scope,
            workspace_generation,
            file_lease_generation,
            file_lease_fence_digest: row.file_lease_fence_digest,
            backend: row.backend,
            vcs_commit_id: row.vcs_commit_id,
            vcs_change_id: row.vcs_change_id,
            content_digest: row.file_digest.clone(),
        };
        let delivery = match (
            row.delivery_channel_id,
            row.delivery_message_id,
            row.delivery_recipient,
            row.delivery_idempotency_key,
        ) {
            (None, None, None, None) => AnnotationDelivery::NotDelivered,
            (Some(channel_id), Some(message_id), Some(recipient), Some(idempotency_key)) => {
                if row.delivery_acknowledged_at.is_some() {
                    AnnotationDelivery::Acknowledged {
                        channel_id,
                        message_id,
                        recipient,
                        idempotency_key,
                    }
                } else {
                    AnnotationDelivery::Delivered {
                        channel_id,
                        message_id,
                        recipient,
                        idempotency_key,
                    }
                }
            }
            _ => bail!("stored review annotation has an incomplete delivery binding"),
        };
        Ok(Self {
            id: row.id,
            review_artifact_id: row.review_artifact_id,
            idempotency_key: row.idempotency_key,
            principal: row.principal,
            lifecycle: AnnotationLifecycle::parse(&row.lifecycle_state)?,
            submission_idempotency_key: row.submission_idempotency_key,
            submitted_at: row.submitted_at,
            delivery,
            delivered_at: row.delivered_at,
            acknowledged_at: row.delivery_acknowledged_at,
            annotation: GovernedAnnotation {
                provenance,
                path: row.path,
                file_digest: row.file_digest,
                start: AnchorRef {
                    line: start_line,
                    anchor: row.start_anchor,
                },
                end: AnchorRef {
                    line: end_line,
                    anchor: row.end_anchor,
                },
                comment: row.body,
            },
        })
    }
}

fn validate_idempotency_key(key: &str) -> Result<&str> {
    if key.is_empty()
        || key.len() > MAX_IDEMPOTENCY_KEY_BYTES
        || !key.bytes().all(|byte| byte.is_ascii_graphic())
    {
        bail!("idempotency key must be 1..={MAX_IDEMPOTENCY_KEY_BYTES} visible ASCII bytes");
    }
    Ok(key)
}

fn validate_principal(principal: &str) -> Result<&str> {
    let principal = principal.trim();
    if principal.is_empty() || principal.len() > 256 {
        bail!("principal must be between 1 and 256 bytes");
    }
    Ok(principal)
}

fn normalized_annotation(annotation: &GovernedAnnotation) -> Result<GovernedAnnotation> {
    if annotation.file_digest != annotation.provenance.content_digest {
        bail!("annotation file digest does not match its bound provenance");
    }
    let mut normalized = annotation.clone();
    normalized.comment = redact_secret_text(&normalized.comment);
    if normalized.comment.trim().is_empty() || normalized.comment.len() > 8 * 1024 {
        bail!("redacted annotation body must be between 1 and 8192 bytes");
    }
    Ok(normalized)
}

async fn load_by_idempotency_key(
    pool: &PgPool,
    company_id: Uuid,
    idempotency_key: &str,
) -> Result<Option<StoredAnnotation>> {
    let row = sqlx::query_as::<_, AnnotationRow>(
        "SELECT r.id, r.review_artifact_id, r.company_id, r.task_id, r.run_id, r.attempt_id, r.agent_id, r.bead_id,
                r.workspace_generation, r.file_lease_generation, r.file_lease_fence_digest,
                r.backend, r.vcs_commit_id, r.vcs_change_id,
                r.path, r.file_digest, r.start_line, r.start_anchor, r.end_line, r.end_anchor,
                r.body, r.idempotency_key, r.principal, r.lifecycle_state,
                r.submission_idempotency_key, r.submitted_at,
                r.delivery_channel_id, r.delivery_message_id, r.delivery_recipient,
                r.delivery_idempotency_key, r.delivered_at,
                (SELECT a.acked_at FROM agent_channel_acks a
                 WHERE a.company_id=r.company_id
                   AND a.channel_id=r.delivery_channel_id
                   AND a.message_id=r.delivery_message_id
                   AND a.principal=r.delivery_recipient
                 LIMIT 1) AS delivery_acknowledged_at
         FROM company_os_review_annotations r
         WHERE r.company_id = $1 AND r.idempotency_key = $2",
    )
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(pool)
    .await?;
    row.map(TryInto::try_into).transpose()
}

/// Loads one exact annotation inside a tenant. This is inert readback only;
/// callers remain responsible for authenticating the author, intended
/// recipient, or a separately governed reviewer before returning it.
pub async fn get_annotation(
    pool: &PgPool,
    company_id: Uuid,
    annotation_id: Uuid,
) -> Result<Option<StoredAnnotation>> {
    let mut tx = pool.begin().await?;
    let annotation = get_annotation_tx(&mut tx, company_id, annotation_id).await?;
    tx.commit().await?;
    Ok(annotation)
}

pub(crate) async fn get_annotation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    annotation_id: Uuid,
) -> Result<Option<StoredAnnotation>> {
    let row = sqlx::query_as::<_, AnnotationRow>(
        "SELECT r.id, r.review_artifact_id, r.company_id, r.task_id, r.run_id, r.attempt_id, r.agent_id, r.bead_id,
                r.workspace_generation, r.file_lease_generation, r.file_lease_fence_digest,
                r.backend, r.vcs_commit_id, r.vcs_change_id,
                r.path, r.file_digest, r.start_line, r.start_anchor, r.end_line, r.end_anchor,
                r.body, r.idempotency_key, r.principal, r.lifecycle_state,
                r.submission_idempotency_key, r.submitted_at,
                r.delivery_channel_id, r.delivery_message_id, r.delivery_recipient,
                r.delivery_idempotency_key, r.delivered_at,
                (SELECT a.acked_at FROM agent_channel_acks a
                 WHERE a.company_id=r.company_id
                   AND a.channel_id=r.delivery_channel_id
                   AND a.message_id=r.delivery_message_id
                   AND a.principal=r.delivery_recipient
                 LIMIT 1) AS delivery_acknowledged_at
         FROM company_os_review_annotations r
         WHERE r.company_id=$1 AND r.id=$2",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(TryInto::try_into).transpose()
}

fn replay_matches(
    existing: &StoredAnnotation,
    review_artifact_id: Option<Uuid>,
    principal: &str,
    annotation: &GovernedAnnotation,
) -> bool {
    existing.review_artifact_id == review_artifact_id
        && existing.principal == principal
        && existing.annotation == *annotation
}

#[derive(Clone, Copy)]
enum PersistenceAuthority {
    LiveFileLease,
    ReviewArtifact { artifact_id: Uuid },
}

impl PersistenceAuthority {
    fn artifact_id(self) -> Option<Uuid> {
        match self {
            Self::LiveFileLease => None,
            Self::ReviewArtifact { artifact_id } => Some(artifact_id),
        }
    }
}

/// A live-lease revalidation outcome that separates infrastructure failures
/// (which the caller propagates as-is) from governed refusals (typed
/// [`AnnotationRefusal`] reconciliation evidence, uniform with the pure
/// `governed_diff_review` layer). Both roll the mutation back at the call site.
enum LeaseRevalidationError {
    /// A database error querying the live lease — not a governed refusal.
    Db(anyhow::Error),
    /// The reviewed content is no longer backed by the exact live lease.
    Refused(AnnotationRefusal),
}

impl From<LeaseRevalidationError> for anyhow::Error {
    fn from(error: LeaseRevalidationError) -> Self {
        match error {
            LeaseRevalidationError::Db(error) => error,
            // Governed refusals surface with their canonical typed Display, so
            // the caller's error path and any future reconciliation receipt
            // read the same reconciliation evidence the pure layer produces.
            LeaseRevalidationError::Refused(refusal) => anyhow::Error::new(refusal),
        }
    }
}

/// Live file-lease revalidation inside the caller's mutation transaction: the
/// reviewed worker must still hold the exact lease incarnation the annotation
/// was bound under. Fails closed with a typed [`AnnotationRefusal`] when the
/// lease is revoked/expired/released ([`AnnotationRefusal::RevokedCapability`])
/// or replaced (generation → [`AnnotationRefusal::LeaseGenerationDrift`], or
/// fence-fingerprint → [`AnnotationRefusal::LeaseFenceDrift`] — the ABA case).
/// Rows backfilled before lease binding carry the `legacy-unbound` sentinel,
/// which can never equal a live fingerprint, so they also fail closed here.
async fn revalidate_live_lease_tx(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    agent_id: &str,
    path: &str,
    bound_generation: u64,
    bound_fence_digest: &str,
) -> std::result::Result<(), LeaseRevalidationError> {
    let lease = active_lease_tx(conn, company_id, agent_id, path)
        .await
        .map_err(LeaseRevalidationError::Db)?
        .ok_or_else(|| {
            LeaseRevalidationError::Refused(AnnotationRefusal::RevokedCapability {
                agent_id: agent_id.to_owned(),
                path: path.to_owned(),
            })
        })?;
    let live_generation = u64::try_from(lease.generation).map_err(|_| {
        LeaseRevalidationError::Db(anyhow!("live file-lease generation is negative"))
    })?;
    if live_generation != bound_generation {
        return Err(LeaseRevalidationError::Refused(
            AnnotationRefusal::LeaseGenerationDrift {
                expected: bound_generation,
                actual: live_generation,
            },
        ));
    }
    let live_fence_digest = file_lease_fence_digest(&lease.fence);
    if live_fence_digest != bound_fence_digest {
        return Err(LeaseRevalidationError::Refused(
            AnnotationRefusal::LeaseFenceDrift {
                expected_digest: bound_fence_digest.to_owned(),
                actual_digest: live_fence_digest,
            },
        ));
    }
    Ok(())
}

async fn review_artifact_authorized_tx(
    conn: &mut sqlx::PgConnection,
    artifact_id: Uuid,
    annotation: &GovernedAnnotation,
) -> Result<bool> {
    let provenance = &annotation.provenance;
    let scope = &provenance.scope;
    let workspace_generation = i64::try_from(provenance.workspace_generation)
        .map_err(|_| anyhow!("workspace generation exceeds PostgreSQL BIGINT"))?;
    let file_lease_generation = i64::try_from(provenance.file_lease_generation)
        .map_err(|_| anyhow!("file-lease generation exceeds PostgreSQL BIGINT"))?;
    sqlx::query_scalar(
        "SELECT company_vcs_review_artifact_annotation_authorized(
             $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
    )
    .bind(scope.company_id)
    .bind(artifact_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(workspace_generation)
    .bind(&provenance.backend)
    .bind(&provenance.vcs_commit_id)
    .bind(provenance.vcs_change_id.as_deref())
    .bind(&annotation.path)
    .bind(&annotation.file_digest)
    .bind(&scope.agent_id)
    .bind(file_lease_generation)
    .bind(&provenance.file_lease_fence_digest)
    .fetch_one(conn)
    .await
    .map_err(Into::into)
}

enum AuthorityRevalidationError {
    Db(anyhow::Error),
    LeaseRefused(AnnotationRefusal),
    ArtifactRefused { artifact_id: Uuid },
}

impl From<AuthorityRevalidationError> for anyhow::Error {
    fn from(error: AuthorityRevalidationError) -> Self {
        match error {
            AuthorityRevalidationError::Db(error) => error,
            AuthorityRevalidationError::LeaseRefused(refusal) => anyhow::Error::new(refusal),
            AuthorityRevalidationError::ArtifactRefused { artifact_id } => anyhow!(
                "review artifact {artifact_id} capability is revoked, expired, or no longer matches the immutable artifact; reconciliation required"
            ),
        }
    }
}

async fn revalidate_persistence_authority_tx(
    conn: &mut sqlx::PgConnection,
    authority: PersistenceAuthority,
    annotation: &GovernedAnnotation,
) -> std::result::Result<(), AuthorityRevalidationError> {
    match authority {
        PersistenceAuthority::LiveFileLease => revalidate_live_lease_tx(
            conn,
            annotation.provenance.scope.company_id,
            &annotation.provenance.scope.agent_id,
            &annotation.path,
            annotation.provenance.file_lease_generation,
            &annotation.provenance.file_lease_fence_digest,
        )
        .await
        .map_err(|error| match error {
            LeaseRevalidationError::Db(error) => AuthorityRevalidationError::Db(error),
            LeaseRevalidationError::Refused(refusal) => {
                AuthorityRevalidationError::LeaseRefused(refusal)
            }
        }),
        PersistenceAuthority::ReviewArtifact { artifact_id } => {
            if review_artifact_authorized_tx(conn, artifact_id, annotation)
                .await
                .map_err(AuthorityRevalidationError::Db)?
            {
                Ok(())
            } else {
                Err(AuthorityRevalidationError::ArtifactRefused { artifact_id })
            }
        }
    }
}

/// Authors the spec-required reconciliation receipt for a governed live-lease
/// refusal, in its own committed transaction. The reviewed annotation/content is
/// never mutated — the caller has already rolled its mutation back — so this is
/// a durable, system-origin audit fact the reviewer/Console acts on to refresh
/// or reconcile. The prose review body is never included: only the discriminated
/// refusal and the provenance the annotation was bound under. Infrastructure
/// (`Db`) failures are NOT reconciliation events and never reach here.
async fn author_reconciliation_receipt(
    pool: &PgPool,
    acting_principal: &str,
    annotation: &GovernedAnnotation,
    refusal: &AnnotationRefusal,
) -> Result<()> {
    let provenance = &annotation.provenance;
    let scope = &provenance.scope;
    // Explicit system origin (governance_events defaults to external) and a
    // 'warning' severity: a refused review action is an operator-actionable
    // reconciliation signal, not a routine info receipt.
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'review_annotation_reconciliation_required', 'review_annotation', $3, $4, 'warning', 'system')",
    )
    .bind(scope.company_id)
    .bind(acting_principal)
    .bind(&annotation.path)
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.review_annotation_reconciliation.v1",
        "refusal": refusal.kind_slug(),
        "reason": refusal.to_string(),
        "path": annotation.path,
        "file_digest": annotation.file_digest,
        "backend": provenance.backend,
        "vcs_commit_id": provenance.vcs_commit_id,
        "vcs_change_id": provenance.vcs_change_id,
        "workspace_generation": provenance.workspace_generation,
        "file_lease_generation": provenance.file_lease_generation,
        "bead_id": scope.bead_id,
        "agent_id": scope.agent_id,
        "principal": acting_principal,
    })))
    .execute(pool)
    .await
    .map_err(|error| anyhow!("authoring review-annotation reconciliation receipt: {error}"))?;
    Ok(())
}

async fn author_artifact_reconciliation_receipt(
    pool: &PgPool,
    acting_principal: &str,
    artifact_id: Uuid,
    annotation: &GovernedAnnotation,
) -> Result<()> {
    let provenance = &annotation.provenance;
    let scope = &provenance.scope;
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'review_annotation_reconciliation_required', 'review_artifact', $3, $4, 'warning', 'system')",
    )
    .bind(scope.company_id)
    .bind(acting_principal)
    .bind(artifact_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.review_annotation_reconciliation.v1",
        "refusal": "revoked_review_capability",
        "reason": "the exact VCS workspace capability that produced this immutable review artifact is no longer active or matching",
        "review_artifact_id": artifact_id,
        "path": annotation.path,
        "file_digest": annotation.file_digest,
        "backend": provenance.backend,
        "vcs_commit_id": provenance.vcs_commit_id,
        "vcs_change_id": provenance.vcs_change_id,
        "workspace_generation": provenance.workspace_generation,
        "file_lease_generation": provenance.file_lease_generation,
        "bead_id": scope.bead_id,
        "agent_id": scope.agent_id,
        "principal": acting_principal,
    })))
    .execute(pool)
    .await
    .map_err(|error| anyhow!("authoring review-artifact reconciliation receipt: {error}"))?;
    Ok(())
}

async fn author_authority_reconciliation_receipt(
    pool: &PgPool,
    acting_principal: &str,
    annotation: &GovernedAnnotation,
    error: &AuthorityRevalidationError,
) -> Result<()> {
    match error {
        AuthorityRevalidationError::Db(_) => Ok(()),
        AuthorityRevalidationError::LeaseRefused(refusal) => {
            author_reconciliation_receipt(pool, acting_principal, annotation, refusal).await
        }
        AuthorityRevalidationError::ArtifactRefused { artifact_id } => {
            author_artifact_reconciliation_receipt(pool, acting_principal, *artifact_id, annotation)
                .await
        }
    }
}

/// Persists a redacted draft annotation, idempotently, and receipts a new one.
///
/// # Errors
///
/// Database failures. Validation is not repeated here — the annotation is
/// already bound, which is the only way to obtain a [`GovernedAnnotation`].
pub async fn persist_annotation(
    pool: &PgPool,
    idempotency_key: &str,
    principal: &str,
    annotation: &GovernedAnnotation,
) -> Result<PersistOutcome> {
    persist_annotation_with_authority(
        pool,
        idempotency_key,
        principal,
        annotation,
        PersistenceAuthority::LiveFileLease,
    )
    .await
}

/// Persists an inert annotation against the exact immutable review artifact.
/// The artifact's producing workspace capability, rather than a released
/// worker file lease, is revalidated for author and every later transition.
pub async fn persist_artifact_annotation(
    pool: &PgPool,
    artifact_id: Uuid,
    idempotency_key: &str,
    principal: &str,
    annotation: &GovernedAnnotation,
) -> Result<PersistOutcome> {
    persist_annotation_with_authority(
        pool,
        idempotency_key,
        principal,
        annotation,
        PersistenceAuthority::ReviewArtifact { artifact_id },
    )
    .await
}

async fn persist_annotation_with_authority(
    pool: &PgPool,
    idempotency_key: &str,
    principal: &str,
    annotation: &GovernedAnnotation,
    authority: PersistenceAuthority,
) -> Result<PersistOutcome> {
    let idempotency_key = validate_idempotency_key(idempotency_key)?;
    let principal = validate_principal(principal)?;
    let annotation = normalized_annotation(annotation)?;
    let scope = &annotation.provenance.scope;

    let workspace_generation = i64::try_from(annotation.provenance.workspace_generation)
        .map_err(|_| anyhow!("workspace generation exceeds PostgreSQL BIGINT"))?;
    let file_lease_generation = i64::try_from(annotation.provenance.file_lease_generation)
        .map_err(|_| anyhow!("file-lease generation exceeds PostgreSQL BIGINT"))?;
    let start_line = i32::try_from(annotation.start.line)
        .map_err(|_| anyhow!("annotation start line exceeds PostgreSQL INTEGER"))?;
    let end_line = i32::try_from(annotation.end.line)
        .map_err(|_| anyhow!("annotation end line exceeds PostgreSQL INTEGER"))?;

    let mut tx = pool.begin().await?;
    if let Err(error) = revalidate_persistence_authority_tx(&mut tx, authority, &annotation).await {
        tx.rollback().await?;
        author_authority_reconciliation_receipt(pool, principal, &annotation, &error).await?;
        return Err(error.into());
    }
    let inserted = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO company_os_review_annotations
             (company_id, review_artifact_id, task_id, run_id, attempt_id, agent_id, bead_id,
              workspace_generation, file_lease_generation, file_lease_fence_digest,
              backend, vcs_commit_id, vcs_change_id,
              path, file_digest,
              start_line, start_anchor, end_line, end_anchor, body,
              idempotency_key, principal, lifecycle_state)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,'draft')
         RETURNING id",
    )
    .bind(scope.company_id)
    .bind(authority.artifact_id())
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(scope.attempt_id)
    .bind(&scope.agent_id)
    .bind(scope.bead_id.as_deref())
    .bind(workspace_generation)
    .bind(file_lease_generation)
    .bind(&annotation.provenance.file_lease_fence_digest)
    .bind(&annotation.provenance.backend)
    .bind(&annotation.provenance.vcs_commit_id)
    .bind(annotation.provenance.vcs_change_id.as_deref())
    .bind(&annotation.path)
    .bind(&annotation.file_digest)
    .bind(start_line)
    .bind(&annotation.start.anchor)
    .bind(end_line)
    .bind(&annotation.end.anchor)
    .bind(&annotation.comment)
    .bind(idempotency_key)
    .bind(principal)
    .fetch_one(&mut *tx)
    .await;

    let id = match inserted {
        Ok(id) => id,
        Err(error) => {
            let idempotency_conflict = matches!(
                &error,
                sqlx::Error::Database(database)
                    if database.constraint() == Some("uq_review_annotations_idempotency")
            );
            tx.rollback().await?;
            if !idempotency_conflict {
                return Err(error.into());
            }
            let existing = load_by_idempotency_key(pool, scope.company_id, idempotency_key)
                .await?
                .ok_or_else(|| anyhow!("concurrent annotation replay was not observable"))?;
            if replay_matches(&existing, authority.artifact_id(), principal, &annotation) {
                return Ok(PersistOutcome {
                    id: existing.id,
                    created: false,
                });
            }
            bail!("idempotency key is already bound to a different annotation request");
        }
    };

    // The body is deliberately absent from the receipt. Explicit system
    // origin is required because governance_events defaults to external.
    let receipt = sqlx::query(
            "INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
             VALUES ($1, $2, 'review_annotation_authored', 'review_annotation', $3, $4, 'info', 'system')",
        )
        .bind(scope.company_id)
        .bind(principal)
        .bind(id.to_string())
        .bind(sqlx::types::Json(json!({
            "path": annotation.path,
            "file_digest": annotation.file_digest,
            "start_line": annotation.start.line,
            "end_line": annotation.end.line,
            "backend": annotation.provenance.backend,
            "vcs_commit_id": annotation.provenance.vcs_commit_id,
            "workspace_generation": annotation.provenance.workspace_generation,
            "file_lease_generation": annotation.provenance.file_lease_generation,
            "file_lease_fence_digest": annotation.provenance.file_lease_fence_digest,
            "bead_id": scope.bead_id,
            "agent_id": scope.agent_id,
            "principal": principal,
            "review_artifact_id": authority.artifact_id(),
            "lifecycle": "draft",
        })))
        .execute(&mut *tx)
        .await;
    if let Err(error) = receipt {
        tx.rollback().await?;
        return Err(error.into());
    }
    tx.commit().await?;
    Ok(PersistOutcome { id, created: true })
}

/// Transitions one draft to submitted exactly once for an exact submission key.
/// The transition and system-origin submission receipt commit atomically.
pub async fn submit_annotation(
    pool: &PgPool,
    company_id: Uuid,
    annotation_id: Uuid,
    acting_principal: &str,
    submission_idempotency_key: &str,
) -> Result<SubmitOutcome> {
    let acting_principal = validate_principal(acting_principal)?;
    let submission_idempotency_key = validate_idempotency_key(submission_idempotency_key)?;
    let mut tx = pool.begin().await?;
    let row = sqlx::query_as::<_, AnnotationRow>(
        "SELECT r.id, r.review_artifact_id, r.company_id, r.task_id, r.run_id, r.attempt_id, r.agent_id, r.bead_id,
                r.workspace_generation, r.file_lease_generation, r.file_lease_fence_digest,
                r.backend, r.vcs_commit_id, r.vcs_change_id,
                r.path, r.file_digest, r.start_line, r.start_anchor, r.end_line, r.end_anchor,
                r.body, r.idempotency_key, r.principal, r.lifecycle_state,
                r.submission_idempotency_key, r.submitted_at,
                r.delivery_channel_id, r.delivery_message_id, r.delivery_recipient,
                r.delivery_idempotency_key, r.delivered_at,
                (SELECT a.acked_at FROM agent_channel_acks a
                 WHERE a.company_id=r.company_id
                   AND a.channel_id=r.delivery_channel_id
                   AND a.message_id=r.delivery_message_id
                   AND a.principal=r.delivery_recipient
                 LIMIT 1) AS delivery_acknowledged_at
         FROM company_os_review_annotations r
         WHERE r.company_id = $1 AND r.id = $2
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| anyhow!("review annotation was not found in this company"))?;
    let stored = StoredAnnotation::try_from(row)?;
    if stored.principal != acting_principal {
        tx.rollback().await?;
        bail!("acting principal does not own this review annotation");
    }

    let authority = stored
        .review_artifact_id
        .map_or(PersistenceAuthority::LiveFileLease, |artifact_id| {
            PersistenceAuthority::ReviewArtifact { artifact_id }
        });
    if let Err(error) =
        revalidate_persistence_authority_tx(&mut tx, authority, &stored.annotation).await
    {
        tx.rollback().await?;
        author_authority_reconciliation_receipt(pool, acting_principal, &stored.annotation, &error)
            .await?;
        return Err(error.into());
    }

    if stored.lifecycle == AnnotationLifecycle::Submitted {
        tx.rollback().await?;
        if stored.submission_idempotency_key.as_deref() == Some(submission_idempotency_key) {
            return Ok(SubmitOutcome {
                id: annotation_id,
                transitioned: false,
            });
        }
        bail!("annotation was already bound to a different submission request");
    }

    let update = sqlx::query(
        "UPDATE company_os_review_annotations
         SET lifecycle_state = 'submitted',
             submission_idempotency_key = $3,
             submitted_at = now()
         WHERE company_id = $1 AND id = $2 AND lifecycle_state = 'draft'",
    )
    .bind(company_id)
    .bind(annotation_id)
    .bind(submission_idempotency_key)
    .execute(&mut *tx)
    .await;
    if let Err(error) = update {
        let submission_conflict = matches!(
            &error,
            sqlx::Error::Database(database)
                if database.constraint() == Some("uq_review_annotations_submission_idempotency")
        );
        tx.rollback().await?;
        if submission_conflict {
            bail!("submission idempotency key is bound to a different submission request");
        }
        return Err(error.into());
    }

    let receipt = sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'review_annotation_submitted', 'review_annotation', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(&stored.principal)
    .bind(annotation_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.review_annotation_submission.v1",
        "path": stored.annotation.path,
        "file_digest": stored.annotation.file_digest,
        "bead_id": stored.annotation.provenance.scope.bead_id,
        "agent_id": stored.annotation.provenance.scope.agent_id,
        "principal": stored.principal,
        "lifecycle": "submitted",
    })))
    .execute(&mut *tx)
    .await;
    if let Err(error) = receipt {
        tx.rollback().await?;
        return Err(error.into());
    }
    tx.commit().await?;
    Ok(SubmitOutcome {
        id: annotation_id,
        transitioned: true,
    })
}

/// Revises the redacted body of an author-owned draft while preserving its
/// immutable artifact, range, anchors, and provenance. Submitted or delivered
/// annotations are intentionally immutable: their meaning has left the staged
/// review surface.
pub async fn revise_annotation(
    pool: &PgPool,
    company_id: Uuid,
    annotation_id: Uuid,
    acting_principal: &str,
    comment: &str,
) -> Result<StoredAnnotation> {
    let acting_principal = validate_principal(acting_principal)?;
    let comment = redact_secret_text(comment);
    if comment.trim().is_empty() || comment.len() > 8 * 1024 {
        bail!("redacted annotation body must be between 1 and 8192 bytes");
    }

    let mut tx = pool.begin().await?;
    let stored = get_annotation_tx(&mut tx, company_id, annotation_id)
        .await?
        .ok_or_else(|| anyhow!("review annotation was not found in this company"))?;
    if stored.principal != acting_principal {
        bail!("acting principal does not own this review annotation");
    }
    if stored.lifecycle != AnnotationLifecycle::Draft {
        bail!("submitted review annotations cannot be revised");
    }
    if !matches!(stored.delivery, AnnotationDelivery::NotDelivered) {
        bail!("delivered review annotations cannot be revised");
    }

    let authority = stored
        .review_artifact_id
        .map_or(PersistenceAuthority::LiveFileLease, |artifact_id| {
            PersistenceAuthority::ReviewArtifact { artifact_id }
        });
    if let Err(error) =
        revalidate_persistence_authority_tx(&mut tx, authority, &stored.annotation).await
    {
        tx.rollback().await?;
        author_authority_reconciliation_receipt(pool, acting_principal, &stored.annotation, &error)
            .await?;
        return Err(error.into());
    }

    let changed = sqlx::query(
        "UPDATE company_os_review_annotations
         SET body=$4
         WHERE company_id=$1 AND id=$2 AND principal=$3
           AND lifecycle_state='draft' AND delivery_message_id IS NULL",
    )
    .bind(company_id)
    .bind(annotation_id)
    .bind(acting_principal)
    .bind(&comment)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("review annotation changed state before the revision could be saved");
    }

    // Keep the receipt content-free. The immutable anchor and artifact
    // identity make the revision auditable without copying comment text into
    // the governance ledger.
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'review_annotation_revised', 'review_annotation', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(acting_principal)
    .bind(annotation_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.review_annotation_revision.v1",
        "path": stored.annotation.path,
        "file_digest": stored.annotation.file_digest,
        "start_line": stored.annotation.start.line,
        "end_line": stored.annotation.end.line,
        "review_artifact_id": stored.review_artifact_id,
        "lifecycle": "draft",
        "content_excluded": true,
    })))
    .execute(&mut *tx)
    .await?;

    let revised = get_annotation_tx(&mut tx, company_id, annotation_id)
        .await?
        .ok_or_else(|| anyhow!("revised review annotation could not be read back"))?;
    tx.commit().await?;
    Ok(revised)
}

/// Delivers a submitted annotation through the canonical agent channel.
///
/// The linked channel message contains only a bounded annotation reference and
/// anchor location, never a second copy of the review body. Recipient
/// acknowledgement remains authoritative in `agent_channel_acks` and is
/// projected by [`list_annotations_for_file`]. Delivery and acknowledgement
/// grant no approval or mutation authority.
pub async fn deliver_annotation(
    pool: &PgPool,
    company_id: Uuid,
    annotation_id: Uuid,
    acting_principal: &str,
    channel_id: Uuid,
    recipient: &str,
    delivery_idempotency_key: &str,
) -> Result<DeliveryOutcome> {
    let acting_principal = validate_principal(acting_principal)?;
    let recipient = validate_principal(recipient)?;
    let delivery_idempotency_key = validate_idempotency_key(delivery_idempotency_key)?;
    let mut tx = pool.begin().await?;
    let row = sqlx::query_as::<_, AnnotationRow>(
        "SELECT r.id, r.review_artifact_id, r.company_id, r.task_id, r.run_id, r.attempt_id, r.agent_id, r.bead_id,
                r.workspace_generation, r.file_lease_generation, r.file_lease_fence_digest,
                r.backend, r.vcs_commit_id, r.vcs_change_id,
                r.path, r.file_digest, r.start_line, r.start_anchor, r.end_line, r.end_anchor,
                r.body, r.idempotency_key, r.principal, r.lifecycle_state,
                r.submission_idempotency_key, r.submitted_at,
                r.delivery_channel_id, r.delivery_message_id, r.delivery_recipient,
                r.delivery_idempotency_key, r.delivered_at,
                (SELECT a.acked_at FROM agent_channel_acks a
                 WHERE a.company_id=r.company_id
                   AND a.channel_id=r.delivery_channel_id
                   AND a.message_id=r.delivery_message_id
                   AND a.principal=r.delivery_recipient
                 LIMIT 1) AS delivery_acknowledged_at
         FROM company_os_review_annotations r
         WHERE r.company_id=$1 AND r.id=$2
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(annotation_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| anyhow!("review annotation was not found in this company"))?;
    let stored = StoredAnnotation::try_from(row)?;
    if stored.principal != acting_principal {
        tx.rollback().await?;
        bail!("acting principal does not own this review annotation");
    }

    let authority = stored
        .review_artifact_id
        .map_or(PersistenceAuthority::LiveFileLease, |artifact_id| {
            PersistenceAuthority::ReviewArtifact { artifact_id }
        });
    if let Err(error) =
        revalidate_persistence_authority_tx(&mut tx, authority, &stored.annotation).await
    {
        tx.rollback().await?;
        author_authority_reconciliation_receipt(pool, acting_principal, &stored.annotation, &error)
            .await?;
        return Err(error.into());
    }

    match &stored.delivery {
        AnnotationDelivery::NotDelivered => {}
        AnnotationDelivery::Delivered {
            channel_id: existing_channel,
            message_id,
            recipient: existing_recipient,
            idempotency_key: existing_key,
        }
        | AnnotationDelivery::Acknowledged {
            channel_id: existing_channel,
            message_id,
            recipient: existing_recipient,
            idempotency_key: existing_key,
        } => {
            let message_id = *message_id;
            let exact = *existing_channel == channel_id
                && existing_recipient == recipient
                && existing_key == delivery_idempotency_key;
            tx.rollback().await?;
            if exact {
                return Ok(DeliveryOutcome {
                    message_id,
                    delivered: false,
                });
            }
            bail!("annotation is already bound to a different delivery request");
        }
    }

    if stored.lifecycle != AnnotationLifecycle::Submitted {
        tx.rollback().await?;
        bail!("review annotation must be submitted before delivery");
    }

    #[cfg(test)]
    {
        let barrier = MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await.clone();
        if let Some((scoped_company, barrier)) = barrier {
            if scoped_company == company_id {
                wait_for_test_barrier(&barrier, "message_before_channel_lock").await;
            }
        }
    }
    let channel: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT kind, bead_id FROM agent_channels
         WHERE company_id=$1 AND id=$2
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((channel_kind, channel_bead_id)) = channel else {
        tx.rollback().await?;
        bail!("annotation delivery channel was not found in this company");
    };
    match channel_kind.as_str() {
        "broadcast" => {
            tx.rollback().await?;
            bail!("broadcast channels cannot carry targeted annotation delivery");
        }
        "task_thread"
            if channel_bead_id.as_deref()
                != stored.annotation.provenance.scope.bead_id.as_deref() =>
        {
            tx.rollback().await?;
            bail!("task-thread channel does not match the annotation scope");
        }
        "task_thread" => {
            tx.rollback().await?;
            bail!("task-thread delivery is disabled until scoped membership is governed");
        }
        "direct" | "named" => {}
        _ => {
            tx.rollback().await?;
            bail!("unsupported annotation delivery channel kind");
        }
    }
    for principal in [&stored.principal, recipient] {
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM agent_channel_members
                 WHERE company_id=$1 AND channel_id=$2 AND principal=$3
             )",
        )
        .bind(company_id)
        .bind(channel_id)
        .bind(principal)
        .fetch_one(&mut *tx)
        .await?;
        if !member {
            tx.rollback().await?;
            bail!("annotation author and recipient must be explicit channel members");
        }
    }

    let message_body = format!(
        "Review annotation {annotation_id} submitted for {}:{}-{}",
        stored.annotation.path, stored.annotation.start.line, stored.annotation.end.line
    );
    let attachment_refs = json!([{
        "kind": "review_annotation",
        "ref": format!("company-os://review-annotations/{annotation_id}"),
    }]);
    let scope = EnvelopeScope {
        task_id: stored.annotation.provenance.scope.task_id,
        run_id: stored.annotation.provenance.scope.run_id,
        // Review attempt IDs are UUIDs while the legacy channel projection is
        // numeric. Do not coerce or invent an identity; the canonical
        // annotation row retains the exact attempt UUID.
        attempt: None,
        bead_id: stored.annotation.provenance.scope.bead_id.clone(),
    };
    let (message, _) = match send_message_tx(
        &mut tx,
        company_id,
        channel_id,
        &stored.principal,
        delivery_idempotency_key,
        &message_body,
        attachment_refs,
        &scope,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(error) => {
            tx.rollback().await?;
            return Err(anyhow!(error.to_string()));
        }
    };

    let linked = sqlx::query(
        "UPDATE company_os_review_annotations
         SET delivery_channel_id=$3,
             delivery_message_id=$4,
             delivery_recipient=$5,
             delivery_idempotency_key=$6,
             delivered_at=now()
         WHERE company_id=$1 AND id=$2 AND delivery_message_id IS NULL",
    )
    .bind(company_id)
    .bind(annotation_id)
    .bind(channel_id)
    .bind(message.id)
    .bind(recipient)
    .bind(delivery_idempotency_key)
    .execute(&mut *tx)
    .await;
    match linked {
        Ok(result) if result.rows_affected() == 1 => {}
        Ok(_) => {
            tx.rollback().await?;
            bail!("annotation delivery link changed during serialization");
        }
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    }
    tx.commit().await?;
    Ok(DeliveryOutcome {
        message_id: message.id,
        delivered: true,
    })
}

/// Records the acknowledgement that satisfies an annotation delivery.
///
/// The generic channel acknowledgement API intentionally permits any channel
/// member to acknowledge an ordinary message. Review delivery is narrower:
/// only the exact immutable `delivery_recipient` can satisfy it. The delivery
/// binding is append-only, so after this recipient check the canonical channel
/// acknowledgement remains the single source of truth and exact retries
/// collapse through its existing idempotency rule.
pub async fn acknowledge_annotation_delivery(
    pool: &PgPool,
    company_id: Uuid,
    annotation_id: Uuid,
    acting_principal: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let acknowledged =
        acknowledge_annotation_delivery_tx(&mut tx, company_id, annotation_id, acting_principal)
            .await?;
    tx.commit().await?;
    Ok(acknowledged)
}

pub(crate) async fn acknowledge_annotation_delivery_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    annotation_id: Uuid,
    acting_principal: &str,
) -> Result<bool> {
    let acting_principal = validate_principal(acting_principal)?;
    let stored = get_annotation_tx(tx, company_id, annotation_id)
        .await?
        .ok_or_else(|| anyhow!("review annotation was not found in this company"))?;
    let (message_id, recipient) = match &stored.delivery {
        AnnotationDelivery::NotDelivered => {
            bail!("review annotation has not been delivered")
        }
        AnnotationDelivery::Delivered {
            message_id,
            recipient,
            ..
        }
        | AnnotationDelivery::Acknowledged {
            message_id,
            recipient,
            ..
        } => (*message_id, recipient.as_str()),
    };
    if recipient != acting_principal {
        bail!("only the intended annotation recipient can acknowledge delivery");
    }
    acknowledge_tx(tx, company_id, message_id, acting_principal)
        .await
        .map_err(|error| anyhow!(error.to_string()))
}

/// Lists every annotation bound to one immutable broker artifact in stable
/// line/creation order. Unlike the legacy file/digest projection, this cannot
/// merge comments from another artifact that happens to contain equal bytes.
pub async fn list_annotations_for_artifact(
    pool: &PgPool,
    company_id: Uuid,
    review_artifact_id: Uuid,
) -> Result<Vec<StoredAnnotation>> {
    let rows = sqlx::query_as::<_, AnnotationRow>(
        "SELECT r.id, r.review_artifact_id, r.company_id, r.task_id, r.run_id, r.attempt_id, r.agent_id, r.bead_id,
                r.workspace_generation, r.file_lease_generation, r.file_lease_fence_digest,
                r.backend, r.vcs_commit_id, r.vcs_change_id,
                r.path, r.file_digest, r.start_line, r.start_anchor, r.end_line, r.end_anchor,
                r.body, r.idempotency_key, r.principal, r.lifecycle_state,
                r.submission_idempotency_key, r.submitted_at,
                r.delivery_channel_id, r.delivery_message_id, r.delivery_recipient,
                r.delivery_idempotency_key, r.delivered_at,
                (SELECT a.acked_at FROM agent_channel_acks a
                 WHERE a.company_id=r.company_id
                   AND a.channel_id=r.delivery_channel_id
                   AND a.message_id=r.delivery_message_id
                   AND a.principal=r.delivery_recipient
                 LIMIT 1) AS delivery_acknowledged_at
         FROM company_os_review_annotations r
         WHERE r.company_id=$1 AND r.review_artifact_id=$2
         ORDER BY r.path, r.start_line, r.created_at, r.id",
    )
    .bind(company_id)
    .bind(review_artifact_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TryInto::try_into).collect()
}

/// Lists annotations for one file at one exact revision, for one tenant.
///
/// Filtering on `file_digest` is the point: annotations bound to a DIFFERENT
/// revision of the same path are not returned, because their anchors do not
/// describe this content. Stale ones surface through
/// [`super::governed_diff_review::revalidate`], not by leaking into this list.
///
/// # Errors
///
/// Database failures.
pub async fn list_annotations_for_file(
    pool: &PgPool,
    company_id: Uuid,
    path: &str,
    file_digest: &str,
) -> Result<Vec<StoredAnnotation>> {
    let rows = sqlx::query_as::<_, AnnotationRow>(
        "SELECT r.id, r.review_artifact_id, r.company_id, r.task_id, r.run_id, r.attempt_id, r.agent_id, r.bead_id,
                r.workspace_generation, r.file_lease_generation, r.file_lease_fence_digest,
                r.backend, r.vcs_commit_id, r.vcs_change_id,
                r.path, r.file_digest, r.start_line, r.start_anchor, r.end_line, r.end_anchor,
                r.body, r.idempotency_key, r.principal, r.lifecycle_state,
                r.submission_idempotency_key, r.submitted_at,
                r.delivery_channel_id, r.delivery_message_id, r.delivery_recipient,
                r.delivery_idempotency_key, r.delivered_at,
                (SELECT a.acked_at FROM agent_channel_acks a
                 WHERE a.company_id=r.company_id
                   AND a.channel_id=r.delivery_channel_id
                   AND a.message_id=r.delivery_message_id
                   AND a.principal=r.delivery_recipient
                 LIMIT 1) AS delivery_acknowledged_at
         FROM company_os_review_annotations r
         WHERE r.company_id = $1 AND r.path = $2 AND r.file_digest = $3
         ORDER BY r.start_line, r.created_at, r.id",
    )
    .bind(company_id)
    .bind(path)
    .bind(file_digest)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(TryInto::try_into).collect()
}

#[cfg(test)]
mod tests {
    use hsm_hashline::{take_snapshot, SnapshotPolicy};

    use super::super::agent_channel::{
        acknowledge, add_named_channel_member, ensure_channel, send_message, ChannelSpec,
    };
    use super::super::agent_file_leases::{
        acquire, release, AcquireOutcome, AcquireRequest, Lease, LeaseMode,
    };
    use super::super::governed_diff_review::{
        bind_annotation, file_lease_fence_digest, revalidate, AnnotationBounds, AnnotationTarget,
        ReviewProvenance, ReviewScope,
    };
    use super::*;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Review Co', '/tmp/review', '{}')
               RETURNING id"#,
        )
        .bind(format!("review-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    fn bound(company_id: Uuid, agent: &str, text: &str, comment: &str) -> GovernedAnnotation {
        let snapshot = take_snapshot(
            "src/f.rs",
            text.as_bytes(),
            7,
            "fence-abc",
            &SnapshotPolicy::default(),
        )
        .expect("snapshot");
        let provenance = ReviewProvenance {
            scope: ReviewScope {
                company_id,
                task_id: Some(Uuid::from_u128(2)),
                run_id: None,
                attempt_id: None,
                agent_id: agent.to_owned(),
                bead_id: Some("hsm-fle".to_owned()),
            },
            workspace_generation: 41,
            file_lease_generation: snapshot.generation,
            file_lease_fence_digest: file_lease_fence_digest(&snapshot.fence),
            backend: "git".to_owned(),
            vcs_commit_id: "commit-1".to_owned(),
            vcs_change_id: None,
            content_digest: snapshot.file_digest.clone(),
        };
        bind_annotation(
            &provenance,
            &snapshot,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 2,
                end_line: 2,
            },
            comment,
            AnnotationBounds::default(),
        )
        .expect("bind")
    }

    async fn receipt_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
             WHERE company_id = $1 AND action = 'review_annotation_authored'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn persist_draft(
        pool: &PgPool,
        key: &str,
        annotation: &GovernedAnnotation,
    ) -> PersistOutcome {
        persist_annotation(pool, key, &annotation.provenance.scope.agent_id, annotation)
            .await
            .unwrap()
    }

    /// Installs the live lease row matching [`bound`]'s synthetic snapshot
    /// (generation 7, fence `fence-abc`) so the store's live-authority
    /// revalidation observes the incarnation the annotation was bound under.
    async fn synthetic_lease(pool: &PgPool, company_id: Uuid) {
        sqlx::query(
            "INSERT INTO company_os_agent_file_leases
                 (company_id, agent_id, path, path_key, mode, fence, generation, expires_at)
             VALUES ($1, 'reviewer-1', 'src/f.rs', 'src/f.rs', 'exclusive', 'fence-abc', 7,
                     now() + interval '10 minutes')",
        )
        .bind(company_id)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn persisting_a_bound_annotation_authors_a_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "needs a doc comment");

        let outcome = persist_draft(&pool, "draft-authored-1", &annotation).await;
        assert!(outcome.created);
        assert_eq!(receipt_count(&pool, company_id).await, 1);

        let origin: String = sqlx::query_scalar(
            "SELECT origin FROM governance_events
             WHERE company_id = $1 AND action = 'review_annotation_authored'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            origin, "system",
            "trusted authored receipts must be system-origin"
        );

        let listed =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].annotation.comment, "needs a doc comment");
        assert_eq!(listed[0].annotation.provenance.scope.agent_id, "reviewer-1");
        assert_eq!(listed[0].annotation.start.line, 2);
        assert_eq!(listed[0].lifecycle, AnnotationLifecycle::Draft);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_identical_repost_collapses_and_does_not_double_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "same comment");

        let first = persist_draft(&pool, "same-delivery", &annotation).await;
        let second = persist_draft(&pool, "same-delivery", &annotation).await;
        assert!(first.created, "first post creates");
        assert!(!second.created, "identical re-post must collapse");
        assert_eq!(first.id, second.id, "the re-post resolves the same row");

        let listed =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(listed.len(), 1, "a retry must not fan out");
        // A duplicate is not a new authored event.
        assert_eq!(receipt_count(&pool, company_id).await, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_different_body_on_the_same_range_is_a_separate_annotation(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let first = bound(company_id, "reviewer-1", "a\nb\nc\n", "first thought");
        let second = bound(company_id, "reviewer-1", "a\nb\nc\n", "second thought");
        assert!(persist_draft(&pool, "first-thought", &first).await.created);
        assert!(
            persist_draft(&pool, "second-thought", &second)
                .await
                .created
        );

        let listed = list_annotations_for_file(&pool, company_id, "src/f.rs", &first.file_digest)
            .await
            .unwrap();
        assert_eq!(listed.len(), 2, "distinct comments both persist");
        assert_eq!(receipt_count(&pool, company_id).await, 2);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn annotations_are_tenant_isolated(pool: PgPool) {
        let alpha = company(&pool).await;
        synthetic_lease(&pool, alpha).await;
        let beta = company(&pool).await;
        let annotation = bound(alpha, "reviewer-1", "a\nb\nc\n", "alpha only");
        persist_draft(&pool, "alpha-only", &annotation).await;

        let seen_by_alpha =
            list_annotations_for_file(&pool, alpha, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(seen_by_alpha.len(), 1);

        let seen_by_beta =
            list_annotations_for_file(&pool, beta, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert!(
            seen_by_beta.is_empty(),
            "another tenant must not see the annotation"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_different_revision_of_the_same_path_is_not_returned(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "on the old revision");
        persist_draft(&pool, "old-revision", &annotation).await;

        // The file changed: a different full-file digest is a different
        // revision, and those anchors do not describe this content.
        let other = take_snapshot(
            "src/f.rs",
            b"a\nb_changed\nc\n",
            8,
            "fence-abc",
            &SnapshotPolicy::default(),
        )
        .expect("snapshot");
        let listed = list_annotations_for_file(&pool, company_id, "src/f.rs", &other.file_digest)
            .await
            .unwrap();
        assert!(
            listed.is_empty(),
            "annotations bound to another revision must not leak into this one"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_idempotency_key_refuses_a_changed_request(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let original = bound(company_id, "reviewer-1", "a\nb\nc\n", "original body");
        let changed = bound(company_id, "reviewer-1", "a\nb\nc\n", "changed body");

        persist_draft(&pool, "request-1", &original).await;
        let error = persist_annotation(&pool, "request-1", "reviewer-1", &changed)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("different annotation request"),
            "unexpected mismatch error: {error:#}"
        );

        let listed =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &original.file_digest)
                .await
                .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].annotation.comment, "original body");
        assert_eq!(receipt_count(&pool, company_id).await, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn annotation_bodies_are_redacted_before_storage_and_replay_identity(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let secret = "sk_live_1234567890abcdefghijklmnop";
        let annotation = bound(
            company_id,
            "reviewer-1",
            "a\nb\nc\n",
            &format!("rotate {secret} before merging"),
        );

        let first = persist_draft(&pool, "redacted-request", &annotation).await;
        let replay = persist_draft(&pool, "redacted-request", &annotation).await;
        assert_eq!(first.id, replay.id);
        assert!(!replay.created);

        let stored: String =
            sqlx::query_scalar("SELECT body FROM company_os_review_annotations WHERE id = $1")
                .bind(first.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!stored.contains(secret));
        assert!(stored.contains("[redacted]"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn draft_submission_is_durable_and_idempotent(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "ready to send");
        let draft = persist_draft(&pool, "draft-request", &annotation).await;

        let first = submit_annotation(&pool, company_id, draft.id, "reviewer-1", "submit-request")
            .await
            .unwrap();
        let replay = submit_annotation(&pool, company_id, draft.id, "reviewer-1", "submit-request")
            .await
            .unwrap();
        assert!(first.transitioned);
        assert!(!replay.transitioned);
        assert_eq!(first.id, replay.id);

        let listed =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap();
        assert_eq!(listed[0].lifecycle, AnnotationLifecycle::Submitted);
        assert_eq!(
            listed[0].submission_idempotency_key.as_deref(),
            Some("submit-request")
        );
        assert!(listed[0].submitted_at.is_some());

        let submitted_receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
             WHERE company_id = $1
               AND action = 'review_annotation_submitted'
               AND origin = 'system'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(submitted_receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_submitted_annotation_refuses_a_different_submission_key(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "ready to send");
        let draft = persist_draft(&pool, "draft-request", &annotation).await;
        submit_annotation(&pool, company_id, draft.id, "reviewer-1", "submit-request")
            .await
            .unwrap();

        let error = submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "different-submit-request",
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("different submission request"),
            "unexpected submission mismatch: {error:#}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn receipt_failure_rolls_back_annotation_creation(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        sqlx::query(
            "CREATE FUNCTION fail_review_annotation_receipt() RETURNS trigger AS $$
             BEGIN
               IF NEW.action = 'review_annotation_authored' THEN
                 RAISE EXCEPTION 'forced review receipt failure';
               END IF;
               RETURN NEW;
             END;
             $$ LANGUAGE plpgsql",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_review_annotation_receipt
             BEFORE INSERT ON governance_events_stored
             FOR EACH ROW EXECUTE FUNCTION fail_review_annotation_receipt()",
        )
        .execute(&pool)
        .await
        .unwrap();

        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "must roll back");
        assert!(
            persist_annotation(&pool, "rollback-request", "reviewer-1", &annotation)
                .await
                .is_err()
        );

        let rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_review_annotations WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 0, "annotation must roll back with its receipt");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stored_annotation_round_trips_for_revalidation(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let text = "a\nb\nc\n";
        let annotation = bound(company_id, "reviewer-1", text, "round trip");
        persist_draft(&pool, "round-trip", &annotation).await;

        let stored =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap()
                .pop()
                .unwrap();
        let snapshot = take_snapshot(
            "src/f.rs",
            text.as_bytes(),
            7,
            "fence-abc",
            &SnapshotPolicy::default(),
        )
        .unwrap();
        revalidate(&stored.annotation, company_id, &snapshot).unwrap();
        assert_eq!(stored.annotation, annotation);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn submitted_delivery_projects_the_canonical_recipient_ack(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "please rename this");
        let draft = persist_draft(&pool, "delivery-draft", &annotation).await;
        submit_annotation(&pool, company_id, draft.id, "reviewer-1", "delivery-submit")
            .await
            .unwrap();

        let delivered = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "delivery-message",
        )
        .await
        .unwrap();
        assert!(delivered.delivered);

        let before_ack =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap()
                .pop()
                .unwrap();
        assert_eq!(before_ack.principal, "reviewer-1");
        assert_eq!(
            before_ack.delivery,
            AnnotationDelivery::Delivered {
                channel_id: channel.id,
                message_id: delivered.message_id,
                recipient: "author-1".into(),
                idempotency_key: "delivery-message".into(),
            }
        );

        assert!(
            acknowledge(&pool, company_id, delivered.message_id, "author-1")
                .await
                .unwrap()
        );
        let after_ack =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap()
                .pop()
                .unwrap();
        assert_eq!(
            after_ack.delivery,
            AnnotationDelivery::Acknowledged {
                channel_id: channel.id,
                message_id: delivered.message_id,
                recipient: "author-1".into(),
                idempotency_key: "delivery-message".into(),
            }
        );

        let message: (String, serde_json::Value) =
            sqlx::query_as("SELECT body, attachment_refs FROM agent_channel_messages WHERE id=$1")
                .bind(delivered.message_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!message.0.contains("please rename this"));
        assert_eq!(
            message.1[0]["ref"],
            format!("company-os://review-annotations/{}", draft.id)
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn exact_delivery_replay_collapses_and_changed_request_refuses(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let first_channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let second_channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-2".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "one delivery");
        let draft = persist_draft(&pool, "replay-draft", &annotation).await;
        submit_annotation(&pool, company_id, draft.id, "reviewer-1", "replay-submit")
            .await
            .unwrap();

        let first = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            first_channel.id,
            "author-1",
            "replay-delivery",
        )
        .await
        .unwrap();
        let replay = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            first_channel.id,
            "author-1",
            "replay-delivery",
        )
        .await
        .unwrap();
        assert!(first.delivered);
        assert!(!replay.delivered);
        assert_eq!(first.message_id, replay.message_id);

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            second_channel.id,
            "author-2",
            "changed-delivery",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("different delivery request"));
        let message_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(message_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn draft_delivery_is_refused_without_a_message(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "still drafting");
        let draft = persist_draft(&pool, "unsubmitted-draft", &annotation).await;

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "unsubmitted-delivery",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("must be submitted"));
        let message_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(message_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn non_member_recipient_is_refused_without_a_message(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Named("review".into()),
            "reviewer-1",
        )
        .await
        .unwrap();
        add_named_channel_member(&pool, company_id, channel.id, "author-1", "reviewer-1")
            .await
            .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "member only");
        let draft = persist_draft(&pool, "member-draft", &annotation).await;
        submit_annotation(&pool, company_id, draft.id, "reviewer-1", "member-submit")
            .await
            .unwrap();

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "mallory",
            "member-delivery",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("channel member"));
        let message_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(message_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unrelated_task_thread_is_refused_without_a_message(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::TaskThread {
                bead_id: "other-bead".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "wrong thread");
        let draft = persist_draft(&pool, "wrong-thread-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "wrong-thread-submit",
        )
        .await
        .unwrap();

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "wrong-thread-delivery",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("annotation scope"));
        let message_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(message_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn broadcast_delivery_is_refused_without_a_message(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Broadcast("all-agents".into()),
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "not a broadcast");
        let draft = persist_draft(&pool, "broadcast-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "broadcast-submit",
        )
        .await
        .unwrap();

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "broadcast-delivery",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("broadcast"));
        let message_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(message_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn annotation_link_failure_rolls_back_channel_message_and_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "atomic delivery");
        let draft = persist_draft(&pool, "atomic-draft", &annotation).await;
        submit_annotation(&pool, company_id, draft.id, "reviewer-1", "atomic-submit")
            .await
            .unwrap();
        sqlx::query(
            "CREATE FUNCTION fail_review_annotation_link() RETURNS trigger AS $$
             BEGIN
               IF NEW.delivery_message_id IS NOT NULL THEN
                 RAISE EXCEPTION 'forced annotation link failure';
               END IF;
               RETURN NEW;
             END;
             $$ LANGUAGE plpgsql",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TRIGGER fail_review_annotation_link
             BEFORE UPDATE ON company_os_review_annotations
             FOR EACH ROW EXECUTE FUNCTION fail_review_annotation_link()",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert!(deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "atomic-delivery",
        )
        .await
        .is_err());
        let messages: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let send_receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
             WHERE company_id=$1 AND action='authored_channel_send'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            messages, 0,
            "a failed link must not leave an orphan message"
        );
        assert_eq!(send_receipts, 0, "the channel receipt must roll back too");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn durable_delivery_cannot_be_cleared(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "monotonic");
        let draft = persist_draft(&pool, "monotonic-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "monotonic-submit",
        )
        .await
        .unwrap();
        deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "monotonic-delivery",
        )
        .await
        .unwrap();

        let cleared = sqlx::query(
            "UPDATE company_os_review_annotations
             SET delivery_channel_id=NULL, delivery_message_id=NULL,
                 delivery_recipient=NULL, delivery_idempotency_key=NULL, delivered_at=NULL
             WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(draft.id)
        .execute(&pool)
        .await;
        assert!(
            cleared.is_err(),
            "a durable delivery binding is append-only"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn acknowledgement_projection_requires_the_delivery_channel(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let unrelated = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Named("unrelated-acks".into()),
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "ack channel");
        let draft = persist_draft(&pool, "ack-channel-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "ack-channel-submit",
        )
        .await
        .unwrap();
        let delivery = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "ack-channel-delivery",
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_channel_acks(company_id,channel_id,message_id,principal)
             VALUES($1,$2,$3,'author-1')",
        )
        .bind(company_id)
        .bind(unrelated.id)
        .bind(delivery.message_id)
        .execute(&pool)
        .await
        .unwrap();

        let stored =
            list_annotations_for_file(&pool, company_id, "src/f.rs", &annotation.file_digest)
                .await
                .unwrap()
                .pop()
                .unwrap();
        assert!(matches!(
            stored.delivery,
            AnnotationDelivery::Delivered { .. }
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn submission_requires_the_annotation_principal_as_actor(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "actor bound");
        let draft = persist_draft(&pool, "submit-actor-draft", &annotation).await;

        let error = submit_annotation(
            &pool,
            company_id,
            draft.id,
            "mallory",
            "submit-actor-request",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("acting principal"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn delivery_requires_the_annotation_principal_as_actor(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "actor bound");
        let draft = persist_draft(&pool, "delivery-actor-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "delivery-actor-submit",
        )
        .await
        .unwrap();

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "mallory",
            channel.id,
            "author-1",
            "delivery-actor-request",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("acting principal"));
        let message_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(message_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn matching_task_thread_is_refused_until_scoped_membership_is_governed(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::TaskThread {
                bead_id: "hsm-fle".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "matching thread");
        let draft = persist_draft(&pool, "matching-thread-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "matching-thread-submit",
        )
        .await
        .unwrap();

        let error = deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "matching-thread-delivery",
        )
        .await
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("task-thread delivery is disabled"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_distinct_deliveries_share_one_gapless_channel(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let first = bound(company_id, "reviewer-1", "a\nb\nc\n", "first concurrent");
        let second = bound(company_id, "reviewer-1", "a\nb\nc\n", "second concurrent");
        let first_draft = persist_draft(&pool, "concurrent-first-draft", &first).await;
        let second_draft = persist_draft(&pool, "concurrent-second-draft", &second).await;
        submit_annotation(
            &pool,
            company_id,
            first_draft.id,
            "reviewer-1",
            "concurrent-first-submit",
        )
        .await
        .unwrap();
        submit_annotation(
            &pool,
            company_id,
            second_draft.id,
            "reviewer-1",
            "concurrent-second-submit",
        )
        .await
        .unwrap();

        *MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await = Some((
            company_id,
            std::sync::Arc::new(tokio::sync::Barrier::new(2)),
        ));
        let (first_delivery, second_delivery) = tokio::join!(
            deliver_annotation(
                &pool,
                company_id,
                first_draft.id,
                "reviewer-1",
                channel.id,
                "author-1",
                "concurrent-first-delivery",
            ),
            deliver_annotation(
                &pool,
                company_id,
                second_draft.id,
                "reviewer-1",
                channel.id,
                "author-1",
                "concurrent-second-delivery",
            )
        );
        *MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await = None;
        first_delivery.unwrap();
        second_delivery.unwrap();

        let sequences: Vec<i64> = sqlx::query_scalar(
            "SELECT sequence FROM agent_channel_messages
             WHERE company_id=$1 AND channel_id=$2 ORDER BY sequence",
        )
        .bind(company_id)
        .bind(channel.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(sequences, vec![0, 1]);
        let linked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_review_annotations
             WHERE company_id=$1 AND delivery_channel_id=$2",
        )
        .bind(company_id)
        .bind(channel.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(linked, 2);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ordinary_send_and_annotation_delivery_share_one_global_lock_order(pool: PgPool) {
        let company_id = company(&pool).await;
        synthetic_lease(&pool, company_id).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(company_id, "reviewer-1", "a\nb\nc\n", "mixed lock order");
        let draft = persist_draft(&pool, "mixed-lock-draft", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "mixed-lock-submit",
        )
        .await
        .unwrap();
        let ordinary_scope = EnvelopeScope::default();

        *MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await = Some((
            company_id,
            std::sync::Arc::new(tokio::sync::Barrier::new(2)),
        ));
        let (ordinary, delivery) = tokio::join!(
            send_message(
                &pool,
                company_id,
                channel.id,
                "reviewer-1",
                "mixed-lock-ordinary",
                "ordinary coordination",
                json!([]),
                &ordinary_scope,
            ),
            deliver_annotation(
                &pool,
                company_id,
                draft.id,
                "reviewer-1",
                channel.id,
                "author-1",
                "mixed-lock-delivery",
            )
        );
        *MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await = None;
        ordinary.unwrap();
        delivery.unwrap();

        let sequences: Vec<i64> = sqlx::query_scalar(
            "SELECT sequence FROM agent_channel_messages
             WHERE company_id=$1 AND channel_id=$2 ORDER BY sequence",
        )
        .bind(company_id)
        .bind(channel.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(sequences, vec![0, 1]);
        let linked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_review_annotations
             WHERE company_id=$1 AND id=$2 AND delivery_message_id IS NOT NULL",
        )
        .bind(company_id)
        .bind(draft.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(linked, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn message_lock_barrier_ignores_another_company_across_send_paths(pool: PgPool) {
        let scoped_company = company(&pool).await;
        synthetic_lease(&pool, scoped_company).await;
        let scoped_channel = ensure_channel(
            &pool,
            scoped_company,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let annotation = bound(
            scoped_company,
            "reviewer-1",
            "a\nb\nc\n",
            "scoped lock order",
        );
        let draft = persist_draft(&pool, "scoped-lock-draft", &annotation).await;
        submit_annotation(
            &pool,
            scoped_company,
            draft.id,
            "reviewer-1",
            "scoped-lock-submit",
        )
        .await
        .unwrap();

        let other_company = company(&pool).await;
        let other_channel = ensure_channel(
            &pool,
            other_company,
            &ChannelSpec::Named("other-company".into()),
            "other-author",
        )
        .await
        .unwrap();
        let scoped_scope = EnvelopeScope::default();
        let other_scope = EnvelopeScope::default();

        *MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await = Some((
            scoped_company,
            std::sync::Arc::new(tokio::sync::Barrier::new(2)),
        ));
        let (ordinary, delivery, other) = tokio::join!(
            send_message(
                &pool,
                scoped_company,
                scoped_channel.id,
                "reviewer-1",
                "scoped-lock-ordinary",
                "ordinary coordination",
                json!([]),
                &scoped_scope,
            ),
            deliver_annotation(
                &pool,
                scoped_company,
                draft.id,
                "reviewer-1",
                scoped_channel.id,
                "author-1",
                "scoped-lock-delivery",
            ),
            send_message(
                &pool,
                other_company,
                other_channel.id,
                "other-author",
                "other-company-send",
                "must not consume the scoped barrier",
                json!([]),
                &other_scope,
            ),
        );
        *MESSAGE_BEFORE_CHANNEL_LOCK_BARRIER.lock().await = None;

        ordinary.unwrap();
        delivery.unwrap();
        other.unwrap();
        let scoped_messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_channel_messages
             WHERE company_id=$1 AND channel_id=$2",
        )
        .bind(scoped_company)
        .bind(scoped_channel.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(scoped_messages, 2);
        let other_messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_channel_messages
             WHERE company_id=$1 AND channel_id=$2",
        )
        .bind(other_company)
        .bind(other_channel.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(other_messages, 1);
    }

    async fn live_lease(pool: &PgPool, company_id: Uuid, agent: &str) -> Lease {
        match acquire(
            pool,
            AcquireRequest {
                company_id,
                task_id: None,
                run_id: None,
                agent_id: agent,
                path: "src/f.rs",
                mode: LeaseMode::Exclusive,
                ttl_seconds: 600,
            },
        )
        .await
        .unwrap()
        {
            AcquireOutcome::Acquired(lease) => lease,
            AcquireOutcome::Conflict { .. } => panic!("test lease unexpectedly conflicted"),
        }
    }

    /// A governed annotation bound under the exact live lease incarnation, the
    /// only provenance the live-authority boundary accepts.
    fn bound_under(
        company_id: Uuid,
        agent: &str,
        lease: &Lease,
        text: &str,
        comment: &str,
    ) -> GovernedAnnotation {
        let snapshot = take_snapshot(
            "src/f.rs",
            text.as_bytes(),
            u64::try_from(lease.generation).unwrap(),
            &lease.fence,
            &SnapshotPolicy::default(),
        )
        .expect("snapshot");
        let provenance = ReviewProvenance {
            scope: ReviewScope {
                company_id,
                task_id: Some(Uuid::from_u128(2)),
                run_id: None,
                attempt_id: None,
                agent_id: agent.to_owned(),
                bead_id: Some("hsm-fle".to_owned()),
            },
            workspace_generation: 41,
            file_lease_generation: snapshot.generation,
            file_lease_fence_digest: file_lease_fence_digest(&snapshot.fence),
            backend: "git".to_owned(),
            vcs_commit_id: "commit-1".to_owned(),
            vcs_change_id: None,
            content_digest: snapshot.file_digest.clone(),
        };
        bind_annotation(
            &provenance,
            &snapshot,
            AnnotationTarget {
                path: "src/f.rs",
                start_line: 2,
                end_line: 2,
            },
            comment,
            AnnotationBounds::default(),
        )
        .expect("bind")
    }

    async fn annotation_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_review_annotations WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn reconciliation_receipt_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
             WHERE company_id = $1 AND action = 'review_annotation_reconciliation_required'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The refusal discriminant and (origin, severity) of the single
    /// reconciliation receipt authored for this company. Panics unless exactly
    /// one such receipt exists — refusals must fail closed with one receipt.
    async fn reconciliation_receipt(pool: &PgPool, company_id: Uuid) -> (String, String, String) {
        sqlx::query_as(
            "SELECT payload->>'refusal', origin, severity FROM governance_events
             WHERE company_id = $1 AND action = 'review_annotation_reconciliation_required'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_revoked_lease_refuses_annotation_creation_without_side_effects(pool: PgPool) {
        let company_id = company(&pool).await;
        let lease = live_lease(&pool, company_id, "reviewer-1").await;
        let annotation = bound_under(company_id, "reviewer-1", &lease, "a\nb\nc\n", "too late");
        release(&pool, company_id, &lease.fence).await.unwrap();

        let error = persist_annotation(&pool, "revoked-create", "reviewer-1", &annotation)
            .await
            .expect_err("a released lease must refuse annotation creation");
        // The refusal is the typed RevokedCapability reconciliation evidence,
        // not an opaque string — the reviewer/Console can distinguish a revoked
        // capability from an ABA fence swap or a stale digest.
        match error.downcast_ref::<AnnotationRefusal>() {
            Some(AnnotationRefusal::RevokedCapability { agent_id, path }) => {
                assert_eq!(agent_id, "reviewer-1");
                assert_eq!(path, &annotation.path().to_owned());
            }
            other => panic!("expected typed RevokedCapability, got {other:?} ({error})"),
        }
        assert_eq!(annotation_count(&pool, company_id).await, 0);
        assert_eq!(receipt_count(&pool, company_id).await, 0);
        // Fails closed WITH a durable reconciliation receipt (spec): exactly one,
        // system-origin, warning severity, carrying the machine discriminant —
        // no annotation mutation and no authored/approval receipt.
        assert_eq!(reconciliation_receipt_count(&pool, company_id).await, 1);
        let (slug, origin, severity) = reconciliation_receipt(&pool, company_id).await;
        assert_eq!(slug, "revoked_capability");
        assert_eq!(origin, "system");
        assert_eq!(severity, "warning");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_expired_lease_refuses_annotation_creation(pool: PgPool) {
        let company_id = company(&pool).await;
        let lease = live_lease(&pool, company_id, "reviewer-1").await;
        let annotation = bound_under(company_id, "reviewer-1", &lease, "a\nb\nc\n", "expired");
        sqlx::query(
            "UPDATE company_os_agent_file_leases
             SET expires_at = now() - interval '1 second'
             WHERE company_id = $1 AND fence = $2",
        )
        .bind(company_id)
        .bind(&lease.fence)
        .execute(&pool)
        .await
        .unwrap();

        persist_annotation(&pool, "expired-create", "reviewer-1", &annotation)
            .await
            .expect_err("an expired lease must refuse annotation creation");
        assert_eq!(annotation_count(&pool, company_id).await, 0);
        assert_eq!(receipt_count(&pool, company_id).await, 0);
        // An expired lease has no active incarnation, so the reconciliation
        // receipt is the revoked-capability discriminant.
        assert_eq!(reconciliation_receipt_count(&pool, company_id).await, 1);
        assert_eq!(
            reconciliation_receipt(&pool, company_id).await.0,
            "revoked_capability"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_replaced_lease_is_aba_refused_at_creation(pool: PgPool) {
        let company_id = company(&pool).await;
        let lease = live_lease(&pool, company_id, "reviewer-1").await;
        let annotation = bound_under(company_id, "reviewer-1", &lease, "a\nb\nc\n", "aba stale");
        release(&pool, company_id, &lease.fence).await.unwrap();
        // The same agent re-acquires the same path: a successor incarnation.
        let successor = live_lease(&pool, company_id, "reviewer-1").await;
        assert_ne!(successor.fence, lease.fence);

        let error = persist_annotation(&pool, "aba-create", "reviewer-1", &annotation)
            .await
            .expect_err("a successor lease incarnation must refuse the stale annotation");
        // A live successor lease exists, so this is drift, NOT a revoked
        // capability. Every exclusive re-acquisition bumps the per-path
        // generation, and generation is the first gate — so a released-then-
        // reacquired successor surfaces as typed LeaseGenerationDrift (the
        // same-generation-different-fence LeaseFenceDrift is the narrower case
        // proven in the pure `governed_diff_review` suite).
        match error.downcast_ref::<AnnotationRefusal>() {
            Some(AnnotationRefusal::LeaseGenerationDrift { expected, actual }) => {
                assert!(actual > expected, "successor generation must exceed bound");
            }
            other => panic!("expected typed LeaseGenerationDrift, got {other:?} ({error})"),
        }
        assert_eq!(annotation_count(&pool, company_id).await, 0);
        assert_eq!(receipt_count(&pool, company_id).await, 0);
        // A live successor exists, so the reconciliation receipt carries the
        // generation-drift discriminant, not revoked-capability.
        assert_eq!(reconciliation_receipt_count(&pool, company_id).await, 1);
        assert_eq!(
            reconciliation_receipt(&pool, company_id).await.0,
            "lease_generation_drift"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_revoked_lease_refuses_submission(pool: PgPool) {
        let company_id = company(&pool).await;
        let lease = live_lease(&pool, company_id, "reviewer-1").await;
        let annotation = bound_under(company_id, "reviewer-1", &lease, "a\nb\nc\n", "hold on");
        let draft = persist_draft(&pool, "revoked-submit", &annotation).await;
        release(&pool, company_id, &lease.fence).await.unwrap();

        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "revoked-submit-key",
        )
        .await
        .expect_err("a released lease must refuse submission");
        let lifecycle: String = sqlx::query_scalar(
            "SELECT lifecycle_state FROM company_os_review_annotations
             WHERE company_id = $1 AND id = $2",
        )
        .bind(company_id)
        .bind(draft.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(lifecycle, "draft");
        let submit_receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
             WHERE company_id = $1 AND action = 'review_annotation_submitted'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(submit_receipts, 0);
        let messages: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_channel_messages WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(messages, 0);
        // The refused submission still authors exactly one revoked-capability
        // reconciliation receipt (the draft-creation receipt is a different
        // action and is not counted here).
        assert_eq!(reconciliation_receipt_count(&pool, company_id).await, 1);
        assert_eq!(
            reconciliation_receipt(&pool, company_id).await.0,
            "revoked_capability"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_revoked_lease_refuses_delivery(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "reviewer-1".into(),
                b: "author-1".into(),
            },
            "reviewer-1",
        )
        .await
        .unwrap();
        let lease = live_lease(&pool, company_id, "reviewer-1").await;
        let annotation = bound_under(company_id, "reviewer-1", &lease, "a\nb\nc\n", "undelivered");
        let draft = persist_draft(&pool, "revoked-deliver", &annotation).await;
        submit_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            "revoked-deliver-submit",
        )
        .await
        .unwrap();
        release(&pool, company_id, &lease.fence).await.unwrap();

        deliver_annotation(
            &pool,
            company_id,
            draft.id,
            "reviewer-1",
            channel.id,
            "author-1",
            "revoked-deliver-message",
        )
        .await
        .expect_err("a released lease must refuse delivery");
        let messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_channel_messages
             WHERE company_id = $1 AND channel_id = $2",
        )
        .bind(company_id)
        .bind(channel.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(messages, 0);
        let linked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_review_annotations
             WHERE company_id = $1 AND id = $2 AND delivery_message_id IS NOT NULL",
        )
        .bind(company_id)
        .bind(draft.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(linked, 0);
        // The refused delivery fails closed WITH one revoked-capability
        // reconciliation receipt; the earlier submission receipt is a different
        // action and is not counted here.
        assert_eq!(reconciliation_receipt_count(&pool, company_id).await, 1);
        assert_eq!(
            reconciliation_receipt(&pool, company_id).await.0,
            "revoked_capability"
        );
    }
}
