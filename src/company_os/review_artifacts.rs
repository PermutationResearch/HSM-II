//! Broker-authoritative, immutable diff-review artifacts (bead `hsm-fle`).
//!
//! This is the boundary between a broker-owned workspace and an operator-facing
//! review. Callers identify an artifact by company/task/run/id; they never pass
//! a URL or filesystem path. Every read independently rejoins the completed
//! broker publication and rehashes the patch and changed-file proof.
//!
//! The authenticated read route is mounted only because the out-of-process
//! broker's `publish_workspace_review` operation now freezes exact workspace
//! bytes, derives the evidence from private VCS metadata, persists the artifact,
//! and only then completes the successor publication.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
    Json, Router,
};
use hsm_hashline::AnchorRef;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    company_os::{
        governed_diff_review::{GovernedAnnotation, ReviewProvenance, ReviewScope},
        review_annotation_store::{
            acknowledge_annotation_delivery_tx, deliver_annotation, get_annotation,
            get_annotation_tx, list_annotations_for_artifact, persist_artifact_annotation,
            revise_annotation, submit_annotation, AnnotationDelivery, AnnotationLifecycle,
            StoredAnnotation,
        },
        review_manifest::parse_diff_manifest,
        vcs_backend::ChangedFileProof,
        vcs_workspace_ledger::VcsWorkspaceMutationCapability,
        work_package_governance::SCOPE_TASKS,
    },
    console::ConsoleState,
};

const MAX_PATCH_BYTES: usize = 512 * 1024;
const MAX_FILES: usize = 512;
const MAX_FILE_PROOF_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOTAL_ANCHORS: usize = 200_000;
const MAX_COMMENT_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFileDisposition {
    Text,
    Binary,
    Deleted,
}

fn default_review_file_disposition() -> ReviewFileDisposition {
    ReviewFileDisposition::Text
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReviewFileProof {
    pub path: String,
    pub file_lease_agent_id: String,
    #[serde(default = "default_review_file_disposition")]
    pub disposition: ReviewFileDisposition,
    pub file_digest: String,
    pub file_lease_generation: u64,
    pub file_lease_fence_digest: String,
    pub anchor_len: u8,
    pub line_anchors: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ReviewArtifactDraft {
    pub company_id: Uuid,
    pub publication_request_id: Uuid,
    pub patch: String,
    pub changed_file_proof: ChangedFileProof,
    pub files: Vec<ReviewFileProof>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ReviewArtifact {
    pub id: Uuid,
    pub company_id: Uuid,
    pub publication_request_id: Uuid,
    pub repository_id: Uuid,
    pub repository_generation: u64,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub agent_id: String,
    pub workspace_generation: u64,
    pub workspace_slug: String,
    pub backend: String,
    pub root_content_digest: String,
    pub vcs_commit_id: String,
    pub vcs_change_id: Option<String>,
    pub patch: String,
    pub patch_digest: String,
    pub changed_file_proof: ChangedFileProof,
    pub changed_file_proof_key: String,
    pub files: Vec<ReviewFileProof>,
    pub workspace_capability_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DiffSide {
    Additions,
    Deletions,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArtifactAnnotationRequest {
    path: String,
    side: DiffSide,
    #[serde(default)]
    end_side: Option<DiffSide>,
    start_line: u32,
    end_line: u32,
    comment: String,
    author_idempotency_key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviseArtifactAnnotationRequest {
    comment: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitArtifactAnnotationRequest {
    submission_idempotency_key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliverArtifactAnnotationRequest {
    channel_id: Uuid,
    recipient: String,
    delivery_idempotency_key: String,
}

#[derive(FromRow)]
struct ReviewArtifactRow {
    id: Uuid,
    company_id: Uuid,
    publication_request_id: Uuid,
    repository_id: Uuid,
    repository_generation: i64,
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    workspace_generation: i64,
    workspace_slug: String,
    backend: String,
    root_content_digest: String,
    vcs_commit_id: String,
    vcs_change_id: Option<String>,
    patch: String,
    patch_digest: String,
    changed_file_proof: SqlxJson<ChangedFileProof>,
    changed_file_proof_key: String,
    files: SqlxJson<Vec<ReviewFileProof>>,
    workspace_capability_fingerprint: String,
}

fn sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn valid_relative_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.starts_with('/')
        && !path.contains('\0')
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && !path.contains("://")
}

fn validate_files(files: &[ReviewFileProof], changed: &ChangedFileProof) -> Result<(), String> {
    if files.is_empty() || files.len() > MAX_FILES {
        return Err("review artifact must contain 1..=512 file proofs".to_string());
    }
    if files
        .iter()
        .map(|file| file.line_anchors.len())
        .try_fold(0_usize, usize::checked_add)
        .is_none_or(|count| count > MAX_TOTAL_ANCHORS)
    {
        return Err("review artifact exceeds the aggregate line-anchor bound".to_string());
    }
    let mut previous: Option<&str> = None;
    for file in files {
        if !valid_relative_path(&file.path)
            || !changed.paths.iter().any(|path| path == &file.path)
            || file.file_lease_agent_id.is_empty()
            || file.file_lease_agent_id.len() > 256
            || file.file_lease_agent_id.chars().any(char::is_control)
            || file.file_digest.len() != 64
            || !file
                .file_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || file.file_lease_generation == 0
            || file.file_lease_fence_digest.len() != 64
            || !file
                .file_lease_fence_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || file.line_anchors.len() > 200_000
        {
            return Err("review artifact file proof is invalid".to_string());
        }
        match file.disposition {
            ReviewFileDisposition::Text => {
                if !(4..=64).contains(&file.anchor_len)
                    || file.line_anchors.iter().any(|anchor| {
                        anchor.len() != usize::from(file.anchor_len)
                            || !anchor.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    || (file.line_anchors.is_empty()
                        && file.file_digest != hsm_hashline::file_digest(&[]))
                {
                    return Err("review artifact text-file proof is invalid".to_string());
                }
            }
            ReviewFileDisposition::Binary | ReviewFileDisposition::Deleted => {
                if file.anchor_len != 0 || !file.line_anchors.is_empty() {
                    return Err(
                        "non-renderable review artifact proofs cannot carry line anchors"
                            .to_string(),
                    );
                }
            }
        }
        if previous.is_some_and(|path| path >= file.path.as_str()) {
            return Err("review artifact file proofs must be uniquely sorted by path".to_string());
        }
        previous = Some(&file.path);
    }
    if files
        .iter()
        .map(|file| file.path.as_str())
        .ne(changed.paths.iter().map(String::as_str))
    {
        return Err(
            "review artifact file proofs must exactly cover the changed-path proof".to_string(),
        );
    }
    let serialized = serde_json::to_vec(files)
        .map_err(|error| format!("review artifact file proof is invalid: {error}"))?;
    if serialized.len() > MAX_FILE_PROOF_BYTES {
        return Err("review artifact exceeds the aggregate file-proof byte bound".to_string());
    }
    Ok(())
}

pub(crate) fn validate_draft(draft: &ReviewArtifactDraft) -> Result<(), String> {
    if draft.company_id.is_nil() || draft.publication_request_id.is_nil() {
        return Err("review artifact scope is invalid".to_string());
    }
    if draft.patch.is_empty() || draft.patch.len() > MAX_PATCH_BYTES {
        return Err("review artifact patch is empty or exceeds 512 KiB".to_string());
    }
    if draft.changed_file_proof.snapshot.repository_id.company_id != draft.company_id {
        return Err("review artifact changed-file proof belongs to another company".to_string());
    }
    validate_files(&draft.files, &draft.changed_file_proof)
}

/// Records a review artifact through the broker-only database function.
/// Exact retries return the original immutable artifact id.
pub(crate) async fn record_review_artifact(
    pool: &PgPool,
    capability: &VcsWorkspaceMutationCapability,
    draft: &ReviewArtifactDraft,
) -> Result<Uuid, String> {
    validate_draft(draft)?;
    let patch_digest = sha256(draft.patch.as_bytes());
    let manifest = parse_diff_manifest(&draft.patch, &patch_digest)
        .map_err(|error| format!("review artifact manifest generation failed: {error}"))?;
    let manifest_digest = manifest.manifest_digest.clone();
    let manifest = serde_json::to_value(manifest)
        .map_err(|error| format!("review artifact manifest is invalid: {error}"))?;
    let proof_key = draft.changed_file_proof.proof_key();
    let changed = serde_json::to_value(&draft.changed_file_proof)
        .map_err(|error| format!("review artifact changed-file proof is invalid: {error}"))?;
    let files = serde_json::to_value(&draft.files)
        .map_err(|error| format!("review artifact file proof is invalid: {error}"))?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("review artifact transaction failed: {error}"))?;
    sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("VCS broker database role is unavailable: {error}"))?;
    let id: Uuid = sqlx::query_scalar(
        "SELECT company_vcs_broker_record_review_artifact($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(capability.as_str())
    .bind(draft.company_id)
    .bind(draft.publication_request_id)
    .bind(&draft.patch)
    .bind(&patch_digest)
    .bind(SqlxJson(changed))
    .bind(&proof_key)
    .bind(SqlxJson(files))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("review artifact broker record failed: {error}"))?;
    sqlx::query_scalar::<_, Uuid>(
        "SELECT company_vcs_broker_record_review_manifest($1,$2,$3,$4,$5)",
    )
    .bind(capability.as_str())
    .bind(draft.company_id)
    .bind(id)
    .bind(&manifest_digest)
    .bind(SqlxJson(manifest))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("review artifact broker manifest record failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("review artifact commit was ambiguous: {error}"))?;
    Ok(id)
}

fn materialize(row: ReviewArtifactRow) -> Result<ReviewArtifact, String> {
    let repository_generation = u64::try_from(row.repository_generation)
        .map_err(|_| "review artifact repository generation is invalid".to_string())?;
    let workspace_generation = u64::try_from(row.workspace_generation)
        .map_err(|_| "review artifact workspace generation is invalid".to_string())?;
    if row.workspace_capability_fingerprint.len() != 64
        || !row
            .workspace_capability_fingerprint
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || sha256(row.patch.as_bytes()) != row.patch_digest
        || row.changed_file_proof.0.proof_key() != row.changed_file_proof_key
    {
        return Err("review artifact evidence digest drifted; reconciliation required".to_string());
    }
    validate_files(&row.files.0, &row.changed_file_proof.0)?;
    if row.changed_file_proof.0.snapshot.repository_id.company_id != row.company_id
        || row
            .changed_file_proof
            .0
            .snapshot
            .repository_id
            .repository_id
            != row.repository_id
        || row.changed_file_proof.0.snapshot.workspace_id != row.workspace_slug
        || match row.changed_file_proof.0.snapshot.backend {
            crate::company_os::vcs_backend::VcsBackendKind::Git => "git",
            crate::company_os::vcs_backend::VcsBackendKind::Jujutsu => "jj",
        } != row.backend
        || row.changed_file_proof.0.snapshot.head_id != row.vcs_commit_id
        || row.changed_file_proof.0.snapshot.change_id != row.vcs_change_id
    {
        return Err("review artifact provenance drifted; reconciliation required".to_string());
    }
    Ok(ReviewArtifact {
        id: row.id,
        company_id: row.company_id,
        publication_request_id: row.publication_request_id,
        repository_id: row.repository_id,
        repository_generation,
        task_id: row.task_id,
        run_id: row.run_id,
        agent_id: row.agent_id,
        workspace_generation,
        workspace_slug: row.workspace_slug,
        backend: row.backend,
        root_content_digest: row.root_content_digest,
        vcs_commit_id: row.vcs_commit_id,
        vcs_change_id: row.vcs_change_id,
        patch: row.patch,
        patch_digest: row.patch_digest,
        changed_file_proof: row.changed_file_proof.0,
        changed_file_proof_key: row.changed_file_proof_key,
        files: row.files.0,
        workspace_capability_fingerprint: row.workspace_capability_fingerprint,
    })
}

pub async fn get_review_artifact(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<Option<ReviewArtifact>, String> {
    const QUERY: &str = r#"SELECT a.id,a.company_id,a.publication_request_id,
                  p.repository_id,p.repository_generation,p.task_id,p.run_id,p.agent_id,
                  p.workspace_generation,p.workspace_slug,p.backend,
                  p.content_digest AS root_content_digest,p.vcs_commit_id,p.vcs_change_id,
                  a.patch,a.patch_digest,a.changed_file_proof,a.changed_file_proof_key,a.files,
                  a.workspace_capability_fingerprint
             FROM company_vcs_review_artifacts a
             JOIN company_vcs_broker_publications p
               ON p.company_id=a.company_id AND p.request_id=a.publication_request_id
            WHERE a.company_id=$1 AND p.task_id=$2 AND p.run_id=$3 AND a.id=$4
              AND p.state='completed'"#;
    let row = sqlx::query_as::<_, ReviewArtifactRow>(QUERY)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(artifact_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| format!("review artifact lookup failed: {error}"))?;
    row.map(materialize).transpose()
}

pub(crate) async fn get_review_artifact_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<Option<ReviewArtifact>, String> {
    let row = sqlx::query_as::<_, ReviewArtifactRow>(
        r#"SELECT a.id,a.company_id,a.publication_request_id,
                  p.repository_id,p.repository_generation,p.task_id,p.run_id,p.agent_id,
                  p.workspace_generation,p.workspace_slug,p.backend,
                  p.content_digest AS root_content_digest,p.vcs_commit_id,p.vcs_change_id,
                  a.patch,a.patch_digest,a.changed_file_proof,a.changed_file_proof_key,a.files,
                  a.workspace_capability_fingerprint
             FROM company_vcs_review_artifacts a
             JOIN company_vcs_broker_publications p
               ON p.company_id=a.company_id AND p.request_id=a.publication_request_id
            WHERE a.company_id=$1 AND p.task_id=$2 AND p.run_id=$3 AND a.id=$4
              AND p.state='completed'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(artifact_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("review artifact lookup failed: {error}"))?;
    row.map(materialize).transpose()
}

pub fn router() -> Router<ConsoleState> {
    let artifact_path = "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id";
    let annotations_path = format!("{artifact_path}/annotations");
    Router::new()
        .route(artifact_path, get(get_review_artifact_http))
        .route(
            &annotations_path,
            get(list_review_artifact_annotations_http).post(create_review_artifact_annotation_http),
        )
        .route(
            &format!("{annotations_path}/:annotation_id"),
            patch(revise_review_artifact_annotation_http),
        )
        .route(
            &format!("{annotations_path}/:annotation_id/submit"),
            post(submit_review_artifact_annotation_http),
        )
        .route(
            &format!("{annotations_path}/:annotation_id/delivery"),
            post(deliver_review_artifact_annotation_http),
        )
        .route(
            "/api/company/companies/:company_id/review-annotations/:annotation_id",
            get(get_review_annotation_http),
        )
        .route(
            "/api/company/companies/:company_id/review-annotations/:annotation_id/ack",
            post(acknowledge_review_annotation_http),
        )
}

fn annotation_json(annotation: &StoredAnnotation) -> Value {
    let lifecycle = match annotation.lifecycle {
        AnnotationLifecycle::Draft => "draft",
        AnnotationLifecycle::Submitted => "submitted",
    };
    let delivery = match &annotation.delivery {
        AnnotationDelivery::NotDelivered => json!({ "state": "not_delivered" }),
        AnnotationDelivery::Delivered {
            channel_id,
            message_id,
            recipient,
            ..
        } => json!({
            "state": "delivered",
            "channel_id": channel_id,
            "message_id": message_id,
            "recipient": recipient,
            "delivered_at": annotation.delivered_at,
        }),
        AnnotationDelivery::Acknowledged {
            channel_id,
            message_id,
            recipient,
            ..
        } => json!({
            "state": "acknowledged",
            "channel_id": channel_id,
            "message_id": message_id,
            "recipient": recipient,
            "delivered_at": annotation.delivered_at,
            "acknowledged_at": annotation.acknowledged_at,
        }),
    };
    json!({
        "id": annotation.id,
        "review_artifact_id": annotation.review_artifact_id,
        "author_idempotency_key": annotation.idempotency_key,
        "principal": annotation.principal,
        "lifecycle": lifecycle,
        "submitted_at": annotation.submitted_at,
        "path": annotation.annotation.path(),
        "file_digest": annotation.annotation.file_digest(),
        "start_line": annotation.annotation.start().line,
        "end_line": annotation.annotation.end().line,
        "comment": annotation.annotation.comment(),
        "delivery": delivery,
        "authority": "annotation_only",
    })
}

fn artifact_annotation_error(
    status: StatusCode,
    error: impl Into<String>,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error": error.into(), "authority":"annotation_only"})),
    )
}

async fn require_tasks_principal_and_artifact(
    pool: &PgPool,
    headers: &HeaderMap,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<(String, ReviewArtifact), (StatusCode, Json<Value>)> {
    let mut auth_tx = pool.begin().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation authorization failed: {error}"),
        )
    })?;
    let (principal, _) = super::tool_catalog::require_governed_principal_tx(
        &mut auth_tx,
        company_id,
        headers,
        SCOPE_TASKS,
    )
    .await?;
    let artifact = get_review_artifact_tx(&mut auth_tx, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                if error.contains("reconciliation required") {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                },
                error,
            )
        })?
        .ok_or_else(|| {
            artifact_annotation_error(
                StatusCode::NOT_FOUND,
                "review artifact not found for company/task/run",
            )
        })?;
    auth_tx.commit().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation authorization was ambiguous: {error}"),
        )
    })?;
    Ok((principal, artifact))
}

/// Short handler-owned admission for annotation writes. The annotation store
/// keeps its own artifact/idempotency transactions; this seam moves the
/// canonical company lock and principal/delegation recheck out of the central
/// middleware connection before those transactions begin.
async fn admit_review_annotation_mutation(
    state: &ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation admission failed: {error}"),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation admission commit failed: {error}"),
        )
    })
}

async fn require_company_principal(
    pool: &PgPool,
    headers: &HeaderMap,
    company_id: Uuid,
) -> Result<String, (StatusCode, Json<Value>)> {
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            artifact_annotation_error(
                StatusCode::UNAUTHORIZED,
                "x-hsm-principal-token is required",
            )
        })?;
    let mut tx = pool.begin().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation authorization failed: {error}"),
        )
    })?;
    let (_, principal) = super::work_package_governance::verify_principal_token_read_only_tx(
        &mut tx, company_id, token,
    )
    .await
    .map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation authorization failed: {error}"),
        )
    })?
    .ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::UNAUTHORIZED,
            "invalid, expired, revoked, or inactive principal token",
        )
    })?;
    tx.commit().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation authorization was ambiguous: {error}"),
        )
    })?;
    Ok(principal)
}

fn bind_artifact_annotation(
    artifact: &ReviewArtifact,
    request: &CreateArtifactAnnotationRequest,
) -> Result<GovernedAnnotation, String> {
    if !matches!(request.side, DiffSide::Additions)
        || request
            .end_side
            .as_ref()
            .is_some_and(|side| !matches!(side, DiffSide::Additions))
    {
        return Err(
            "only a contiguous additions-side selection can receive an annotation".to_string(),
        );
    }
    if request.comment.is_empty() {
        return Err("annotation comment cannot be empty".to_string());
    }
    if request.comment.len() > MAX_COMMENT_BYTES {
        return Err("annotation comment exceeds 8192 bytes".to_string());
    }
    let file = artifact
        .files
        .iter()
        .find(|file| file.path == request.path)
        .ok_or_else(|| "annotation path is not part of this review artifact".to_string())?;
    if file.disposition != ReviewFileDisposition::Text {
        return Err("binary and deleted file proofs cannot receive annotations".to_string());
    }
    let line_count = u32::try_from(file.line_anchors.len())
        .map_err(|_| "review artifact line count is invalid".to_string())?;
    if request.start_line < 1
        || request.end_line < request.start_line
        || request.end_line > line_count
    {
        return Err(format!(
            "annotation range {}-{} is outside the artifact's 1-{line_count} line proof",
            request.start_line, request.end_line
        ));
    }
    let start_anchor = &file.line_anchors[(request.start_line - 1) as usize];
    let end_anchor = &file.line_anchors[(request.end_line - 1) as usize];
    for anchor in [start_anchor, end_anchor] {
        if file
            .line_anchors
            .iter()
            .filter(|candidate| *candidate == anchor)
            .count()
            != 1
        {
            return Err(
                "selected endpoint anchor is not collision-safe; refresh or select another line"
                    .to_string(),
            );
        }
    }
    let provenance = ReviewProvenance {
        scope: ReviewScope {
            company_id: artifact.company_id,
            task_id: Some(artifact.task_id),
            run_id: Some(artifact.run_id),
            attempt_id: None,
            agent_id: file.file_lease_agent_id.clone(),
            bead_id: None,
        },
        workspace_generation: artifact.workspace_generation,
        file_lease_generation: file.file_lease_generation,
        file_lease_fence_digest: file.file_lease_fence_digest.clone(),
        backend: artifact.backend.clone(),
        vcs_commit_id: artifact.vcs_commit_id.clone(),
        vcs_change_id: artifact.vcs_change_id.clone(),
        content_digest: file.file_digest.clone(),
    };
    Ok(GovernedAnnotation {
        provenance,
        path: file.path.clone(),
        file_digest: file.file_digest.clone(),
        start: AnchorRef {
            line: request.start_line,
            anchor: start_anchor.clone(),
        },
        end: AnchorRef {
            line: request.end_line,
            anchor: end_anchor.clone(),
        },
        comment: request.comment.clone(),
    })
}

async fn create_review_artifact_annotation_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(request): Json<CreateArtifactAnnotationRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admit_review_annotation_mutation(&state, &headers, &admission, company_id).await?;
    let (principal, artifact) = require_tasks_principal_and_artifact(
        pool,
        &headers,
        company_id,
        task_id,
        run_id,
        artifact_id,
    )
    .await?;

    let annotation = bind_artifact_annotation(&artifact, &request)
        .map_err(|error| artifact_annotation_error(StatusCode::BAD_REQUEST, error))?;
    let persisted = persist_artifact_annotation(
        pool,
        artifact_id,
        &request.author_idempotency_key,
        &principal,
        &annotation,
    )
    .await
    .map_err(|error| {
        let message = error.to_string();
        artifact_annotation_error(
            if message.contains("reconciliation required") || message.contains("idempotency key") {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            message,
        )
    })?;
    Ok((
        if persisted.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "annotation": {
                "id": persisted.id,
                "review_artifact_id": artifact_id,
                "lifecycle": "draft",
                "path": annotation.path(),
                "file_digest": annotation.file_digest(),
                "start_line": annotation.start().line,
                "end_line": annotation.end().line,
                "created": persisted.created,
                "authority": "annotation_only"
            },
            "governance": {
                "scope": SCOPE_TASKS,
                "principal": principal,
                "approval_authority": false,
                "task_mutation_authority": false
            }
        })),
    ))
}

async fn revise_review_artifact_annotation_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id, annotation_id)): Path<(
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        Uuid,
    )>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(request): Json<ReviseArtifactAnnotationRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admit_review_annotation_mutation(&state, &headers, &admission, company_id).await?;
    let (principal, _) = require_tasks_principal_and_artifact(
        pool,
        &headers,
        company_id,
        task_id,
        run_id,
        artifact_id,
    )
    .await?;
    let annotation = get_annotation(pool, company_id, annotation_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation lookup failed: {error}"),
            )
        })?
        .filter(|annotation| annotation.review_artifact_id == Some(artifact_id))
        .ok_or_else(|| {
            artifact_annotation_error(
                StatusCode::NOT_FOUND,
                "review annotation not found for this artifact",
            )
        })?;
    if annotation.annotation.provenance().scope.task_id != Some(task_id)
        || annotation.annotation.provenance().scope.run_id != Some(run_id)
    {
        return Err(artifact_annotation_error(
            StatusCode::CONFLICT,
            "review annotation scope no longer matches its artifact",
        ));
    }
    let revised = revise_annotation(
        pool,
        company_id,
        annotation_id,
        &principal,
        &request.comment,
    )
    .await
    .map_err(|error| {
        let message = error.to_string();
        artifact_annotation_error(
            if message.contains("does not own") {
                StatusCode::FORBIDDEN
            } else if message.contains("reconciliation required")
                || message.contains("submitted")
                || message.contains("delivered")
                || message.contains("state before")
            {
                StatusCode::CONFLICT
            } else if message.contains("between 1 and 8192") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            message,
        )
    })?;
    Ok(Json(
        json!({ "annotation": annotation_json(&revised), "authority": "annotation_only" }),
    ))
}

async fn submit_review_artifact_annotation_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id, annotation_id)): Path<(
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        Uuid,
    )>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(request): Json<SubmitArtifactAnnotationRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admit_review_annotation_mutation(&state, &headers, &admission, company_id).await?;
    let (principal, _) = require_tasks_principal_and_artifact(
        pool,
        &headers,
        company_id,
        task_id,
        run_id,
        artifact_id,
    )
    .await?;
    let annotation = get_annotation(pool, company_id, annotation_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation lookup failed: {error}"),
            )
        })?
        .filter(|annotation| annotation.review_artifact_id == Some(artifact_id))
        .ok_or_else(|| {
            artifact_annotation_error(
                StatusCode::NOT_FOUND,
                "review annotation not found for this artifact",
            )
        })?;
    if annotation.annotation.provenance().scope.task_id != Some(task_id)
        || annotation.annotation.provenance().scope.run_id != Some(run_id)
    {
        return Err(artifact_annotation_error(
            StatusCode::CONFLICT,
            "review annotation scope no longer matches its artifact",
        ));
    }
    let submitted = submit_annotation(
        pool,
        company_id,
        annotation_id,
        &principal,
        &request.submission_idempotency_key,
    )
    .await
    .map_err(|error| {
        let message = error.to_string();
        artifact_annotation_error(
            if message.contains("reconciliation required")
                || message.contains("idempotency")
                || message.contains("already bound")
            {
                StatusCode::CONFLICT
            } else if message.contains("does not own") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            message,
        )
    })?;
    let submitted_annotation = get_annotation(pool, company_id, annotation_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation readback failed: {error}"),
            )
        })?
        .ok_or_else(|| {
            artifact_annotation_error(
                StatusCode::NOT_FOUND,
                "submitted review annotation was not found",
            )
        })?;
    Ok(Json(json!({
        "annotation": annotation_json(&submitted_annotation),
        "transitioned": submitted.transitioned,
        "authority": "annotation_only",
    })))
}

async fn list_review_artifact_annotations_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let (_, _) = require_tasks_principal_and_artifact(
        pool,
        &headers,
        company_id,
        task_id,
        run_id,
        artifact_id,
    )
    .await?;
    let annotations = list_annotations_for_artifact(pool, company_id, artifact_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation readback failed: {error}"),
            )
        })?;
    Ok(Json(json!({
        "annotations": annotations.iter().map(annotation_json).collect::<Vec<_>>(),
        "authority": "annotation_only",
    })))
}

async fn deliver_review_artifact_annotation_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id, annotation_id)): Path<(
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        Uuid,
    )>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(request): Json<DeliverArtifactAnnotationRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admit_review_annotation_mutation(&state, &headers, &admission, company_id).await?;
    let (principal, _) = require_tasks_principal_and_artifact(
        pool,
        &headers,
        company_id,
        task_id,
        run_id,
        artifact_id,
    )
    .await?;
    let annotation = get_annotation(pool, company_id, annotation_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation lookup failed: {error}"),
            )
        })?
        .filter(|annotation| annotation.review_artifact_id == Some(artifact_id))
        .ok_or_else(|| {
            artifact_annotation_error(
                StatusCode::NOT_FOUND,
                "review annotation not found for this artifact",
            )
        })?;
    if annotation.annotation.provenance().scope.task_id != Some(task_id)
        || annotation.annotation.provenance().scope.run_id != Some(run_id)
    {
        return Err(artifact_annotation_error(
            StatusCode::CONFLICT,
            "review annotation scope no longer matches its artifact",
        ));
    }
    let delivered = deliver_annotation(
        pool,
        company_id,
        annotation_id,
        &principal,
        request.channel_id,
        &request.recipient,
        &request.delivery_idempotency_key,
    )
    .await
    .map_err(|error| {
        let message = error.to_string();
        artifact_annotation_error(
            if message.contains("does not own") {
                StatusCode::FORBIDDEN
            } else if message.contains("reconciliation required")
                || message.contains("different delivery request")
                || message.contains("must be explicit channel members")
                || message.contains("cannot carry")
                || message.contains("disabled")
            {
                StatusCode::CONFLICT
            } else if message.contains("not found") {
                StatusCode::NOT_FOUND
            } else if message.contains("idempotency key")
                || message.contains("principal")
                || message.contains("must be submitted")
            {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            message,
        )
    })?;
    Ok((
        if delivered.delivered {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "delivery": {
                "annotation_id": annotation_id,
                "message_id": delivered.message_id,
                "recipient": request.recipient,
                "delivered": delivered.delivered,
                "authority": "annotation_only",
            },
            "governance": {
                "approval_authority": false,
                "task_mutation_authority": false,
            }
        })),
    ))
}

async fn get_review_annotation_http(
    State(state): State<ConsoleState>,
    Path((company_id, annotation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let principal = require_company_principal(pool, &headers, company_id).await?;
    let annotation = get_annotation(pool, company_id, annotation_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation lookup failed: {error}"),
            )
        })?
        .ok_or_else(|| {
            artifact_annotation_error(StatusCode::NOT_FOUND, "review annotation not found")
        })?;
    let recipient = match &annotation.delivery {
        AnnotationDelivery::Delivered { recipient, .. }
        | AnnotationDelivery::Acknowledged { recipient, .. } => Some(recipient.as_str()),
        AnnotationDelivery::NotDelivered => None,
    };
    if annotation.principal != principal && recipient != Some(principal.as_str()) {
        return Err(artifact_annotation_error(
            StatusCode::FORBIDDEN,
            "only the annotation author or intended recipient can resolve this reference",
        ));
    }
    Ok(Json(json!({ "annotation": annotation_json(&annotation) })))
}

async fn acknowledge_review_annotation_http(
    State(state): State<ConsoleState>,
    Path((company_id, annotation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        artifact_annotation_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation acknowledgement failed to begin: {error}"),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (principal, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TASKS,
    )
    .await?;
    let acknowledged =
        acknowledge_annotation_delivery_tx(&mut tx, company_id, annotation_id, &principal)
            .await
            .map_err(|error| {
                let message = error.to_string();
                artifact_annotation_error(
                    if message.contains("only the intended") {
                        StatusCode::FORBIDDEN
                    } else if message.contains("not been delivered") {
                        StatusCode::CONFLICT
                    } else if message.contains("not found") {
                        StatusCode::NOT_FOUND
                    } else {
                        StatusCode::INTERNAL_SERVER_ERROR
                    },
                    message,
                )
            })?;
    let annotation = get_annotation_tx(&mut tx, company_id, annotation_id)
        .await
        .map_err(|error| {
            artifact_annotation_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review annotation readback failed: {error}"),
            )
        })?
        .ok_or_else(|| {
            artifact_annotation_error(StatusCode::NOT_FOUND, "review annotation not found")
        })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &principal,
        "review_annotation_acknowledged",
        "review_annotation",
        &annotation_id.to_string(),
        json!({
            "acknowledged": acknowledged,
            "principal": &principal,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        artifact_annotation_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review annotation acknowledgement was ambiguous: {error}"),
        )
    })?;
    Ok(Json(json!({
        "acknowledged": acknowledged,
        "annotation": annotation_json(&annotation),
        "authority": "annotation_only",
    })))
}

async fn get_review_artifact_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"company database not configured"})),
        )
    })?;
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"x-hsm-principal-token is required"})),
            )
        })?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":format!("review artifact authorization failed: {error}")})),
        )
    })?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":format!("review artifact authorization failed: {error}")})),
            )
        })?;
    let (token_id, principal) =
        super::work_package_governance::verify_principal_token_read_only_tx(
            &mut tx, company_id, token,
        )
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":format!("review artifact authorization failed: {error}")})),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"invalid, expired, revoked, or inactive principal token"})),
            )
        })?;
    let authorized: bool = sqlx::query_scalar(
        r#"SELECT
             EXISTS(
               SELECT 1
                 FROM company_principal_tokens token
                 JOIN company_agents agent
                   ON token.principal_kind='company_agent'
                  AND token.principal_id=agent.id
                  AND agent.company_id=token.company_id
                WHERE token.company_id=$1 AND token.id=$2
                  AND token.principal=$3 AND token.status='active'
                  AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
                  AND agent.adapter_type IS NULL
             ) OR EXISTS(
               SELECT 1
                 FROM company_principal_tokens token
                 JOIN company_delegations delegation
                   ON delegation.company_id=token.company_id
                  AND delegation.grantee_kind=token.principal_kind
                  AND delegation.grantee_id=token.principal_id
                 JOIN company_agents grantor
                   ON delegation.grantor_kind='company_agent'
                  AND delegation.grantor_id=grantor.id
                  AND grantor.company_id=delegation.company_id
                WHERE token.company_id=$1 AND token.id=$2
                  AND token.principal=$3 AND token.status='active'
                  AND delegation.status='active'
                  AND delegation.expires_at > clock_timestamp()
                  AND delegation.action_scope IN ('company_os:tasks','*')
                  AND grantor.status='active' AND lower(grantor.role) IN ('owner','admin')
                  AND grantor.adapter_type IS NULL
             )"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(&principal)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":format!("review artifact authorization failed: {error}")})),
        )
    })?;
    if !authorized {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"active owner/admin or company_os:tasks delegation required",
                "code":"owner_admin_or_tasks_delegation_required",
            })),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %task_id, %error, "review artifact refusal rollback failed");
        }
        if let Err(error) = super::execution_log::append(
            pool,
            task_id,
            company_id,
            "dispatch_refused",
            &principal,
            json!({
                "reason_code": "owner_admin_or_tasks_delegation_required",
                "surface": "review_artifact_read",
                "run_id": run_id,
                "artifact_id": artifact_id,
            }),
        )
        .await
        {
            tracing::warn!(%company_id, %task_id, %error, "review artifact refusal receipt failed");
        }
        return Err(refusal);
    }
    let artifact = get_review_artifact_tx(&mut tx, company_id, task_id, run_id, artifact_id).await;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":format!("review artifact authorization was ambiguous: {error}")})),
        )
    })?;

    match artifact {
        Ok(Some(artifact)) => Ok(Json(json!({"artifact": artifact}))),
        Ok(None) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"review artifact not found for company/task/run"})),
        )),
        Err(error) if error.contains("reconciliation required") => Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"review artifact requires reconciliation"})),
        )),
        Err(error) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error})),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::vcs_backend::{
        RepositoryIdentity, VcsBackendKind, VcsSnapshot, WorkspaceIdentity,
    };
    use axum::{
        body::{to_bytes, Body},
        http::{Method, Request},
    };
    use tower::ServiceExt;

    fn fixture() -> ReviewArtifactDraft {
        let company_id = Uuid::new_v4();
        let repository_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let repository = RepositoryIdentity::new(company_id, repository_id);
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "review-agent", 7).unwrap();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository,
            workspace,
            &"c".repeat(40),
            None,
        )
        .unwrap();
        let changed_file_proof = ChangedFileProof::new(snapshot, ["src/lib.rs"]).unwrap();
        ReviewArtifactDraft {
            company_id,
            publication_request_id: Uuid::new_v4(),
            patch: "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n".to_string(),
            changed_file_proof,
            files: vec![ReviewFileProof {
                path: "src/lib.rs".to_string(),
                file_lease_agent_id: "rlm_repl".to_string(),
                disposition: ReviewFileDisposition::Text,
                file_digest: "d".repeat(64),
                file_lease_generation: 3,
                file_lease_fence_digest: "e".repeat(64),
                anchor_len: 64,
                line_anchors: vec!["a".repeat(64)],
            }],
        }
    }

    #[test]
    fn draft_rejects_raw_locations_foreign_scope_and_unsorted_files() {
        let mut draft = fixture();
        draft.files[0].path = "https://attacker.example/diff".to_string();
        assert!(validate_draft(&draft).unwrap_err().contains("file proof"));

        let mut draft = fixture();
        draft.company_id = Uuid::new_v4();
        assert!(validate_draft(&draft)
            .unwrap_err()
            .contains("another company"));

        let mut draft = fixture();
        draft.changed_file_proof = ChangedFileProof::new(
            draft.changed_file_proof.snapshot.clone(),
            ["src/a.rs", "src/lib.rs"],
        )
        .unwrap();
        let duplicate = draft.files[0].clone();
        draft.files.insert(0, duplicate);
        assert!(validate_draft(&draft)
            .unwrap_err()
            .contains("uniquely sorted"));

        let mut draft = fixture();
        draft.changed_file_proof = ChangedFileProof::new(
            draft.changed_file_proof.snapshot.clone(),
            ["src/lib.rs", "src/missing.rs"],
        )
        .unwrap();
        assert!(validate_draft(&draft)
            .unwrap_err()
            .contains("exactly cover"));
    }

    #[test]
    fn file_proof_shapes_cover_empty_text_binary_and_deleted_content() {
        let mut empty_text = fixture();
        empty_text.files[0].file_digest = hsm_hashline::file_digest(&[]);
        empty_text.files[0].line_anchors.clear();
        assert!(validate_draft(&empty_text).is_ok());

        let mut nonempty_text_without_anchors = fixture();
        nonempty_text_without_anchors.files[0].line_anchors.clear();
        assert!(validate_draft(&nonempty_text_without_anchors)
            .unwrap_err()
            .contains("text-file proof"));

        for disposition in [
            ReviewFileDisposition::Binary,
            ReviewFileDisposition::Deleted,
        ] {
            let mut non_renderable = fixture();
            non_renderable.files[0].disposition = disposition;
            non_renderable.files[0].anchor_len = 0;
            non_renderable.files[0].line_anchors.clear();
            assert!(validate_draft(&non_renderable).is_ok());

            non_renderable.files[0].anchor_len = 64;
            non_renderable.files[0].line_anchors = vec!["a".repeat(64)];
            assert!(validate_draft(&non_renderable)
                .unwrap_err()
                .contains("cannot carry line anchors"));
        }
    }

    /// Review finding AG-3, delegation clause: a `company_os:tasks` delegation
    /// whose grantor is (or became) model-backed confers nothing, because the
    /// grantor never held owner/admin authority. The worker grantee has no
    /// standing of its own, so the delegation is its only route through the
    /// gate, which runs before any artifact lookup.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_delegation_from_a_model_backed_admin_cannot_read_review_artifacts(pool: PgPool) {
        let company_id = Uuid::new_v4();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$2)")
            .bind(company_id)
            .bind(format!("review-artifact-ag3-grantor-{company_id}"))
            .execute(&pool)
            .await
            .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'model-admin','admin','active','claude_code') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let grantee = "review-worker";
        let grantee_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
        )
        .bind(company_id)
        .bind(grantee)
        .fetch_one(&pool)
        .await
        .unwrap();
        let grantee_token = format!("hsmp_review_worker_{company_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(grantee)
        .bind(super::super::work_package_governance::hash_principal_token(
            &grantee_token,
        ))
        .bind(grantee_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'model-admin',$2,'company_os:tasks',now()+interval '1 hour',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(grantee)
        .bind(grantor_id)
        .bind(grantee_id)
        .execute(&pool)
        .await
        .unwrap();

        let task_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'review artifact guard',1)",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let uri = format!(
            "/api/company/companies/{company_id}/tasks/{task_id}/runs/{}/review-artifacts/{}",
            Uuid::new_v4(),
            Uuid::new_v4()
        );
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let read = |state: ConsoleState| {
            router().with_state(state).oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &grantee_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
        };

        let refused = read(state.clone()).await.unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let refused_body: Value =
            serde_json::from_slice(&to_bytes(refused.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            refused_body["error"],
            "active owner/admin or company_os:tasks delegation required"
        );
        let reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason_code' FROM task_events
             WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("review artifact refusal receipt");
        assert_eq!(reason, "owner_admin_or_tasks_delegation_required");

        // Positive control: the same delegation, once its grantor is human-backed,
        // clears the gate and the request reaches the (empty) artifact lookup.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(grantor_id)
            .execute(&pool)
            .await
            .unwrap();
        let cleared = read(state).await.unwrap();
        assert_eq!(cleared.status(), StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn completed_publication_records_idempotent_tenant_scoped_artifact(pool: PgPool) {
        let base = fixture();
        let company_id = base.company_id;
        let repository_id = base.changed_file_proof.snapshot.repository_id.repository_id;
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let repository = RepositoryIdentity::new(company_id, repository_id);
        let workspace =
            WorkspaceIdentity::new(repository.clone(), task_id, run_id, "review-agent", 7).unwrap();
        let workspace_slug = workspace.slug().to_string();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository,
            workspace,
            &"c".repeat(40),
            None,
        )
        .unwrap();
        let mut draft = ReviewArtifactDraft {
            changed_file_proof: ChangedFileProof::new(snapshot, ["src/lib.rs"]).unwrap(),
            ..base
        };

        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$2)")
            .bind(company_id)
            .bind(format!("review-artifact-{company_id}"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'review artifact',1)",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_runs(id,company_id,task_id,status) VALUES($1,$2,$3,'success')",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_ledger_owner")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_repositories
               (company_id,repository_id,canonical_root,backend,root_device,root_inode,generation)
               VALUES($1,$2,$3,'git',1,1,1)"#,
        )
        .bind(company_id)
        .bind(repository_id)
        .bind(format!("/tmp/review-artifact-{repository_id}"))
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_broker_publications
               (company_id,request_id,repository_id,repository_generation,task_id,run_id,
                agent_id,workspace_generation,workspace_slug,backend,state,content_digest,
                vcs_commit_id,successor_device,successor_inode,completed_at)
               VALUES($1,$2,$3,1,$4,$5,'review-agent',7,$6,'git','completed',$7,$8,1,2,now())"#,
        )
        .bind(company_id)
        .bind(draft.publication_request_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&workspace_slug)
        .bind("f".repeat(64))
        .bind("c".repeat(40))
        .execute(&mut *tx)
        .await
        .unwrap();
        let capability = VcsWorkspaceMutationCapability::from_bearer_hash(&"9".repeat(64)).unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_workspace_capabilities
               (capability_hash,company_id,repository_id,repository_generation,task_id,run_id,
                agent_id,generation,backend,workspace_slug,expires_at)
               VALUES($1,$2,$3,1,$4,$5,'review-agent',7,'git',$6,now()+interval '1 hour')"#,
        )
        .bind(capability.as_str())
        .bind(company_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&workspace_slug)
        .execute(&mut *tx)
        .await
        .unwrap();
        let lease_fence = format!("review-artifact-fence-{company_id}");
        draft.files[0].file_lease_fence_digest =
            super::super::governed_diff_review::file_lease_fence_digest(&lease_fence);
        tx.commit().await.unwrap();
        let lease_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_os_agent_file_leases
               (company_id,task_id,run_id,agent_id,path,path_key,mode,fence,generation,expires_at,released_at)
               VALUES($1,$2,$3,'rlm_repl','src/lib.rs','src/lib.rs','exclusive',$4,3,now()+interval '1 hour',now())
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&lease_fence)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_os_agent_file_lease_events
               (company_id,lease_id,path,agent_id,event,detail)
               VALUES($1,$2,'src/lib.rs','rlm_repl','edit_publish',$3)"#,
        )
        .bind(company_id)
        .bind(lease_id)
        .bind(SqlxJson(
            json!({"new_file_digest": draft.files[0].file_digest}),
        ))
        .execute(&pool)
        .await
        .unwrap();

        for (label, mutate) in [
            (
                "wrong agent",
                (
                    "another-agent",
                    3_u64,
                    draft.files[0].file_lease_fence_digest.clone(),
                    draft.files[0].file_digest.clone(),
                ),
            ),
            (
                "wrong generation",
                (
                    "rlm_repl",
                    4_u64,
                    draft.files[0].file_lease_fence_digest.clone(),
                    draft.files[0].file_digest.clone(),
                ),
            ),
            (
                "wrong fence",
                (
                    "rlm_repl",
                    3_u64,
                    "0".repeat(64),
                    draft.files[0].file_digest.clone(),
                ),
            ),
            (
                "wrong receipt digest",
                (
                    "rlm_repl",
                    3_u64,
                    draft.files[0].file_lease_fence_digest.clone(),
                    "0".repeat(64),
                ),
            ),
        ] {
            let mut refused = draft.clone();
            refused.files[0].file_lease_agent_id = mutate.0.to_string();
            refused.files[0].file_lease_generation = mutate.1;
            refused.files[0].file_lease_fence_digest = mutate.2;
            refused.files[0].file_digest = mutate.3;
            let error = record_review_artifact(&pool, &capability, &refused)
                .await
                .expect_err(label);
            assert!(
                error.contains("exact run-scoped edit-publish evidence"),
                "{label}: {error}"
            );
        }

        for (agent, generation, historical_run, with_receipt) in [
            ("missing-receipt", 4_i64, Some(run_id), false),
            ("wrong-run", 5_i64, Some(Uuid::new_v4()), true),
            ("missing-run", 6_i64, None, true),
        ] {
            let fence = format!("review-artifact-{agent}-{company_id}");
            let historical_lease_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_os_agent_file_leases
                   (company_id,task_id,run_id,agent_id,path,path_key,mode,fence,generation,expires_at,released_at)
                   VALUES($1,$2,$3,$4,'src/lib.rs','src/lib.rs','exclusive',$5,$6,now()+interval '1 hour',now())
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(task_id)
            .bind(historical_run)
            .bind(agent)
            .bind(&fence)
            .bind(generation)
            .fetch_one(&pool)
            .await
            .unwrap();
            if with_receipt {
                sqlx::query(
                    r#"INSERT INTO company_os_agent_file_lease_events
                       (company_id,lease_id,path,agent_id,event,detail)
                       VALUES($1,$2,'src/lib.rs',$3,'edit_publish',$4)"#,
                )
                .bind(company_id)
                .bind(historical_lease_id)
                .bind(agent)
                .bind(SqlxJson(
                    json!({"new_file_digest": draft.files[0].file_digest}),
                ))
                .execute(&pool)
                .await
                .unwrap();
            }
            let mut refused = draft.clone();
            refused.files[0].file_lease_agent_id = agent.to_string();
            refused.files[0].file_lease_generation = u64::try_from(generation).unwrap();
            refused.files[0].file_lease_fence_digest =
                super::super::governed_diff_review::file_lease_fence_digest(&fence);
            let error = record_review_artifact(&pool, &capability, &refused)
                .await
                .expect_err(agent);
            assert!(
                error.contains("exact run-scoped edit-publish evidence"),
                "{agent}: {error}"
            );
        }

        let first = record_review_artifact(&pool, &capability, &draft)
            .await
            .unwrap();
        let replay = record_review_artifact(&pool, &capability, &draft)
            .await
            .unwrap();
        assert_eq!(first, replay);
        let artifact = get_review_artifact(&pool, company_id, task_id, run_id, first)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(artifact.workspace_slug, workspace_slug);
        assert_eq!(artifact.patch_digest, sha256(draft.patch.as_bytes()));
        assert_eq!(
            artifact.changed_file_proof_key,
            draft.changed_file_proof.proof_key()
        );

        let principal = "review-owner";
        let principal_token = format!("hsmp_review_owner_{company_id}");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,budget_monthly_cents) VALUES($1,$2,'owner','active',100000) RETURNING id",
        )
        .bind(company_id)
        .bind(principal)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(super::super::work_package_governance::hash_principal_token(
            &principal_token,
        ))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: a token alone is no longer mutation
        // authority — the publishing owner carries an explicit tasks-scope
        // delegation. The outsider deliberately receives none.
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,$2,$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        let recipient = "review-recipient";
        let recipient_token = format!("hsmp_review_recipient_{company_id}");
        let recipient_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,budget_monthly_cents) VALUES($1,$2,'engineer','active',100000) RETURNING id",
        )
        .bind(company_id)
        .bind(recipient)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(recipient)
        .bind(super::super::work_package_governance::hash_principal_token(
            &recipient_token,
        ))
        .bind(recipient_id)
        .execute(&pool)
        .await
        .unwrap();
        // Acknowledging a delivered annotation revalidates admission against
        // `company_os:tasks`, so the recipient needs that scope too — the
        // comment above only covers the publishing owner. Granted *by* the
        // owner rather than as a self-delegation: `company_active_delegation`
        // walks to the root of the chain and requires that root's grantor to be
        // an active owner/admin, and the recipient is an `engineer`.
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,$2,$3,$4,now()+interval '1 hour',
                       'company_agent',$5,'company_agent',$6)"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(recipient)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(principal_id)
        .bind(recipient_id)
        .execute(&pool)
        .await
        .unwrap();
        let outsider = "review-outsider";
        let outsider_token = format!("hsmp_review_outsider_{company_id}");
        let outsider_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,budget_monthly_cents) VALUES($1,$2,'engineer','active',100000) RETURNING id",
        )
        .bind(company_id)
        .bind(outsider)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(outsider)
        .bind(super::super::work_package_governance::hash_principal_token(
            &outsider_token,
        ))
        .bind(outsider_id)
        .execute(&pool)
        .await
        .unwrap();
        let delivery_channel = super::super::agent_channel::ensure_channel(
            &pool,
            company_id,
            &super::super::agent_channel::ChannelSpec::Named("review-delivery".to_string()),
            principal,
        )
        .await
        .unwrap();
        super::super::agent_channel::add_named_channel_member(
            &pool,
            company_id,
            delivery_channel.id,
            recipient,
            principal,
        )
        .await
        .unwrap();
        let uri = format!(
            "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{first}"
        );
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let unauthenticated = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
        let authorized = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authorized.status(), StatusCode::OK);

        let annotation_uri = format!("{uri}/annotations");
        let annotation_request = json!({
            "path": "src/lib.rs",
            "side": "additions",
            "start_line": 1,
            "end_line": 1,
            "comment": "Rotate sk_live_1234567890abcdefghijklmnop before merging.",
            "author_idempotency_key": "artifact-author-1"
        });
        // `create/deliver/acknowledge annotation` take
        // `Extension<VerifiedMutationAdmission>`, which production supplies
        // from the `require_company_mutation_admission` middleware layered over
        // the *composed* console router. Driving the bare module router leaves
        // that extension absent, and axum turns a missing extension into a 500
        // — not the authorization outcome these assertions are about. Inject
        // the same snapshot the middleware would, per caller, so each request
        // still revalidates against the principal token in its own headers.
        let created = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&annotation_uri)
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(annotation_request.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let created_status = created.status();
        let created_body = to_bytes(created.into_body(), 1024 * 1024)
            .await
            .expect("annotation create body");
        assert_eq!(
            created_status,
            StatusCode::CREATED,
            "annotation create refused: {}",
            String::from_utf8_lossy(&created_body)
        );
        let stored: (Uuid, Uuid, String) = sqlx::query_as(
            "SELECT id,review_artifact_id,lifecycle_state
               FROM company_os_review_annotations
              WHERE company_id=$1 AND idempotency_key='artifact-author-1'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored.1, first);
        assert_eq!(stored.2, "draft");
        let annotation_id = stored.0;

        let replay = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&annotation_uri)
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(annotation_request.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::OK);

        let listed = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&annotation_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let listed_json: Value =
            serde_json::from_slice(&to_bytes(listed.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let listed_annotations = listed_json["annotations"].as_array().unwrap();
        assert_eq!(listed_annotations.len(), 1);
        assert_eq!(
            listed_annotations[0]["author_idempotency_key"],
            "artifact-author-1"
        );
        assert_eq!(listed_annotations[0]["delivery"]["state"], "not_delivered");
        let stored_comment = listed_annotations[0]["comment"].as_str().unwrap();
        assert!(stored_comment.contains("[redacted]"));
        assert!(!stored_comment.contains("sk_live_"));

        let submitted = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("{annotation_uri}/{annotation_id}/submit"))
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(
                        json!({
                            "submission_idempotency_key": "artifact-submit-1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(submitted.status(), StatusCode::OK);

        let delivery_uri = format!("{annotation_uri}/{annotation_id}/delivery");
        let delivery_request = json!({
            "channel_id": delivery_channel.id,
            "recipient": recipient,
            "delivery_idempotency_key": "artifact-delivery-1"
        });
        let delivered = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&delivery_uri)
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(delivery_request.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(delivered.status(), StatusCode::CREATED);
        let delivered_json: Value =
            serde_json::from_slice(&to_bytes(delivered.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let delivery_message_id: Uuid = delivered_json["delivery"]["message_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();

        let delivery_replay = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&delivery_uri)
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(delivery_request.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(delivery_replay.status(), StatusCode::OK);

        let messages_uri = format!(
            "/api/company/companies/{company_id}/agent-channels/{}/messages?limit=100",
            delivery_channel.id
        );
        let recipient_messages = super::super::agent_channel::router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&messages_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &recipient_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(recipient_messages.status(), StatusCode::OK);
        let messages_json: Value = serde_json::from_slice(
            &to_bytes(recipient_messages.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        let messages = messages_json["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["id"], delivery_message_id.to_string());
        assert!(!messages[0]["body"].as_str().unwrap().contains("redacted"));
        assert_eq!(
            messages[0]["attachment_refs"][0]["ref"],
            format!("company-os://review-annotations/{annotation_id}")
        );

        let resolver_uri =
            format!("/api/company/companies/{company_id}/review-annotations/{annotation_id}");
        let resolved = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&resolver_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &recipient_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resolved.status(), StatusCode::OK);
        let resolved_json: Value =
            serde_json::from_slice(&to_bytes(resolved.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(resolved_json["annotation"]["comment"], stored_comment);
        assert_eq!(
            resolved_json["annotation"]["delivery"]["state"],
            "delivered"
        );

        let outsider_resolve = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: outsider.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&resolver_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &outsider_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(outsider_resolve.status(), StatusCode::FORBIDDEN);

        let ack_uri = format!("{resolver_uri}/ack");
        let outsider_ack = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: outsider.to_string(),
                    platform_authority: false,
                },
            ))
            .layer(Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: outsider.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&ack_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &outsider_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(outsider_ack.status(), StatusCode::FORBIDDEN);
        let acknowledged = router()
            .layer(Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: recipient.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&ack_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &recipient_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let acknowledged_status = acknowledged.status();
        let acknowledged_bytes = to_bytes(acknowledged.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(
            acknowledged_status,
            StatusCode::OK,
            "acknowledge refused: {}",
            String::from_utf8_lossy(&acknowledged_bytes)
        );
        let acknowledged_json: Value = serde_json::from_slice(&acknowledged_bytes).unwrap();
        assert_eq!(acknowledged_json["acknowledged"], true);
        assert_eq!(
            acknowledged_json["annotation"]["delivery"]["state"],
            "acknowledged"
        );
        let acknowledged_replay = router()
            .layer(Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: recipient.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&ack_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &recipient_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(acknowledged_replay.status(), StatusCode::OK);
        let acknowledged_replay_json: Value = serde_json::from_slice(
            &to_bytes(acknowledged_replay.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(acknowledged_replay_json["acknowledged"], false);
        let reconnected = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&annotation_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reconnected.status(), StatusCode::OK);
        let reconnected_json: Value = serde_json::from_slice(
            &to_bytes(reconnected.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            reconnected_json["annotations"][0]["delivery"]["state"],
            "acknowledged"
        );
        assert_eq!(
            reconnected_json["annotations"][0]["comment"],
            stored_comment
        );
        let message_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_channel_messages WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(delivery_message_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(message_count, 1);
        let recipient_ack_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_channel_acks WHERE company_id=$1 AND message_id=$2 AND principal=$3",
        )
        .bind(company_id)
        .bind(delivery_message_id)
        .bind(recipient)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(recipient_ack_count, 1);

        let deletion_side = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&annotation_uri)
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(
                        json!({
                            "path": "src/lib.rs",
                            "side": "deletions",
                            "start_line": 1,
                            "end_line": 1,
                            "comment": "must fail closed",
                            "author_idempotency_key": "artifact-author-deletion"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(deletion_side.status(), StatusCode::BAD_REQUEST);

        let foreign_company_id = Uuid::new_v4();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$2)")
            .bind(foreign_company_id)
            .bind(format!("review-artifact-{foreign_company_id}"))
            .execute(&pool)
            .await
            .unwrap();
        let foreign_uri = format!(
            "/api/company/companies/{foreign_company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{first}"
        );
        let cross_tenant = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&foreign_uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cross_tenant.status(), StatusCode::UNAUTHORIZED);

        assert!(
            get_review_artifact(&pool, Uuid::new_v4(), task_id, run_id, first)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            get_review_artifact(&pool, company_id, Uuid::new_v4(), run_id, first)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            get_review_artifact(&pool, company_id, task_id, Uuid::new_v4(), first)
                .await
                .unwrap()
                .is_none()
        );

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_ledger_owner")
            .execute(&mut *tx)
            .await
            .unwrap();
        let error =
            sqlx::query("UPDATE company_vcs_review_artifacts SET patch='tampered' WHERE id=$1")
                .bind(first)
                .execute(&mut *tx)
                .await
                .unwrap_err();
        let error = error.to_string();
        assert!(error.contains("immutable") || error.contains("permission denied"));
        tx.rollback().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_workspace_admin_revoke_capability($1,$2)")
            .bind(capability.as_str())
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let revoked_annotation = router()
            .layer(axum::Extension(
                super::super::http_api::VerifiedMutationAdmission {
                    company_id,
                    actor: principal.to_string(),
                    platform_authority: false,
                },
            ))
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&annotation_uri)
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::from(
                        json!({
                            "path": "src/lib.rs",
                            "side": "additions",
                            "start_line": 1,
                            "end_line": 1,
                            "comment": "must reconcile",
                            "author_idempotency_key": "artifact-author-revoked"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoked_annotation.status(), StatusCode::CONFLICT);
        let reconciliation_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
              WHERE company_id=$1
                AND action='review_annotation_reconciliation_required'
                AND subject_type='review_artifact'
                AND subject_id=$2",
        )
        .bind(company_id)
        .bind(first.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reconciliation_count, 1);
        let revoked = record_review_artifact(&pool, &capability, &draft)
            .await
            .unwrap_err();
        assert!(revoked.contains("invalid or expired"));
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_vcs_review_artifacts WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            count, 1,
            "revoked replay must not mutate the artifact ledger"
        );

        draft.files[0].path = "../../escape".to_string();
        assert!(record_review_artifact(&pool, &capability, &draft)
            .await
            .is_err());
    }

    /// Review finding AG-3: `role` on a model-backed agent is a job title,
    /// not authority. The token-principal clause of the review-artifact read
    /// gate must exclude an agent wired to a model adapter, even though it
    /// holds no delegation and would otherwise pass on role alone. The
    /// authorization check runs before any artifact lookup, so no seeded
    /// artifact is needed to exercise it.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_read_review_artifacts(pool: PgPool) {
        let company_id = Uuid::new_v4();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$2)")
            .bind(company_id)
            .bind(format!("review-artifact-ag3-{company_id}"))
            .execute(&pool)
            .await
            .unwrap();
        let principal = "review-model-admin";
        let principal_token = format!("hsmp_review_model_admin_{company_id}");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,budget_monthly_cents) VALUES($1,$2,'admin','active',100000) RETURNING id",
        )
        .bind(company_id)
        .bind(principal)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(super::super::work_package_governance::hash_principal_token(
            &principal_token,
        ))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        // No delegation is granted: the only route to authorization is the
        // token-principal's own agent row, i.e. exactly the clause the AG-3
        // fix guarded.
        sqlx::query(
            "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("wire the admin-titled agent to a model adapter");

        let task_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'review artifact guard',1)",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let run_id = Uuid::new_v4();
        let artifact_id = Uuid::new_v4();
        let uri = format!(
            "/api/company/companies/{company_id}/tasks/{task_id}/runs/{run_id}/review-artifacts/{artifact_id}"
        );
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

        let refused = router()
            .with_state(state.clone())
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let refused_body: Value =
            serde_json::from_slice(&to_bytes(refused.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            refused_body["error"],
            "active owner/admin or company_os:tasks delegation required"
        );
        assert!(
            refused_body.get("artifact").is_none(),
            "a refused read must never carry artifact data: {refused_body}"
        );
        let reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason_code' FROM task_events
             WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("review artifact refusal receipt");
        assert_eq!(reason, "owner_admin_or_tasks_delegation_required");

        // Positive control: the identical principal, once no longer
        // model-backed, clears this exact gate — the request now reaches the
        // artifact lookup instead (there is none seeded, so 404, never the
        // authorization error above).
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(principal_id)
            .execute(&pool)
            .await
            .unwrap();
        let cleared = router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &principal_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cleared.status(), StatusCode::NOT_FOUND);
        let cleared_body: Value =
            serde_json::from_slice(&to_bytes(cleared.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_ne!(
            cleared_body["error"],
            "active owner/admin or company_os:tasks delegation required"
        );
    }
}
