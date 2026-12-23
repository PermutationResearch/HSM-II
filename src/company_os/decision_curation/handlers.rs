//! Authenticated episode-rooted curation, human review and inert learning handoff.

use super::{identity, model, receipt, refusal, store, HttpError};
use crate::company_os::{http_api::VerifiedMutationAdmission, no_db};
use crate::console::ConsoleState;
use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use company_os_core::{
    decision_episode::{DecisionCommand, LearningProposal},
    decision_episode_store::PostgresDecisionEpisodeRepository,
};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

type Response = Result<(StatusCode, Json<Value>), HttpError>;

fn invalid_body(error: JsonRejection) -> HttpError {
    refusal(
        "invalid_decision_curation_request",
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            StatusCode::PAYLOAD_TOO_LARGE
        } else {
            StatusCode::BAD_REQUEST
        },
        "a strict decision curation request is required",
    )
}
fn model_error(error: model::CurationError) -> HttpError {
    refusal(error.code, StatusCode::BAD_REQUEST, &error.to_string())
}

pub(super) async fn create(
    State(st): State<ConsoleState>,
    Path((company, episode)): Path<(String, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<model::CreateCurationRequest>, JsonRejection>,
) -> Response {
    let result = create_inner(&st, &company, &episode, &headers, &admission, body).await;
    receipt(
        &st,
        &company,
        Some(&episode),
        None,
        &admission.actor,
        &result,
    )
    .await;
    result
}

async fn create_inner(
    st: &ConsoleState,
    company: &str,
    episode: &str,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<model::CreateCurationRequest>, JsonRejection>,
) -> Response {
    let company = identity(company)?;
    let episode = identity(episode)?;
    let Json(body) = body.map_err(invalid_body)?;
    let validated = model::validate_and_digest(&body).map_err(model_error)?;
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance, human) = super::store::curation_tx(
        pool,
        company,
        headers,
        admission,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    store::source_tx(
        &mut tx,
        company,
        episode,
        body.expected_head_sequence,
        &body.expected_head_hash,
        body.curation.requires_mature_resolution(),
    )
    .await?;
    let eval_case_id = if let Some(case) = &validated.eval_case {
        let id: Option<Uuid> = sqlx::query_scalar(
            r#"INSERT INTO company_eval_packs(company_id,label,persona,prompt,scorer,kpis,threshold,weight,enabled)
               VALUES($1,$2,$3,$4,$5,$6,CAST($7 AS numeric),CAST($8 AS numeric),true)
               ON CONFLICT(company_id,label) DO NOTHING RETURNING id"#,
        ).bind(company).bind(&case.label).bind(&case.persona).bind(&case.prompt).bind(&case.scorer)
            .bind(SqlxJson(case.kpis.clone())).bind(case.threshold).bind(case.weight)
            .fetch_optional(&mut *tx).await
            .map_err(|error| crate::company_os::db_err("create curated eval case",error))?;
        Some(id.ok_or_else(|| {
            refusal(
                "decision_curation_eval_label_conflict",
                StatusCode::CONFLICT,
                "this company already has an eval case with the requested label",
            )
        })?)
    } else {
        None
    };
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_decision_curations(company_id,episode_id,source_head_sequence,source_head_hash,
            kind,document,content_digest,curated_by,curator_membership_id,curator_human_identity_id,governance,eval_case_id)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) RETURNING id"#,
    ).bind(company).bind(episode).bind(body.expected_head_sequence).bind(&body.expected_head_hash)
        .bind(body.curation.kind()).bind(SqlxJson(validated.canonical_document)).bind(&validated.digest)
        .bind(&actor).bind(human.as_ref().map(|h|h.membership_id))
        .bind(human.as_ref().map(|h|h.human_identity_id)).bind(SqlxJson(governance.clone())).bind(eval_case_id)
        .fetch_one(&mut *tx).await.map_err(|error|crate::company_os::db_err("create decision curation",error))?;
    store::governed_receipt(&mut tx,company,&actor,"decision_curation_created",id,
        json!({"kind":body.curation.kind(),"content_digest":validated.digest,
            "source_head_sequence":body.expected_head_sequence,"source_head_hash":body.expected_head_hash,
            "episode_id":episode,"eval_case_id":eval_case_id,"has_activation_authority":false}),&governance).await?;
    if let Some(eval_id) = eval_case_id {
        crate::company_os::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company,
            &actor,
            "eval_pack_task_created",
            "eval_pack_task",
            &eval_id.to_string(),
            json!({"source_curation_id":id,"curation_digest":validated.digest,"enabled":true}),
            &governance,
        )
        .await?;
    }
    let curation = store::load_tx(&mut tx, company, id).await?.public();
    store::commit(tx).await?;
    Ok((StatusCode::CREATED, Json(json!({"curation":curation}))))
}

pub(super) async fn review(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(String, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<model::ReviewRequest>, JsonRejection>,
) -> Response {
    let result = review_inner(&st, &company, &id, &headers, &admission, body).await;
    receipt(&st, &company, None, Some(&id), &admission.actor, &result).await;
    result
}

async fn review_inner(
    st: &ConsoleState,
    company: &str,
    id: &str,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<model::ReviewRequest>, JsonRejection>,
) -> Response {
    let company = identity(company)?;
    let id = identity(id)?;
    let Json(body) = body.map_err(invalid_body)?;
    model::validate_review(&body).map_err(model_error)?;
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance, human) = super::store::curation_tx(
        pool,
        company,
        headers,
        admission,
        crate::company_os::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let human =
        human.ok_or_else(crate::company_os::tool_call_approvals::human_membership_required)?;
    let curation = store::load_tx(&mut tx, company, id).await?;
    curation.digest_matches(&body.expected_curation_digest)?;
    curation.distinct(&actor, &human)?;
    let request = curation.request()?;
    if !matches!(
        request.curation,
        model::CurationPayload::SystemChange { .. }
    ) {
        return Err(refusal(
            "decision_curation_not_system_change",
            StatusCode::CONFLICT,
            "only inert system-change proposals use this review and promotion lane",
        ));
    }
    if !curation.review.0.is_null() {
        return Err(refusal(
            "decision_curation_review_final",
            StatusCode::CONFLICT,
            "the curation already has a terminal exact-digest review",
        ));
    }
    store::source_tx(
        &mut tx,
        company,
        curation.episode_id,
        curation.source_head_sequence,
        &curation.source_head_hash,
        true,
    )
    .await?;
    let decision = match body.decision {
        model::ReviewDecision::Approve => "approve",
        model::ReviewDecision::Reject => "reject",
    };
    let review_id:Uuid=sqlx::query_scalar(
        r#"INSERT INTO company_decision_curation_reviews(company_id,curation_id,expected_curation_digest,
            decision,reviewed_by,reviewer_membership_id,reviewer_human_identity_id,governance,note)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id"#,
    ).bind(company).bind(id).bind(&body.expected_curation_digest).bind(decision).bind(&actor)
        .bind(human.membership_id).bind(human.human_identity_id).bind(SqlxJson(governance.clone())).bind(&body.note)
        .fetch_one(&mut *tx).await.map_err(|error|crate::company_os::db_err("review decision curation",error))?;
    store::governed_receipt(&mut tx,company,&actor,"decision_curation_reviewed",id,
        json!({"review_id":review_id,"decision":decision,"content_digest":body.expected_curation_digest,
            "reviewer_membership_id":human.membership_id,"reviewer_human_identity_id":human.human_identity_id}),&governance).await?;
    let curation = store::load_tx(&mut tx, company, id).await?.public();
    store::commit(tx).await?;
    Ok((StatusCode::OK, Json(json!({"curation":curation}))))
}

pub(super) async fn promote(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(String, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<model::PromoteRequest>, JsonRejection>,
) -> Response {
    let result = promote_inner(&st, &company, &id, &headers, &admission, body).await;
    receipt(&st, &company, None, Some(&id), &admission.actor, &result).await;
    result
}

async fn promote_inner(
    st: &ConsoleState,
    company: &str,
    id: &str,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<model::PromoteRequest>, JsonRejection>,
) -> Response {
    let company = identity(company)?;
    let id = identity(id)?;
    let Json(body) = body.map_err(invalid_body)?;
    model::validate_promote(&body).map_err(model_error)?;
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance, human) = super::store::curation_tx(
        pool,
        company,
        headers,
        admission,
        crate::company_os::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let human =
        human.ok_or_else(crate::company_os::tool_call_approvals::human_membership_required)?;
    let curation = store::load_tx(&mut tx, company, id).await?;
    curation.digest_matches(&body.expected_curation_digest)?;
    curation.distinct(&actor, &human)?;
    if !curation.promotion.0.is_null() {
        return Err(refusal(
            "decision_curation_already_promoted",
            StatusCode::CONFLICT,
            "this curation already appended its inert learning proposal",
        ));
    }
    let request = curation.request()?;
    let model::CurationPayload::SystemChange {
        target_policy_ref,
        hypothesis,
        change_summary,
        conditions,
        mut evidence_refs,
    } = request.curation
    else {
        return Err(refusal(
            "decision_curation_not_system_change",
            StatusCode::CONFLICT,
            "only system-change proposals can append a canonical learning proposal",
        ));
    };
    if curation.review.0["decision"] != "approve" {
        return Err(refusal(
            "decision_curation_not_approved",
            StatusCode::CONFLICT,
            "an exact-digest human approval is required before learning handoff",
        ));
    }
    store::source_tx(
        &mut tx,
        company,
        curation.episode_id,
        curation.source_head_sequence,
        &curation.source_head_hash,
        true,
    )
    .await?;
    let proposal_id = Uuid::new_v4();
    evidence_refs.push(format!(
        "decision-curation://{id}/{}",
        curation.content_digest
    ));
    let summary = format!(
        "{change_summary}\n\nApplicability conditions:\n{}",
        conditions
            .iter()
            .map(|value| format!("- {value}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let episode = PostgresDecisionEpisodeRepository::append_tx(
        &mut tx,
        company,
        curation.episode_id,
        DecisionCommand::ProposeLearning(LearningProposal {
            proposal_id,
            target_policy_ref,
            hypothesis,
            change_summary: summary,
            evidence_refs,
            proposed_at: chrono::Utc::now(),
        }),
    )
    .await
    .map_err(crate::company_os::decision_episodes_http::store_error)?;
    let review_id = curation.review.0["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| {
            refusal(
                "decision_curation_integrity_failed",
                StatusCode::CONFLICT,
                "approved review identity is malformed",
            )
        })?;
    let event_hash = episode.head.event_hash.as_ref().ok_or_else(|| {
        refusal(
            "decision_curation_integrity_failed",
            StatusCode::CONFLICT,
            "learning event hash is unavailable",
        )
    })?;
    let promotion_id:Uuid=sqlx::query_scalar(
        r#"INSERT INTO company_decision_curation_promotions(company_id,curation_id,review_id,episode_id,
            learning_proposal_id,learning_sequence,learning_event_hash,promoted_by,promoter_membership_id,
            promoter_human_identity_id,governance) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING id"#,
    ).bind(company).bind(id).bind(review_id).bind(curation.episode_id).bind(proposal_id).bind(episode.head.sequence)
        .bind(event_hash).bind(&actor).bind(human.membership_id).bind(human.human_identity_id).bind(SqlxJson(governance.clone()))
        .fetch_one(&mut *tx).await.map_err(|error|crate::company_os::db_err("bind curation learning promotion",error))?;
    store::governed_receipt(&mut tx,company,&actor,"decision_curation_promoted",id,
        json!({"promotion_id":promotion_id,"learning_proposal_id":proposal_id,"learning_sequence":episode.head.sequence,
            "learning_event_hash":event_hash,"content_digest":curation.content_digest,"activation_status":"proposed",
            "has_activation_authority":false}),&governance).await?;
    let curation = store::load_tx(&mut tx, company, id).await?.public();
    store::commit(tx).await?;
    Ok((StatusCode::CREATED, Json(json!({"curation":curation}))))
}

pub(super) async fn list_company(
    State(st): State<ConsoleState>,
    Path(company): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut actor = "unauthenticated".to_string();
    let result = read_inner(&st, &company, None, None, &headers, &mut actor).await;
    receipt(&st, &company, None, None, &actor, &result).await;
    result
}
pub(super) async fn list_episode(
    State(st): State<ConsoleState>,
    Path((company, episode)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let mut actor = "unauthenticated".to_string();
    let result = read_inner(&st, &company, Some(&episode), None, &headers, &mut actor).await;
    receipt(&st, &company, Some(&episode), None, &actor, &result).await;
    result
}
pub(super) async fn get(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let mut actor = "unauthenticated".to_string();
    let result = read_inner(&st, &company, None, Some(&id), &headers, &mut actor).await;
    receipt(&st, &company, None, Some(&id), &actor, &result).await;
    result
}
async fn read_inner(
    st: &ConsoleState,
    company: &str,
    episode: Option<&str>,
    id: Option<&str>,
    headers: &HeaderMap,
    actor: &mut String,
) -> Response {
    let company = identity(company)?;
    let episode = episode.map(identity).transpose()?;
    let id = id.map(identity).transpose()?;
    let pool = st.company_db_read_only.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|error| crate::company_os::db_err("read decision curations", error))?;
    let (principal, _) = crate::company_os::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company,
        headers,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    *actor = principal;
    let result = if let Some(id) = id {
        let curation = store::load_tx(&mut tx, company, id).await?;
        curation.request()?;
        json!({"curation":curation.public()})
    } else {
        if let Some(episode) = episode {
            PostgresDecisionEpisodeRepository::load_tx(&mut tx, company, episode)
                .await
                .map_err(crate::company_os::decision_episodes_http::store_error)?;
        }
        let rows = store::list_tx(&mut tx, company, episode).await?;
        for row in &rows {
            row.request()?;
        }
        json!({"curations":rows.iter().map(store::Curation::public).collect::<Vec<_>>(),"limit":100,
            "automatic_injection":false,"has_activation_authority":false})
    };
    store::commit(tx).await?;
    Ok((StatusCode::OK, Json(result)))
}
