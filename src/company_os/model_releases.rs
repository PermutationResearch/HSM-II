//! Company authority over evaluated local checkpoints and their serving history.

mod artifacts;
#[cfg(test)]
pub(super) mod brain_proof;
mod evidence;
mod runtime;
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
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::http_ops::{self, VerifiedMutationAdmission, HUMAN_APPROVAL_SCOPE};
use super::work_package_governance::{SCOPE_TASKS, SCOPE_VALIDATION};
use super::{db_err, no_db, tenant_context_db_err, training_datasets};
use crate::console::ConsoleState;
use artifacts::StagedRelease;

type HttpError = (StatusCode, Json<Value>);
type Response = Result<(StatusCode, Json<Value>), HttpError>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeRelease {
    dataset_id: Uuid,
    checkpoint_digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeRelease {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    expected_active_release_id: Option<Uuid>,
    expected_evidence_digest: String,
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InferRequest {
    prompt: String,
    #[serde(default)]
    conditions: Vec<String>,
    max_tokens: Option<u16>,
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/model-training/releases",
            post(propose_release),
        )
        .route(
            "/api/company/companies/:company_id/model-training/releases/:release_id",
            get(get_release),
        )
        .route(
            "/api/company/companies/:company_id/model-training/releases/:release_id/activate",
            post(activate_release),
        )
        .route(
            "/api/company/companies/:company_id/model-training/releases/:release_id/rollback",
            post(rollback_release),
        )
        .route(
            "/api/company/companies/:company_id/model-training/active-release",
            get(active_release),
        )
        .route(
            "/api/company/companies/:company_id/model-training/inference",
            post(infer_from_release),
        )
        .layer(DefaultBodyLimit::max(32 * 1024))
}

fn failure(status: StatusCode, code: &'static str) -> HttpError {
    (status, Json(json!({"error":code,"reason_code":code})))
}

fn invalid_body(error: JsonRejection) -> HttpError {
    failure(error.status(), "invalid_local_model_release_request")
}

async fn propose_release(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<ProposeRelease>, JsonRejection>,
) -> Response {
    let result = propose_release_inner(&state, company, &headers, &admission, body).await;
    record_refusal(&state, company, None, &admission.actor, &result).await;
    result
}

async fn propose_release_inner(
    state: &ConsoleState,
    company: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<ProposeRelease>, JsonRejection>,
) -> Response {
    let Json(body) = body.map_err(invalid_body)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) = super::training_datasets::model_training_mutation_tx(
        pool,
        company,
        headers,
        admission,
        SCOPE_VALIDATION,
    )
    .await?;
    let manifest =
        training_datasets::current_approved_manifest_tx(&mut tx, company, body.dataset_id).await?;
    let staged = StagedRelease::open(company, &body.checkpoint_digest).await?;
    let (training, evaluation) = staged.receipts().await?;
    let evidence = evidence::verify(
        &training,
        &evaluation,
        &manifest,
        company,
        &body.checkpoint_digest,
        None,
    )
    .map_err(|code| failure(StatusCode::CONFLICT, code))?;
    staged
        .verify_adapter(&evidence.config_digest, &evidence.weights_digest)
        .await?;
    staged.base(&evidence.base_digest).await?;
    let evidence_digest = canonical_input_digest(&json!(evidence));
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_model_releases(company_id,dataset_id,checkpoint_digest,evidence_digest,evidence,proposed_by)
           VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT (company_id,evidence_digest) DO NOTHING RETURNING id"#,
    )
    .bind(company).bind(body.dataset_id).bind(&evidence.checkpoint_digest).bind(&evidence_digest)
    .bind(SqlxJson(&evidence)).bind(&actor).fetch_optional(&mut *tx).await
    .map_err(|error| db_err("store local model release candidate", error))?;
    let (id, status) = if let Some(id) = inserted {
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx, company, &actor, "local_model_release_proposed", "model_release", &id.to_string(),
            json!({"dataset_id":body.dataset_id,"evidence_digest":evidence_digest,
                "checkpoint_digest":evidence.checkpoint_digest,"evaluation_receipt_digest":evidence.evaluation_receipt_digest}),
            &governance,
        ).await?;
        (id, StatusCode::CREATED)
    } else {
        let id = sqlx::query_scalar(
            "SELECT id FROM company_model_releases WHERE company_id=$1 AND evidence_digest=$2",
        )
        .bind(company)
        .bind(&evidence_digest)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("reuse local model release candidate", error))?;
        (id, StatusCode::OK)
    };
    tx.commit()
        .await
        .map_err(|error| db_err("commit local model release candidate", error))?;
    Ok((
        status,
        Json(json!({"release_id":id,"evidence_digest":evidence_digest,"evidence":evidence})),
    ))
}

#[derive(Clone, Copy)]
enum Transition {
    Activate,
    Rollback,
}

impl Transition {
    fn kind(self) -> &'static str {
        match self {
            Self::Activate => "activate",
            Self::Rollback => "rollback",
        }
    }
    fn action(self) -> &'static str {
        match self {
            Self::Activate => "local_model_release_activated",
            Self::Rollback => "local_model_release_rolled_back",
        }
    }
}

async fn activate_release(
    State(state): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<ChangeRelease>, JsonRejection>,
) -> Response {
    let result = transition_release(
        &state,
        company,
        id,
        &headers,
        &admission,
        body,
        Transition::Activate,
    )
    .await;
    record_refusal(&state, company, Some(id), &admission.actor, &result).await;
    result
}

async fn rollback_release(
    State(state): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<ChangeRelease>, JsonRejection>,
) -> Response {
    let result = transition_release(
        &state,
        company,
        id,
        &headers,
        &admission,
        body,
        Transition::Rollback,
    )
    .await;
    record_refusal(&state, company, Some(id), &admission.actor, &result).await;
    result
}

async fn transition_release(
    state: &ConsoleState,
    company: Uuid,
    id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<ChangeRelease>, JsonRejection>,
    transition: Transition,
) -> Response {
    let Json(body) = body.map_err(invalid_body)?;
    let note = body.note.trim();
    if note.is_empty() || note.len() > 4096 {
        return Err(failure(
            StatusCode::BAD_REQUEST,
            "local_release_decision_note_required",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) = super::training_datasets::model_training_mutation_tx(
        pool,
        company,
        headers,
        admission,
        HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let human = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| db_err("local release human approval", error))?
    .filter(|human| super::agent_oversight::role_is_owner_or_admin(&human.role))
    .ok_or_else(|| failure(StatusCode::FORBIDDEN, "local_release_human_owner_required"))?;
    let head = store::head_tx(&mut tx, company).await?;
    let (sequence, previous) =
        store::next_position(head.as_ref(), body.expected_active_release_id, id)?;
    let release = store::load_tx(&mut tx, company, id).await?;
    if body.expected_evidence_digest != release.evidence_digest {
        return Err(failure(
            StatusCode::CONFLICT,
            "local_release_evidence_digest_mismatch",
        ));
    }
    let evidence = &release.evidence.0;
    let staged = StagedRelease::open(company, &release.checkpoint_digest).await?;
    let manifest = match transition {
        Transition::Activate => {
            training_datasets::current_approved_manifest_tx(&mut tx, company, release.dataset_id)
                .await?
        }
        Transition::Rollback => {
            if previous.is_none() || !store::has_served_tx(&mut tx, company, id).await? {
                return Err(failure(
                    StatusCode::CONFLICT,
                    "local_release_rollback_target_not_previously_active",
                ));
            }
            training_datasets::approved_training_input_tx(&mut tx, company, release.dataset_id)
                .await?
                .manifest
        }
    };
    let (training, evaluation) = staged.receipts().await?;
    let current = evidence::verify(
        &training,
        &evaluation,
        &manifest,
        company,
        &release.checkpoint_digest,
        Some(transition),
    )
    .map_err(|code| failure(StatusCode::CONFLICT, code))?;
    if canonical_input_digest(&json!(current)) != release.evidence_digest {
        return Err(failure(
            StatusCode::CONFLICT,
            "local_release_evidence_digest_mismatch",
        ));
    }
    staged
        .verify_adapter(&evidence.config_digest, &evidence.weights_digest)
        .await?;
    staged.base(&evidence.base_digest).await?;
    sqlx::query(
        r#"INSERT INTO company_model_release_events(company_id,sequence,kind,release_id,previous_release_id,decision_by,decision_membership_id,note)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8)"#,
    ).bind(company).bind(sequence).bind(transition.kind()).bind(id).bind(previous).bind(&actor)
        .bind(human.membership_id).bind(note).execute(&mut *tx).await
        .map_err(|error| db_err("append local model release decision", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx, company, &actor, transition.action(), "model_release", &id.to_string(),
        json!({"sequence":sequence,"previous_release_id":previous,"evidence_digest":release.evidence_digest,
            "checkpoint_digest":release.checkpoint_digest,"decision_membership_id":human.membership_id}),
        &governance,
    ).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit local model release decision", error))?;
    Ok((
        StatusCode::OK,
        Json(
            json!({"active_release_id":id,"previous_release_id":previous,"sequence":sequence,
        "checkpoint_digest":release.checkpoint_digest,"evidence_digest":release.evidence_digest}),
        ),
    ))
}

async fn active_release(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
) -> Result<([(header::HeaderName, &'static str); 1], Json<Value>), HttpError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|error| tenant_context_db_err("read active local model release", error))?;
    http_ops::require_company_human_owner_admin_read_tx(
        &mut tx,
        company,
        &headers,
        "active model release",
    )
    .await?;
    let head = store::head_tx(&mut tx, company).await?;
    let active = if let Some(head) = head {
        let record = store::load_tx(&mut tx, company, head.release_id).await?;
        json!({"head":head,"proposed_by":record.proposed_by,"checkpoint_digest":record.checkpoint_digest,
            "dataset_id":record.dataset_id,"evidence_digest":record.evidence_digest,"evidence":record.evidence.0})
    } else {
        Value::Null
    };
    tx.commit()
        .await
        .map_err(|error| db_err("close active release read", error))?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"active":active})),
    ))
}

async fn get_release(
    State(state): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<([(header::HeaderName, &'static str); 1], Json<Value>), HttpError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|error| tenant_context_db_err("read local model release candidate", error))?;
    http_ops::require_company_human_owner_admin_read_tx(
        &mut tx,
        company,
        &headers,
        "model release candidate",
    )
    .await?;
    let release = store::load_tx(&mut tx, company, id).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("close local release candidate read", error))?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(
            json!({"release_id":release.id,"proposed_by":release.proposed_by,
        "checkpoint_digest":release.checkpoint_digest,"dataset_id":release.dataset_id,
        "evidence_digest":release.evidence_digest,"evidence":release.evidence.0}),
        ),
    ))
}

async fn infer_from_release(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<InferRequest>, JsonRejection>,
) -> Response {
    let result = infer_from_release_inner(&state, company, &headers, &admission, body).await;
    record_refusal(&state, company, None, &admission.actor, &result).await;
    result
}

async fn infer_from_release_inner(
    state: &ConsoleState,
    company: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<InferRequest>, JsonRejection>,
) -> Response {
    let Json(body) = body.map_err(invalid_body)?;
    let prompt = body.prompt.trim();
    let max_tokens = body.max_tokens.unwrap_or(128);
    if prompt.is_empty()
        || prompt.len() > 8192
        || !(1..=256).contains(&max_tokens)
        || body.conditions.len() > 16
        || body.conditions.iter().any(|item| item.len() > 1024)
    {
        return Err(failure(
            StatusCode::BAD_REQUEST,
            "invalid_local_release_inference_input",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, _, _) = super::training_datasets::model_training_mutation_tx(
        pool,
        company,
        headers,
        admission,
        SCOPE_TASKS,
    )
    .await?;
    let head = store::head_tx(&mut tx, company)
        .await?
        .ok_or_else(|| failure(StatusCode::CONFLICT, "no_active_local_model_release"))?;
    let release = store::load_tx(&mut tx, company, head.release_id).await?;
    let training =
        training_datasets::approved_training_input_tx(&mut tx, company, release.dataset_id).await?;
    let evidence = &release.evidence.0;
    if canonical_input_digest(&training.manifest) != evidence.manifest_digest {
        return Err(failure(
            StatusCode::CONFLICT,
            "local_release_manifest_digest_mismatch",
        ));
    }
    tx.commit()
        .await
        .map_err(|error| db_err("close local release inference admission", error))?;

    let staged = StagedRelease::open(company, &release.checkpoint_digest).await?;
    let base = staged.base(&evidence.base_digest).await?;
    let input = runtime::InferenceInput {
        prompt,
        conditions: &body.conditions,
        rules: &training.rules,
    };
    let output = runtime::generate(
        &base,
        &evidence.base_digest,
        &staged.adapter,
        &release.checkpoint_digest,
        &input,
        max_tokens,
    )
    .await?;

    let (mut tx, actor, governance) = super::training_datasets::model_training_mutation_tx(
        pool,
        company,
        headers,
        admission,
        SCOPE_TASKS,
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx, company, &actor, "local_model_release_inference_served", "model_release", &release.id.to_string(),
        json!({"release_sequence":head.sequence,"checkpoint_digest":output.checkpoint_digest,
            "base_digest":evidence.base_digest,"ontology_digest":evidence.ontology_digest,
            "request_digest":canonical_input_digest(&json!({"input":input,"max_tokens":max_tokens})),
            "answer_digest":canonical_input_digest(&json!(output.answer))}),
        &governance,
    ).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit local release inference receipt", error))?;
    Ok((
        StatusCode::OK,
        Json(json!({"answer":output.answer,"release_id":release.id,
        "release_sequence":head.sequence,"checkpoint_digest":output.checkpoint_digest})),
    ))
}

pub(super) async fn record_admission_refusal(
    state: &ConsoleState,
    path: &str,
    status: StatusCode,
    body: &Value,
) {
    let segments: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let (company, release) = match segments.as_slice() {
        ["api", "company", "companies", company, "model-training", "releases" | "inference"] => {
            (company, None)
        }
        ["api", "company", "companies", company, "model-training", "releases", id, "activate" | "rollback"] => {
            (company, id.parse::<Uuid>().ok())
        }
        _ => return,
    };
    let Ok(company) = company.parse() else { return };
    record_refusal(
        state,
        company,
        release,
        "unauthenticated",
        &Err((status, Json(body.clone()))),
    )
    .await;
}

async fn record_refusal(
    state: &ConsoleState,
    company: Uuid,
    release: Option<Uuid>,
    actor: &str,
    result: &Response,
) {
    if let Err((status, Json(body))) = result {
        if status.is_client_error() {
            super::http_worker::record_governance_refusal(
                state,
                company,
                actor,
                "local_model_release_refused",
                "model_release",
                release.unwrap_or(company).to_string(),
                *status,
                body,
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_review_requires_an_explicit_expected_head() {
        let missing = json!({"expected_evidence_digest":"exact","note":"approve"});
        assert!(serde_json::from_value::<ChangeRelease>(missing).is_err());
        let empty = json!({"expected_active_release_id":null,"expected_evidence_digest":"exact","note":"approve"});
        assert_eq!(
            serde_json::from_value::<ChangeRelease>(empty)
                .unwrap()
                .expected_active_release_id,
            None
        );
    }
}
