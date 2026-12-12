//! Tenant-approved, reproducible inputs for local model training.

#[cfg(all(test, feature = "decision-calibration"))]
mod brain_proof;
mod model;
mod store;

use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Extension, Path, State},
    http::{header, HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use hsm_api_contract::extension::canonical_input_digest;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::http_ops::{self, VerifiedMutationAdmission, HUMAN_APPROVAL_SCOPE};
use super::work_package_governance::SCOPE_VALIDATION;
use super::{db_err, no_db, tenant_context_db_err};
use crate::console::ConsoleState;

type HttpError = (StatusCode, Json<Value>);
type MutationResponse = Result<(StatusCode, Json<Value>), HttpError>;
type PrivateResponse = Result<([(header::HeaderName, &'static str); 1], Json<Value>), HttpError>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeRequest {
    curation_ids: Vec<Uuid>,
    world_definition_names: Vec<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReviewDecision {
    Approve,
    Reject,
}

impl ReviewDecision {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRequest {
    expected_dataset_digest: String,
    decision: ReviewDecision,
    note: String,
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/model-training/datasets",
            post(propose_dataset),
        )
        .route(
            "/api/company/companies/:company_id/model-training/datasets/:dataset_id",
            get(preview_dataset),
        )
        .route(
            "/api/company/companies/:company_id/model-training/datasets/:dataset_id/review",
            post(review_dataset),
        )
        .route(
            "/api/company/companies/:company_id/model-training/datasets/:dataset_id/shards/:split",
            get(export_dataset_shard),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
}

fn failure(status: StatusCode, code: &'static str) -> HttpError {
    (status, Json(json!({"error":code,"reason_code":code})))
}

fn invalid_body(error: JsonRejection) -> HttpError {
    failure(error.status(), "invalid_training_dataset_request")
}

fn private_json(body: Value) -> PrivateResponse {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(body)))
}

pub(super) struct ApprovedTrainingInput {
    pub manifest: Value,
    pub rules: Value,
}

async fn load_approved_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    dataset_id: Uuid,
) -> Result<store::StoredDataset, HttpError> {
    let stored = store::load_tx(tx, company_id, dataset_id).await?;
    if stored.decision.as_deref() != Some("approve") {
        return Err(failure(
            StatusCode::FORBIDDEN,
            "training_dataset_approval_required",
        ));
    }
    Ok(stored)
}

pub(super) async fn current_approved_manifest_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    dataset_id: Uuid,
) -> Result<Value, HttpError> {
    let stored = load_approved_tx(tx, company_id, dataset_id).await?;
    store::require_current_tx(tx, &stored).await?;
    Ok(stored.document.0.manifest())
}

pub(super) async fn approved_training_input_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    dataset_id: Uuid,
) -> Result<ApprovedTrainingInput, HttpError> {
    let stored = load_approved_tx(tx, company_id, dataset_id).await?;
    store::require_current_tx(tx, &stored).await?;
    let dataset = stored.document.0;
    let rules = Value::Array(
        dataset
            .rules
            .iter()
            .map(|rule| json!({"name":rule.name,"source":rule.source}))
            .collect(),
    );
    Ok(ApprovedTrainingInput {
        manifest: dataset.manifest(),
        rules,
    })
}

fn validate_sources(body: &mut ProposeRequest) -> Result<(), HttpError> {
    if !(2..=model::MAX_CASES).contains(&body.curation_ids.len())
        || !(1..=model::MAX_RULES).contains(&body.world_definition_names.len())
        || body
            .world_definition_names
            .iter()
            .any(|name| name.is_empty() || name.len() > 64)
    {
        return Err(failure(
            StatusCode::BAD_REQUEST,
            "invalid_training_dataset_sources",
        ));
    }
    body.curation_ids.sort_unstable();
    body.world_definition_names.sort_unstable();
    if body.curation_ids.windows(2).any(|ids| ids[0] == ids[1])
        || body
            .world_definition_names
            .windows(2)
            .any(|names| names[0] == names[1])
    {
        return Err(failure(
            StatusCode::BAD_REQUEST,
            "duplicate_training_dataset_source",
        ));
    }
    Ok(())
}

pub(super) async fn model_training_mutation_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<(Transaction<'a, Postgres>, String, Value), HttpError> {
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| tenant_context_db_err("begin training dataset mutation", error))?;
    http_ops::lock_mutation_authority_tx(&mut tx, company_id, scope).await?;
    let (actor, governance) =
        http_ops::revalidate_mutation_admission_tx(&mut tx, headers, admission, scope).await?;
    Ok((tx, actor, governance))
}

async fn propose_dataset(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<ProposeRequest>, JsonRejection>,
) -> MutationResponse {
    let result = propose_dataset_inner(&state, company_id, &headers, &admission, body).await;
    record_mutation_refusal(&state, company_id, None, &admission.actor, &result).await;
    result
}

async fn propose_dataset_inner(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<ProposeRequest>, JsonRejection>,
) -> MutationResponse {
    let Json(mut body) = body.map_err(invalid_body)?;
    validate_sources(&mut body)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) =
        model_training_mutation_tx(pool, company_id, headers, admission, SCOPE_VALIDATION).await?;
    let dataset = store::assemble_tx(
        &mut tx,
        company_id,
        &body.curation_ids,
        &body.world_definition_names,
    )
    .await?;
    let digest = dataset.digest();
    let manifest = dataset.manifest();
    let manifest_digest = canonical_input_digest(&manifest);
    let id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_model_training_datasets(company_id,dataset_digest,document,proposed_by)
           VALUES($1,$2,$3,$4) ON CONFLICT (company_id,dataset_digest) DO NOTHING RETURNING id"#,
    )
    .bind(company_id)
    .bind(&digest)
    .bind(SqlxJson(&dataset))
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("store training dataset", error))?;
    let (id, status) = if let Some(id) = id {
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "training_dataset_proposed",
            "model_training_dataset",
            &id.to_string(),
            json!({"dataset_digest":digest,"manifest_digest":manifest_digest,"purpose":"model_training"}),
            &governance,
        )
        .await?;
        (id, StatusCode::CREATED)
    } else {
        let existing: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_model_training_datasets WHERE company_id=$1 AND dataset_digest=$2",
        )
        .bind(company_id)
        .bind(&digest)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("reuse exact training dataset", error))?;
        (existing, StatusCode::OK)
    };
    tx.commit()
        .await
        .map_err(|error| db_err("commit training dataset proposal", error))?;
    Ok((
        status,
        Json(json!({"dataset_id":id,"manifest":manifest,"manifest_digest":manifest_digest})),
    ))
}

async fn review_dataset(
    State(state): State<ConsoleState>,
    Path((company_id, dataset_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<ReviewRequest>, JsonRejection>,
) -> MutationResponse {
    let result =
        review_dataset_inner(&state, company_id, dataset_id, &headers, &admission, body).await;
    record_mutation_refusal(
        &state,
        company_id,
        Some(dataset_id),
        &admission.actor,
        &result,
    )
    .await;
    result
}

async fn review_dataset_inner(
    state: &ConsoleState,
    company_id: Uuid,
    dataset_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<ReviewRequest>, JsonRejection>,
) -> MutationResponse {
    let Json(body) = body.map_err(invalid_body)?;
    let note = body.note.trim();
    if note.is_empty() || note.len() > 4096 {
        return Err(failure(
            StatusCode::BAD_REQUEST,
            "training_dataset_review_note_required",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) =
        model_training_mutation_tx(pool, company_id, headers, admission, HUMAN_APPROVAL_SCOPE)
            .await?;
    let authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| db_err("training dataset human authority", error))?
    .filter(|human| super::agent_oversight::role_is_owner_or_admin(&human.role))
    .ok_or_else(|| {
        failure(
            StatusCode::FORBIDDEN,
            "training_dataset_human_owner_required",
        )
    })?;
    let stored = store::load_tx(&mut tx, company_id, dataset_id).await?;
    if body.expected_dataset_digest != stored.dataset_digest {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_dataset_digest_mismatch",
        ));
    }
    if stored.decision.is_some() {
        return Err(failure(
            StatusCode::CONFLICT,
            "training_dataset_review_final",
        ));
    }
    if matches!(body.decision, ReviewDecision::Approve) {
        store::require_current_tx(&mut tx, &stored).await?;
    }
    let manifest_digest = canonical_input_digest(&stored.document.0.manifest());
    let decision = body.decision.as_str();
    sqlx::query(
        r#"INSERT INTO company_model_training_dataset_reviews
               (company_id,dataset_id,dataset_digest,decision,reviewed_by,
                reviewer_membership_id,reviewer_human_identity_id,note)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(company_id)
    .bind(dataset_id)
    .bind(&stored.dataset_digest)
    .bind(decision)
    .bind(&actor)
    .bind(authority.membership_id)
    .bind(authority.human_identity_id)
    .bind(note)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("store training dataset review", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "training_dataset_reviewed",
        "model_training_dataset",
        &dataset_id.to_string(),
        json!({"dataset_digest":stored.dataset_digest,"manifest_digest":manifest_digest,"decision":decision,
            "reviewer_membership_id":authority.membership_id,"purpose":"model_training"}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit training dataset review", error))?;
    Ok((
        StatusCode::OK,
        Json(
            json!({"dataset_id":dataset_id,"dataset_digest":stored.dataset_digest,"manifest_digest":manifest_digest,"decision":decision}),
        ),
    ))
}

async fn dataset_read_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Transaction<'a, Postgres>, HttpError> {
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| tenant_context_db_err("begin training dataset read", error))?;
    http_ops::require_company_human_owner_admin_read_tx(
        &mut tx,
        company_id,
        headers,
        "training dataset",
    )
    .await?;
    Ok(tx)
}

async fn preview_dataset(
    State(state): State<ConsoleState>,
    Path((company_id, dataset_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> PrivateResponse {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = dataset_read_tx(pool, company_id, &headers).await?;
    let stored = store::load_tx(&mut tx, company_id, dataset_id).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("close training dataset preview", error))?;
    let manifest = stored.document.0.manifest();
    private_json(
        json!({"dataset_id":stored.id,"proposed_by":stored.proposed_by,
        "decision":stored.decision,"reviewed_by":stored.reviewed_by,
        "manifest_digest":canonical_input_digest(&manifest),"manifest":manifest,"document":stored.document.0}),
    )
}

async fn export_dataset_shard(
    State(state): State<ConsoleState>,
    Path((company_id, dataset_id, split)): Path<(Uuid, Uuid, model::Split)>,
    headers: HeaderMap,
) -> PrivateResponse {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = dataset_read_tx(pool, company_id, &headers).await?;
    let stored = load_approved_tx(&mut tx, company_id, dataset_id).await?;
    store::require_current_tx(&mut tx, &stored).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("close training shard export", error))?;
    private_json(stored.document.0.shard(split))
}

pub(super) async fn record_admission_refusal(
    state: &ConsoleState,
    path: &str,
    status: StatusCode,
    body: &Value,
) {
    let segments: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let (company, dataset) = match segments.as_slice() {
        ["api", "company", "companies", company, "model-training", "datasets"] => (company, None),
        ["api", "company", "companies", company, "model-training", "datasets", id, "review"] => {
            (company, id.parse::<Uuid>().ok())
        }
        _ => return,
    };
    let Ok(company) = company.parse() else { return };
    let result = Err((status, Json(body.clone())));
    record_mutation_refusal(state, company, dataset, "unauthenticated", &result).await;
}

async fn record_mutation_refusal(
    state: &ConsoleState,
    company_id: Uuid,
    dataset_id: Option<Uuid>,
    actor: &str,
    result: &MutationResponse,
) {
    if let Err((status, Json(body))) = result {
        if status.is_client_error() {
            super::http_worker::record_governance_refusal(
                state,
                company_id,
                actor,
                "training_dataset_mutation_refused",
                "model_training_dataset",
                dataset_id.unwrap_or(company_id).to_string(),
                *status,
                body,
            )
            .await;
        }
    }
}
