//! Advisory review-intelligence projection ledger.
//!
//! Every row is bound to one exact broker-published review artifact and one
//! exact model/policy/compiler configuration. These projections can guide
//! attention, but they cannot mutate the artifact, task, or approval state.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    company_os::{
        http_api::{
            lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
        },
        review_artifacts::{get_review_artifact_tx, ReviewArtifact},
        work_package_governance::SCOPE_TASKS,
    },
    console::ConsoleState,
};

const AUTHORITY: &str = "intelligence_only";
const MAX_PROJECTIONS_PER_ARTIFACT: i64 = 100;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateGenerationRequest {
    model_id: String,
    provider_route: String,
    prompt_policy_digest: String,
    compiler_protocol_version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GenerationConfig {
    model_id: String,
    provider_route: String,
    prompt_policy_digest: String,
    compiler_protocol_version: String,
}

impl CreateGenerationRequest {
    fn normalize(self) -> Result<GenerationConfig, String> {
        fn clean(label: &str, value: String, max: usize) -> Result<String, String> {
            let value = value.trim().to_string();
            if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
                return Err(format!("{label} must be 1..={max} printable bytes"));
            }
            Ok(value)
        }
        let prompt_policy_digest = self.prompt_policy_digest.trim().to_string();
        if prompt_policy_digest.len() != 64
            || !prompt_policy_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("prompt_policy_digest must be lowercase SHA-256 hex".to_string());
        }
        Ok(GenerationConfig {
            model_id: clean("model_id", self.model_id, 256)?,
            provider_route: clean("provider_route", self.provider_route, 256)?,
            prompt_policy_digest,
            compiler_protocol_version: clean(
                "compiler_protocol_version",
                self.compiler_protocol_version,
                128,
            )?,
        })
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ReviewIntelligenceProjection {
    pub id: Uuid,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub review_artifact_id: Uuid,
    pub patch_digest: String,
    pub root_content_digest: String,
    pub changed_file_proof_key: String,
    pub model_id: String,
    pub provider_route: String,
    pub prompt_policy_digest: String,
    pub compiler_protocol_version: String,
    pub generation_status: String,
    pub change_summary: Option<String>,
    pub change_type: Option<String>,
    pub blast_radius: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub latency_ms: Option<i64>,
    pub cost_evidence: Option<Value>,
    pub requested_by: String,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub proof_fresh: bool,
    pub usable_for_decision_support: bool,
    pub authority: &'static str,
}

#[derive(FromRow)]
struct ProjectionRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    review_artifact_id: Uuid,
    patch_digest: String,
    root_content_digest: String,
    changed_file_proof_key: String,
    model_id: String,
    provider_route: String,
    prompt_policy_digest: String,
    compiler_protocol_version: String,
    generation_status: String,
    change_summary: Option<String>,
    change_type: Option<String>,
    blast_radius: Option<String>,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    latency_ms: Option<i64>,
    cost_evidence: Option<SqlxJson<Value>>,
    requested_by: String,
    created_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
}

fn materialize(row: ProjectionRow, artifact: &ReviewArtifact) -> ReviewIntelligenceProjection {
    let proof_fresh = row.company_id == artifact.company_id
        && row.task_id == artifact.task_id
        && row.run_id == artifact.run_id
        && row.review_artifact_id == artifact.id
        && row.patch_digest == artifact.patch_digest
        && row.root_content_digest == artifact.root_content_digest
        && row.changed_file_proof_key == artifact.changed_file_proof_key;
    let stored_status = row.generation_status;
    let generation_status = if proof_fresh {
        stored_status.clone()
    } else {
        "stale".to_string()
    };
    ReviewIntelligenceProjection {
        id: row.id,
        company_id: row.company_id,
        task_id: row.task_id,
        run_id: row.run_id,
        review_artifact_id: row.review_artifact_id,
        patch_digest: row.patch_digest,
        root_content_digest: row.root_content_digest,
        changed_file_proof_key: row.changed_file_proof_key,
        model_id: row.model_id,
        provider_route: row.provider_route,
        prompt_policy_digest: row.prompt_policy_digest,
        compiler_protocol_version: row.compiler_protocol_version,
        generation_status,
        change_summary: row.change_summary,
        change_type: row.change_type,
        blast_radius: row.blast_radius,
        input_tokens: row.input_tokens,
        output_tokens: row.output_tokens,
        latency_ms: row.latency_ms,
        cost_evidence: row.cost_evidence.map(|value| value.0),
        requested_by: row.requested_by,
        created_at: row.created_at,
        completed_at: row.completed_at,
        proof_fresh,
        usable_for_decision_support: proof_fresh && stored_status == "completed",
        authority: AUTHORITY,
    }
}

const PROJECTION_COLUMNS: &str = r#"id,company_id,task_id,run_id,review_artifact_id,
       patch_digest,root_content_digest,changed_file_proof_key,
       model_id,provider_route,prompt_policy_digest,compiler_protocol_version,
       generation_status,change_summary,change_type,blast_radius,
       input_tokens,output_tokens,latency_ms,cost_evidence,requested_by,
       created_at,completed_at"#;

async fn insert_generation_tx(
    tx: &mut Transaction<'_, Postgres>,
    artifact: &ReviewArtifact,
    config: &GenerationConfig,
    requested_by: &str,
) -> Result<(ProjectionRow, bool), sqlx::Error> {
    let inserted_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_review_intelligence_projections
                  (company_id,task_id,run_id,review_artifact_id,
                   patch_digest,root_content_digest,changed_file_proof_key,
                   model_id,provider_route,prompt_policy_digest,
                   compiler_protocol_version,requested_by)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           ON CONFLICT (
               company_id,review_artifact_id,patch_digest,root_content_digest,
               changed_file_proof_key,model_id,provider_route,
               prompt_policy_digest,compiler_protocol_version
           ) DO NOTHING
           RETURNING id"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.task_id)
    .bind(artifact.run_id)
    .bind(artifact.id)
    .bind(&artifact.patch_digest)
    .bind(&artifact.root_content_digest)
    .bind(&artifact.changed_file_proof_key)
    .bind(&config.model_id)
    .bind(&config.provider_route)
    .bind(&config.prompt_policy_digest)
    .bind(&config.compiler_protocol_version)
    .bind(requested_by)
    .fetch_optional(&mut **tx)
    .await?;
    let created = inserted_id.is_some();
    let id = if let Some(id) = inserted_id {
        id
    } else {
        sqlx::query_scalar(
            r#"SELECT id FROM company_review_intelligence_projections
                WHERE company_id=$1 AND review_artifact_id=$2
                  AND patch_digest=$3 AND root_content_digest=$4
                  AND changed_file_proof_key=$5 AND model_id=$6
                  AND provider_route=$7 AND prompt_policy_digest=$8
                  AND compiler_protocol_version=$9"#,
        )
        .bind(artifact.company_id)
        .bind(artifact.id)
        .bind(&artifact.patch_digest)
        .bind(&artifact.root_content_digest)
        .bind(&artifact.changed_file_proof_key)
        .bind(&config.model_id)
        .bind(&config.provider_route)
        .bind(&config.prompt_policy_digest)
        .bind(&config.compiler_protocol_version)
        .fetch_one(&mut **tx)
        .await?
    };
    let query = format!(
        "SELECT {PROJECTION_COLUMNS} FROM company_review_intelligence_projections WHERE id=$1"
    );
    let row = sqlx::query_as(&query).bind(id).fetch_one(&mut **tx).await?;
    Ok((row, created))
}

async fn list_projection_rows(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<Vec<ProjectionRow>, sqlx::Error> {
    let query = format!(
        "SELECT {PROJECTION_COLUMNS} FROM company_review_intelligence_projections \
         WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND review_artifact_id=$4 \
         ORDER BY created_at DESC, id DESC LIMIT $5"
    );
    sqlx::query_as(&query)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(artifact_id)
        .bind(MAX_PROJECTIONS_PER_ARTIFACT)
        .fetch_all(pool)
        .await
}

async fn get_projection_row(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
    generation_id: Uuid,
) -> Result<Option<ProjectionRow>, sqlx::Error> {
    let query = format!(
        "SELECT {PROJECTION_COLUMNS} FROM company_review_intelligence_projections \
         WHERE company_id=$1 AND task_id=$2 AND run_id=$3 \
           AND review_artifact_id=$4 AND id=$5"
    );
    sqlx::query_as(&query)
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(artifact_id)
        .bind(generation_id)
        .fetch_optional(pool)
        .await
}

fn intelligence_error(status: StatusCode, error: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({"error":error.into(), "authority":AUTHORITY})),
    )
}

pub(crate) async fn authorize_artifact_read(
    pool: &PgPool,
    headers: &HeaderMap,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    artifact_id: Uuid,
) -> Result<ReviewArtifact, (StatusCode, Json<Value>)> {
    let mut tx = pool.begin().await.map_err(|error| {
        intelligence_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review intelligence authorization failed: {error}"),
        )
    })?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            intelligence_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review intelligence authorization failed: {error}"),
            )
        })?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        headers,
        SCOPE_TASKS,
    )
    .await?;
    let artifact = get_review_artifact_tx(&mut tx, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            intelligence_error(
                if error.contains("reconciliation required") {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                },
                error,
            )
        })?
        .ok_or_else(|| {
            intelligence_error(
                StatusCode::NOT_FOUND,
                "review artifact not found for company/task/run",
            )
        })?;
    tx.commit().await.map_err(|error| {
        intelligence_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review intelligence authorization was ambiguous: {error}"),
        )
    })?;
    Ok(artifact)
}

pub(crate) async fn load_projection_bound(
    pool: &PgPool,
    artifact: &ReviewArtifact,
    generation_id: Uuid,
) -> Result<Option<ReviewIntelligenceProjection>, sqlx::Error> {
    Ok(get_projection_row(
        pool,
        artifact.company_id,
        artifact.task_id,
        artifact.run_id,
        artifact.id,
        generation_id,
    )
    .await?
    .map(|row| materialize(row, artifact)))
}

pub fn router() -> Router<ConsoleState> {
    let base = "/api/company/companies/:company_id/tasks/:task_id/runs/:run_id/review-artifacts/:artifact_id/intelligence";
    Router::new()
        .route(base, get(list_intelligence_http))
        .route(&format!("{base}/generations"), post(create_generation_http))
        .route(
            &format!("{base}/generations/:generation_id"),
            get(get_generation_http),
        )
}

async fn list_intelligence_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        intelligence_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let artifact =
        authorize_artifact_read(pool, &headers, company_id, task_id, run_id, artifact_id).await?;
    let projections = list_projection_rows(pool, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            intelligence_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review intelligence lookup failed: {error}"),
            )
        })?
        .into_iter()
        .map(|row| materialize(row, &artifact))
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "projections": projections,
        "authority": AUTHORITY,
        "full_diff_authoritative": true,
    })))
}

async fn get_generation_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id, generation_id)): Path<(
        Uuid,
        Uuid,
        Uuid,
        Uuid,
        Uuid,
    )>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        intelligence_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    let artifact =
        authorize_artifact_read(pool, &headers, company_id, task_id, run_id, artifact_id).await?;
    let row = get_projection_row(
        pool,
        company_id,
        task_id,
        run_id,
        artifact_id,
        generation_id,
    )
    .await
    .map_err(|error| {
        intelligence_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review intelligence lookup failed: {error}"),
        )
    })?
    .ok_or_else(|| {
        intelligence_error(
            StatusCode::NOT_FOUND,
            "review intelligence generation not found for company/task/run/artifact",
        )
    })?;
    Ok(Json(json!({
        "projection": materialize(row, &artifact),
        "authority": AUTHORITY,
        "full_diff_authoritative": true,
    })))
}

async fn create_generation_http(
    State(state): State<ConsoleState>,
    Path((company_id, task_id, run_id, artifact_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(request): Json<CreateGenerationRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(|| {
        intelligence_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "company database not configured",
        )
    })?;
    admission.require_company(company_id)?;
    let config = request
        .normalize()
        .map_err(|error| intelligence_error(StatusCode::BAD_REQUEST, error))?;
    let mut tx = pool.begin().await.map_err(|error| {
        intelligence_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review intelligence transaction failed: {error}"),
        )
    })?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (principal, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let artifact = get_review_artifact_tx(&mut tx, company_id, task_id, run_id, artifact_id)
        .await
        .map_err(|error| {
            intelligence_error(
                if error.contains("reconciliation required") {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                },
                error,
            )
        })?
        .ok_or_else(|| {
            intelligence_error(
                StatusCode::NOT_FOUND,
                "review artifact not found for company/task/run",
            )
        })?;
    let (row, created) = insert_generation_tx(&mut tx, &artifact, &config, &principal)
        .await
        .map_err(|error| {
            intelligence_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("review intelligence generation failed: {error}"),
            )
        })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &principal,
        "review_intelligence_generation_requested",
        "review_intelligence_generation",
        &row.id.to_string(),
        json!({
            "task_id": task_id,
            "run_id": run_id,
            "review_artifact_id": artifact_id,
            "model_id": &config.model_id,
            "provider_route": &config.provider_route,
            "prompt_policy_digest": &config.prompt_policy_digest,
            "compiler_protocol_version": &config.compiler_protocol_version,
            "created": created,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        intelligence_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review intelligence generation commit was ambiguous: {error}"),
        )
    })?;
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "projection": materialize(row, &artifact),
            "created": created,
            "authority": AUTHORITY,
            "full_diff_authoritative": true,
        })),
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::company_os::{
        review_artifacts::{ReviewFileDisposition, ReviewFileProof},
        vcs_backend::{
            ChangedFileProof, RepositoryIdentity, VcsBackendKind, VcsSnapshot, WorkspaceIdentity,
        },
    };
    use axum::{
        body::{to_bytes, Body},
        http::{Method, Request},
    };
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;

    #[test]
    fn generation_config_is_bounded_and_canonical() {
        let config = CreateGenerationRequest {
            model_id: "  gpt-review  ".into(),
            provider_route: "openai/responses".into(),
            prompt_policy_digest: "a".repeat(64),
            compiler_protocol_version: " reading-diff/v1 ".into(),
        }
        .normalize()
        .unwrap();
        assert_eq!(config.model_id, "gpt-review");
        assert_eq!(config.compiler_protocol_version, "reading-diff/v1");

        let error = CreateGenerationRequest {
            model_id: "model".into(),
            provider_route: "route".into(),
            prompt_policy_digest: "A".repeat(64),
            compiler_protocol_version: "v1".into(),
        }
        .normalize()
        .unwrap_err();
        assert!(error.contains("lowercase SHA-256"));
    }

    pub(crate) async fn seed_artifact(pool: &PgPool) -> ReviewArtifact {
        let company_id = Uuid::new_v4();
        let repository_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let publication_request_id = Uuid::new_v4();
        let repository = RepositoryIdentity::new(company_id, repository_id);
        let workspace = WorkspaceIdentity::new(
            repository.clone(),
            task_id,
            run_id,
            "review-intelligence-agent",
            1,
        )
        .unwrap();
        let workspace_slug = workspace.slug().to_string();
        let snapshot = VcsSnapshot::new(
            VcsBackendKind::Git,
            repository,
            workspace,
            &"c".repeat(40),
            None,
        )
        .unwrap();
        let changed_file_proof = ChangedFileProof::new(snapshot, ["src/lib.rs"]).unwrap();
        let changed_file_proof_key = changed_file_proof.proof_key();
        let patch = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n".to_string();
        let patch_digest = format!("{:x}", Sha256::digest(patch.as_bytes()));
        let root_content_digest = "f".repeat(64);
        let files = vec![ReviewFileProof {
            path: "src/lib.rs".to_string(),
            file_lease_agent_id: "review-intelligence-agent".to_string(),
            disposition: ReviewFileDisposition::Text,
            file_digest: "d".repeat(64),
            file_lease_generation: 1,
            file_lease_fence_digest: "e".repeat(64),
            anchor_len: 64,
            line_anchors: vec!["a".repeat(64)],
        }];

        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$2)")
            .bind(company_id)
            .bind(format!("review-intelligence-{company_id}"))
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tasks(id,company_id,title,display_number,state) \
             VALUES($1,$2,'review intelligence',1,'open')",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_runs(id,company_id,task_id,status) VALUES($1,$2,$3,'success')",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .execute(pool)
        .await
        .unwrap();

        let mut ledger = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_ledger_owner")
            .execute(&mut *ledger)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_repositories
               (company_id,repository_id,canonical_root,backend,root_device,root_inode,generation)
               VALUES($1,$2,$3,'git',1,1,1)"#,
        )
        .bind(company_id)
        .bind(repository_id)
        .bind(format!("/tmp/review-intelligence-{repository_id}"))
        .execute(&mut *ledger)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_vcs_broker_publications
               (company_id,request_id,repository_id,repository_generation,task_id,run_id,
                agent_id,workspace_generation,workspace_slug,backend,state,content_digest,
                vcs_commit_id,successor_device,successor_inode,completed_at)
               VALUES($1,$2,$3,1,$4,$5,'review-intelligence-agent',1,$6,'git','completed',
                      $7,$8,1,2,now())"#,
        )
        .bind(company_id)
        .bind(publication_request_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(&workspace_slug)
        .bind(&root_content_digest)
        .bind("c".repeat(40))
        .execute(&mut *ledger)
        .await
        .unwrap();
        let artifact_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_vcs_review_artifacts
               (company_id,publication_request_id,patch,patch_digest,changed_file_proof,
                changed_file_proof_key,files,workspace_capability_fingerprint)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id"#,
        )
        .bind(company_id)
        .bind(publication_request_id)
        .bind(&patch)
        .bind(&patch_digest)
        .bind(SqlxJson(serde_json::to_value(&changed_file_proof).unwrap()))
        .bind(&changed_file_proof_key)
        .bind(SqlxJson(serde_json::to_value(&files).unwrap()))
        .bind("9".repeat(64))
        .fetch_one(&mut *ledger)
        .await
        .unwrap();
        let manifest =
            crate::company_os::review_manifest::parse_diff_manifest(&patch, &patch_digest).unwrap();
        sqlx::query(
            r#"INSERT INTO company_review_artifact_manifests
               (company_id,review_artifact_id,patch_digest,manifest_digest,manifest)
               VALUES($1,$2,$3,$4,$5)"#,
        )
        .bind(company_id)
        .bind(artifact_id)
        .bind(&patch_digest)
        .bind(&manifest.manifest_digest)
        .bind(SqlxJson(serde_json::to_value(&manifest).unwrap()))
        .execute(&mut *ledger)
        .await
        .unwrap();
        ledger.commit().await.unwrap();

        ReviewArtifact {
            id: artifact_id,
            company_id,
            publication_request_id,
            repository_id,
            repository_generation: 1,
            task_id,
            run_id,
            agent_id: "review-intelligence-agent".to_string(),
            workspace_generation: 1,
            workspace_slug,
            backend: "git".to_string(),
            root_content_digest,
            vcs_commit_id: "c".repeat(40),
            vcs_change_id: None,
            patch,
            patch_digest,
            changed_file_proof,
            changed_file_proof_key,
            files,
            workspace_capability_fingerprint: "9".repeat(64),
        }
    }

    pub(crate) async fn seed_owner(pool: &PgPool, company_id: Uuid) -> String {
        let principal = "review-owner";
        let token = format!("hsmp_review_intelligence_{company_id}");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,budget_monthly_cents) \
             VALUES($1,$2,'owner','active',100000) RETURNING id",
        )
        .bind(company_id)
        .bind(principal)
        .fetch_one(pool)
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
            &token,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: the review lanes call task-scoped
        // mutations, so the owner needs company_os:tasks delegated.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        token
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn projection_ledger_is_idempotent_scoped_stale_and_non_authoritative(pool: PgPool) {
        let artifact = seed_artifact(&pool).await;
        let owner_token = seed_owner(&pool, artifact.company_id).await;
        let config = GenerationConfig {
            model_id: "review-model".to_string(),
            provider_route: "canonical/model-gateway".to_string(),
            prompt_policy_digest: "a".repeat(64),
            compiler_protocol_version: "review-intelligence/v1".to_string(),
        };
        let task_state_before: String =
            sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(artifact.company_id)
                .bind(artifact.task_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *tx)
            .await
            .unwrap();
        let (first, created) = insert_generation_tx(&mut tx, &artifact, &config, "review-owner")
            .await
            .unwrap();
        assert!(created);
        let first_id = first.id;
        tx.commit().await.unwrap();

        let mut retry_tx = pool.begin().await.unwrap();
        let (retry, retry_created) =
            insert_generation_tx(&mut retry_tx, &artifact, &config, "another-actor")
                .await
                .unwrap();
        retry_tx.commit().await.unwrap();
        assert!(!retry_created);
        assert_eq!(retry.id, first_id);
        assert_eq!(retry.requested_by, "review-owner");

        let mut readonly = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_readonly")
            .execute(&mut *readonly)
            .await
            .unwrap();
        let readonly_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_review_intelligence_projections \
             WHERE company_id=$1 AND review_artifact_id=$2",
        )
        .bind(artifact.company_id)
        .bind(artifact.id)
        .fetch_one(&mut *readonly)
        .await
        .unwrap();
        readonly.rollback().await.unwrap();
        assert_eq!(readonly_count, 1);

        let mut alternate = config.clone();
        alternate.model_id = "second-review-model".to_string();
        let mut alternate_tx = pool.begin().await.unwrap();
        let (second, second_created) =
            insert_generation_tx(&mut alternate_tx, &artifact, &alternate, "review-owner")
                .await
                .unwrap();
        alternate_tx.commit().await.unwrap();
        assert!(second_created);
        assert_ne!(second.id, first_id);

        assert!(
            get_projection_row(
                &pool,
                Uuid::new_v4(),
                artifact.task_id,
                artifact.run_id,
                artifact.id,
                first_id,
            )
            .await
            .unwrap()
            .is_none(),
            "a foreign company scope must not resolve the projection"
        );
        assert!(
            get_projection_row(
                &pool,
                artifact.company_id,
                Uuid::new_v4(),
                artifact.run_id,
                artifact.id,
                first_id,
            )
            .await
            .unwrap()
            .is_none(),
            "a foreign task scope must not resolve the projection"
        );

        let mutation_error = sqlx::query(
            "UPDATE company_review_intelligence_projections \
             SET patch_digest=$2 WHERE company_id=$1 AND id=$3",
        )
        .bind(artifact.company_id)
        .bind("0".repeat(64))
        .bind(first_id)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(mutation_error.to_string().contains("binding is immutable"));

        // Simulate at-rest corruption below the normal trigger boundary, then
        // prove reads refuse to treat the mismatched projection as fresh.
        sqlx::query("ALTER TABLE company_review_intelligence_projections DISABLE TRIGGER USER")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE company_review_intelligence_projections \
             SET root_content_digest=$2 WHERE company_id=$1 AND id=$3",
        )
        .bind(artifact.company_id)
        .bind("0".repeat(64))
        .bind(first_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("ALTER TABLE company_review_intelligence_projections ENABLE TRIGGER USER")
            .execute(&pool)
            .await
            .unwrap();
        let stale = get_projection_row(
            &pool,
            artifact.company_id,
            artifact.task_id,
            artifact.run_id,
            artifact.id,
            first_id,
        )
        .await
        .unwrap()
        .unwrap();
        let stale = materialize(stale, &artifact);
        assert_eq!(stale.generation_status, "stale");
        assert!(!stale.proof_fresh);
        assert!(!stale.usable_for_decision_support);
        assert_eq!(stale.authority, "intelligence_only");

        let task_state_after: String =
            sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(artifact.company_id)
                .bind(artifact.task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(task_state_before, task_state_after);
        assert_eq!(task_state_after, "open");

        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let admission = VerifiedMutationAdmission {
            company_id: artifact.company_id,
            actor: "review-owner".to_string(),
            platform_authority: false,
        };
        let service = || {
            router()
                .with_state(state.clone())
                .layer(Extension(admission.clone()))
        };
        let base = format!(
            "/api/company/companies/{}/tasks/{}/runs/{}/review-artifacts/{}/intelligence",
            artifact.company_id, artifact.task_id, artifact.run_id, artifact.id
        );
        let generation_body = json!({
            "model_id":"http-review-model",
            "provider_route":"canonical/model-gateway",
            "prompt_policy_digest":"b".repeat(64),
            "compiler_protocol_version":"review-intelligence/v1"
        });
        let post_generation = || {
            Request::builder()
                .method(Method::POST)
                .uri(format!("{base}/generations"))
                .header("content-type", "application/json")
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    &owner_token,
                )
                .body(Body::from(generation_body.to_string()))
                .unwrap()
        };
        let created = service().oneshot(post_generation()).await.unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let created_json: Value =
            serde_json::from_slice(&to_bytes(created.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(created_json["authority"], "intelligence_only");
        assert_eq!(created_json["projection"]["authority"], "intelligence_only");
        assert_eq!(created_json["projection"]["proof_fresh"], true);
        assert_eq!(created_json["full_diff_authoritative"], true);

        let replay = service().oneshot(post_generation()).await.unwrap();
        assert_eq!(replay.status(), StatusCode::OK);
        let replay_json: Value =
            serde_json::from_slice(&to_bytes(replay.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            replay_json["projection"]["id"],
            created_json["projection"]["id"]
        );
        assert_eq!(replay_json["created"], false);

        let listed = service()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(&base)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &owner_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let listed_json: Value =
            serde_json::from_slice(&to_bytes(listed.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(listed_json["authority"], "intelligence_only");
        assert!(listed_json["projections"].as_array().unwrap().len() >= 3);

        let foreign_admission = VerifiedMutationAdmission {
            company_id: Uuid::new_v4(),
            actor: "review-owner".to_string(),
            platform_authority: false,
        };
        let refused = router()
            .with_state(state)
            .layer(Extension(foreign_admission))
            .oneshot(post_generation())
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    }
}
