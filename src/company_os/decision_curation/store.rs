//! Canonical authority, episode pins and immutable curation reads.

use super::{model, refusal, HttpError};
use axum::http::{HeaderMap, StatusCode};
use company_os_core::decision_episode_store::{
    PostgresDecisionEpisodeRepository, StoredDecisionEpisode,
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(super) struct HumanIdentity {
    pub membership_id: Uuid,
    pub human_identity_id: Uuid,
}

pub(super) async fn curation_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &crate::company_os::http_api::VerifiedMutationAdmission,
    scope: &str,
) -> Result<
    (
        Transaction<'a, Postgres>,
        String,
        Value,
        Option<HumanIdentity>,
    ),
    HttpError,
> {
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| crate::company_os::db_err("begin decision curation", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope).await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx, headers, admission, scope,
    )
    .await?;
    let authority = crate::company_os::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| crate::company_os::db_err("curation human authority", error))?;
    if scope == crate::company_os::http_api::HUMAN_APPROVAL_SCOPE {
        let authority = authority
            .as_ref()
            .ok_or_else(crate::company_os::tool_call_approvals::human_membership_required)?;
        if !crate::company_os::agent_oversight::role_is_owner_or_admin(&authority.role) {
            return Err(refusal(
                "approval_owner_or_admin_required",
                StatusCode::FORBIDDEN,
                "an active device-authorized owner/admin human is required",
            ));
        }
    }
    Ok((
        tx,
        actor,
        governance,
        authority.map(|authority| HumanIdentity {
            membership_id: authority.membership_id,
            human_identity_id: authority.human_identity_id,
        }),
    ))
}

pub(super) async fn source_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    sequence: i64,
    hash: &str,
    mature: bool,
) -> Result<StoredDecisionEpisode, HttpError> {
    // Reuse the canonical episode append lock; the runtime role has no UPDATE
    // privilege on immutable episode roots and cannot take a row-locking read.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended($1::text || ':' || $2::text, 392732887109))",
    )
    .bind(company_id)
    .bind(episode_id)
    .execute(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("lock curation source episode", error))?;
    let source = PostgresDecisionEpisodeRepository::load_tx(tx, company_id, episode_id)
        .await
        .map_err(|error| match error {
            company_os_core::decision_episode_store::DecisionEpisodeStoreError::NotFound => {
                refusal(
                    "source_episode_not_found",
                    StatusCode::NOT_FOUND,
                    "source episode not found in this company",
                )
            }
            error => crate::company_os::decision_episodes_http::store_error(error),
        })?;
    if source.head.sequence != sequence || source.head.event_hash.as_deref() != Some(hash) {
        return Err(refusal(
            "decision_curation_source_changed",
            StatusCode::CONFLICT,
            "the canonical decision episode head differs from the exact curation source pin",
        ));
    }
    if mature && (source.snapshot.resolution.is_none() || source.snapshot.mature_outcome_count == 0)
    {
        return Err(refusal(
            "decision_curation_mature_resolution_required",
            StatusCode::CONFLICT,
            "a resolved decision with mature outcome evidence is required for generalization",
        ));
    }
    Ok(source)
}

#[derive(Debug, FromRow)]
pub(super) struct Curation {
    pub id: Uuid,
    pub episode_id: Uuid,
    pub source_head_sequence: i64,
    pub source_head_hash: String,
    pub kind: String,
    pub document: SqlxJson<Value>,
    pub content_digest: String,
    pub curated_by: String,
    pub curator_membership_id: Option<Uuid>,
    pub curator_human_identity_id: Option<Uuid>,
    pub eval_case_id: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub review: SqlxJson<Value>,
    pub promotion: SqlxJson<Value>,
}

const READ: &str = r#"SELECT c.id,c.episode_id,c.source_head_sequence,c.source_head_hash,c.kind,
    c.document,c.content_digest,c.curated_by,c.curator_membership_id,c.curator_human_identity_id,
    c.eval_case_id,c.created_at,
    COALESCE((SELECT jsonb_build_object('id',r.id,'decision',r.decision,'reviewed_by',r.reviewed_by,
        'reviewer_membership_id',r.reviewer_membership_id,'reviewer_human_identity_id',r.reviewer_human_identity_id,
        'note',r.note,'created_at',r.created_at) FROM company_decision_curation_reviews r
        WHERE r.company_id=c.company_id AND r.curation_id=c.id),'null'::jsonb) AS review,
    COALESCE((SELECT jsonb_build_object('id',p.id,'learning_proposal_id',p.learning_proposal_id,
        'learning_sequence',p.learning_sequence,'learning_event_hash',p.learning_event_hash,
        'promoted_by',p.promoted_by,'created_at',p.created_at) FROM company_decision_curation_promotions p
        WHERE p.company_id=c.company_id AND p.curation_id=c.id),'null'::jsonb) AS promotion
    FROM company_decision_curations c WHERE c.company_id=$1"#;

pub(super) async fn load_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    id: Uuid,
) -> Result<Curation, HttpError> {
    sqlx::query_as::<_, Curation>(&format!("{READ} AND c.id=$2"))
        .bind(company)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| crate::company_os::db_err("load decision curation", error))?
        .ok_or_else(|| {
            refusal(
                "decision_curation_not_found",
                StatusCode::NOT_FOUND,
                "curation not found in this company",
            )
        })
}

pub(super) async fn list_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    episode: Option<Uuid>,
) -> Result<Vec<Curation>, HttpError> {
    sqlx::query_as::<_, Curation>(&format!("{READ} AND ($2::uuid IS NULL OR c.episode_id=$2) ORDER BY c.created_at DESC,c.id DESC LIMIT 100"))
        .bind(company).bind(episode).fetch_all(&mut **tx).await
        .map_err(|error| crate::company_os::db_err("list decision curations", error))
}

impl Curation {
    pub fn request(&self) -> Result<model::CreateCurationRequest, HttpError> {
        let request = serde_json::from_value(self.document.0.clone()).map_err(|_| {
            refusal(
                "decision_curation_integrity_failed",
                StatusCode::CONFLICT,
                "stored curation document is malformed",
            )
        })?;
        let validated = model::validate_and_digest(&request).map_err(|_| {
            refusal(
                "decision_curation_integrity_failed",
                StatusCode::CONFLICT,
                "stored curation document is invalid",
            )
        })?;
        if validated.digest != self.content_digest
            || request.curation.kind() != self.kind
            || request.expected_head_sequence != self.source_head_sequence
            || request.expected_head_hash != self.source_head_hash
        {
            return Err(refusal(
                "decision_curation_integrity_failed",
                StatusCode::CONFLICT,
                "stored curation differs from its exact source and content digest",
            ));
        }
        Ok(request)
    }
    pub fn digest_matches(&self, expected: &str) -> Result<(), HttpError> {
        if self.content_digest != expected {
            return Err(refusal(
                "decision_curation_digest_mismatch",
                StatusCode::CONFLICT,
                "review and promotion require the exact immutable curation digest",
            ));
        }
        Ok(())
    }
    pub fn distinct(&self, actor: &str, human: &HumanIdentity) -> Result<(), HttpError> {
        if self.curated_by == actor
            || self.curator_membership_id == Some(human.membership_id)
            || self.curator_human_identity_id == Some(human.human_identity_id)
        {
            return Err(refusal(
                "decision_curation_self_review",
                StatusCode::FORBIDDEN,
                "a device-authorized human distinct from the curator must review and promote",
            ));
        }
        Ok(())
    }
    pub fn public(&self) -> Value {
        let status = if !self.promotion.0.is_null() {
            "promoted"
        } else if self.review.0["decision"] == "approve" {
            "approved"
        } else if self.review.0["decision"] == "reject" {
            "rejected"
        } else if self.kind == "reusable_decision" {
            "eval_case_created"
        } else if self.kind == "exception_context" {
            "context_only"
        } else {
            "proposed"
        };
        json!({"id":self.id,"curation_id":self.id,"kind":self.kind,"status":status,
            "content_digest":self.content_digest,"document":self.document.0,"curated_by":self.curated_by,
            "created_at":self.created_at,"eval_case_id":self.eval_case_id,
            "source_pin":{"episode_id":self.episode_id,"sequence":self.source_head_sequence,"event_hash":self.source_head_hash},
            "review":self.review.0,"promotion":self.promotion.0,
            "context_only":self.kind == "exception_context","do_not_generalize":self.kind == "exception_context",
            "automatic_injection":false,"has_activation_authority":false})
    }
}

pub(super) async fn governed_receipt(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    actor: &str,
    action: &str,
    id: Uuid,
    payload: Value,
    governance: &Value,
) -> Result<(), HttpError> {
    crate::company_os::tool_catalog::record_governed_receipt_tx(
        tx,
        company,
        actor,
        action,
        "decision_curation",
        &id.to_string(),
        payload,
        governance,
    )
    .await
}

pub(super) async fn commit(tx: Transaction<'_, Postgres>) -> Result<(), HttpError> {
    tx.commit()
        .await
        .map_err(|error| crate::company_os::db_err("commit decision curation", error))
}
