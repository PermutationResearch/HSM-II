//! Retained memory candidates and the authenticated, deterministic commit path.
//! This is nested under company_memory so every mutation uses its authority guard.

use super::*;
use crate::company_os::governance_revisions::{
    append_revision_event_tx, verify_replay_tx, GovernanceReview, GovernanceReviewDecision,
    GovernanceRevisionEvent, GovernanceRevisionPhase, GOVERNANCE_REVISION_SCHEMA_V1,
};
use crate::company_os::memory_arbitrator::{MemoryWriteProvenance, MemoryWriteRequest};
use hsm_api_contract::{canonical_input_digest, ReplayVerificationV1};

type ApiError = (StatusCode, Json<Value>);

pub(super) async fn attested_human_assertion(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<bool, ApiError> {
    let token_id = governance["principal_token_id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok());
    let Some(token_id) = token_id.filter(|_| governance["auth_mode"] == "principal_token") else {
        return Ok(false);
    };
    bind_tenant(tx, company_id).await.map_err(db_err_json)?;
    sqlx::query_scalar("SELECT company_review_live_human_owner_admin($1,$2,$3)")
        .bind(company_id)
        .bind(token_id)
        .bind(actor)
        .fetch_one(&mut **tx)
        .await
        .map_err(db_err_json)
}

pub(super) async fn retain_patch_candidate(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    memory_id: Uuid,
    actor: &str,
    patch: &PatchMemoryBody,
) -> Result<Uuid, ApiError> {
    // Select the same frozen fields used by review; the virtual candidate id
    // only lets us reconstruct an ordinary write request from this projection.
    let base:Candidate=sqlx::query_as(
        "SELECT id AS candidate_id,company_id,scope,company_agent_id,project_id,title,body,tags,source,
            kind,context_key,artifact_type,summary_l0,summary_l1,source_type,source_uri,entity_type,entity_id,
            written_by,writer_model,policy_version,run_id,NULL::uuid AS writer_principal_id,'pending'::text AS review_state
         FROM company_memory_entries WHERE company_id=$1 AND id=$2 FOR UPDATE",
    ).bind(company_id).bind(memory_id).fetch_optional(&mut **tx).await.map_err(db_err_json)?
        .ok_or_else(||(StatusCode::NOT_FOUND,Json(json!({"error":"memory entry not found"}))))?;
    let mut request = base.request();
    if let Some(title) = patch
        .title
        .as_ref()
        .filter(|value| !value.trim().is_empty())
    {
        request.title = title.trim().into();
    }
    if let Some(body) = patch.body.as_ref().filter(|value| !value.trim().is_empty()) {
        request.body = body.trim().into();
    }
    if let Some(tags) = &patch.tags {
        request.tags = tags.clone();
    }
    if let Some(summary) = &patch.summary_l0 {
        request.summary_l0 = Some(summary.clone());
    }
    if let Some(summary) = &patch.summary_l1 {
        request.summary_l1 = Some(summary.clone());
    }
    if let Some(kind) = &patch.kind {
        request.kind = Some(normalize_memory_kind(Some(kind.as_str())).map_err(refusal)?);
    }
    request.provenance = MemoryWriteProvenance {
        written_by: Some(actor.into()),
        ..Default::default()
    };
    match crate::company_os::memory_arbitrator::write_memory_tx(tx, &mut request)
        .await
        .map_err(db_err_json)?
    {
        crate::company_os::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
            crate::company_os::memory_arbitrator::retain_memory_candidate_tx(tx, &denial)
                .await
                .map_err(db_err_json)
        }
        crate::company_os::memory_arbitrator::MemoryWriteTxOutcome::Stored { .. } => {
            Err(refusal("agent-authored patch must remain a candidate"))
        }
    }
}

fn refusal(message: impl Into<String>) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({"error": message.into(), "code":"memory_review_refused"})),
    )
}

#[derive(sqlx::FromRow, Serialize)]
struct Candidate {
    candidate_id: Uuid,
    company_id: Uuid,
    scope: String,
    company_agent_id: Option<Uuid>,
    project_id: Option<Uuid>,
    title: String,
    body: String,
    tags: Vec<String>,
    source: String,
    kind: Option<String>,
    context_key: Option<String>,
    artifact_type: Option<String>,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
    source_type: Option<String>,
    source_uri: Option<String>,
    entity_type: Option<String>,
    entity_id: Option<String>,
    written_by: Option<String>,
    writer_model: Option<String>,
    policy_version: Option<String>,
    run_id: Option<Uuid>,
    writer_principal_id: Option<Uuid>,
    review_state: String,
}

impl Candidate {
    fn request(&self) -> MemoryWriteRequest {
        MemoryWriteRequest {
            company_id: self.company_id,
            scope: self.scope.clone(),
            company_agent_id: self.company_agent_id,
            project_id: self.project_id,
            title: self.title.clone(),
            body: self.body.clone(),
            tags: self.tags.clone(),
            source: self.source.clone(),
            kind: self.kind.clone(),
            context_key: self.context_key.clone(),
            artifact_type: self.artifact_type.clone(),
            summary_l0: self.summary_l0.clone(),
            summary_l1: self.summary_l1.clone(),
            source_type: self.source_type.clone(),
            source_uri: self.source_uri.clone(),
            entity_type: self.entity_type.clone(),
            entity_id: self.entity_id.clone(),
            provenance: MemoryWriteProvenance {
                written_by: self.written_by.clone(),
                writer_model: self.writer_model.clone(),
                policy_version: self.policy_version.clone(),
                run_id: self.run_id,
            },
            admission: crate::company_os::memory_arbitrator::MemoryWriteAdmission::RequireReview,
            is_latest: None,
            ingest: None,
            supersession: None,
        }
    }

    fn subject_key(&self) -> String {
        canonical_input_digest(&json!({
            "scope":self.scope,"agent":self.company_agent_id,"project":self.project_id,
            "entityType":self.entity_type,"entityId":self.entity_id,
            "unkeyedCandidate": self.entity_id.is_none().then_some(self.candidate_id),
        }))
    }

    fn content(&self) -> Value {
        // Review state is mutable; the claim and its writer attribution are not.
        let mut value = serde_json::to_value(self).expect("candidate contains JSON values");
        value
            .as_object_mut()
            .expect("candidate object")
            .remove("review_state");
        value
    }
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/memory-candidates",
            get(list_memory_candidates),
        )
        .route(
            "/api/company/companies/:company_id/memory-candidates/:candidate_id/review",
            post(review_memory_candidate),
        )
}

async fn list_memory_candidates(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = pool.begin().await.map_err(db_err_json)?;
    bind_tenant(&mut tx, company_id)
        .await
        .map_err(db_err_json)?;
    let rows: Vec<Candidate> = sqlx::query_as(
        "SELECT * FROM company_memory_quarantine WHERE company_id=$1 AND review_state='pending'
         ORDER BY created_at,candidate_id LIMIT 100",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;
    let mut candidates = Vec::new();
    for candidate in rows {
        let parent: Option<String> = sqlx::query_scalar(
            "SELECT r.content_digest FROM memory_revs r WHERE r.company_id=$1 AND r.subject_key=$2
             AND NOT EXISTS(SELECT 1 FROM memory_revs child WHERE child.company_id=r.company_id
                 AND child.subject_key=r.subject_key AND child.parent_revision_digest=r.content_digest)",
        ).bind(company_id).bind(candidate.subject_key()).fetch_optional(&mut *tx).await.map_err(db_err_json)?;
        candidates.push(json!({"candidate":candidate,"evidence_state":"candidate",
            "expected_parent_digest":parent.unwrap_or_else(|| canonical_input_digest(&Value::Null))}));
    }
    tx.commit().await.map_err(db_err_json)?;
    Ok(Json(json!({"candidates":candidates})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewBody {
    decision: String,
    #[serde(default)]
    expected_parent_digest: Option<String>,
    #[serde(default)]
    verification: Option<ReplayVerificationV1>,
    #[serde(default)]
    note: Option<String>,
}

async fn review_memory_candidate(
    State(st): State<ConsoleState>,
    Path((company_id, candidate_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ReviewBody>,
) -> Result<Json<Value>, ApiError> {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    review_candidate(pool, company_id, candidate_id, &headers, body).await
}

async fn review_candidate(
    pool: &PgPool,
    company_id: Uuid,
    candidate_id: Uuid,
    headers: &HeaderMap,
    body: ReviewBody,
) -> Result<Json<Value>, ApiError> {
    let result = review_candidate_tx(pool, company_id, candidate_id, &headers, body).await;
    // Refusal evidence is outside the rolled-back publication transaction.
    if let Err((status, Json(payload))) = &result {
        let insert_result = sqlx::query(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
             VALUES($1,'memory_review','memory_review_refused','memory_candidate',$2,$3,'warning','system')",
        ).bind(company_id).bind(candidate_id.to_string())
            .bind(json!({"status":status.as_u16(),"refusal":payload}))
            .execute(pool).await;
        if let Err(error) = insert_result {
            tracing::warn!(
                %company_id,
                %candidate_id,
                %error,
                "memory review refusal receipt append failed"
            );
        }
    }
    result
}

async fn review_candidate_tx(
    pool: &PgPool,
    company_id: Uuid,
    candidate_id: Uuid,
    headers: &HeaderMap,
    body: ReviewBody,
) -> Result<Json<Value>, ApiError> {
    if !matches!(body.decision.as_str(), "approve" | "reject") {
        return Err(refusal("decision must be approve or reject"));
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err_json)?;
    let (actor, governance) = memory_mutation_guard_tx(&mut tx, company_id, headers, "").await?;
    if governance["auth_mode"] != "principal_token" {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"memory review requires an authenticated principal token"})),
        ));
    }
    let token_id = governance["principal_token_id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| refusal("reviewer principal identity missing"))?;
    crate::company_os::review_delivery_store::require_human_owner_admin(
        &mut tx,
        company_id,
        token_id,
        &actor,
        "memory review",
    )
    .await
    .map_err(refusal)?;
    let reviewer_id: Uuid = sqlx::query_scalar(
        "SELECT principal_id FROM company_principal_tokens WHERE id=$1 AND company_id=$2",
    )
    .bind(token_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;
    let candidate: Candidate = sqlx::query_as(
        "SELECT * FROM company_memory_quarantine WHERE company_id=$1 AND candidate_id=$2 FOR UPDATE",
    ).bind(company_id).bind(candidate_id).fetch_optional(&mut *tx).await.map_err(db_err_json)?
        .ok_or_else(|| (StatusCode::NOT_FOUND,Json(json!({"error":"memory candidate not found"}))))?;
    if candidate.review_state != "pending" {
        return Err(refusal("candidate has already been reviewed"));
    }
    if candidate.writer_principal_id == Some(reviewer_id)
        || candidate.written_by.as_deref() == Some(actor.as_str())
    {
        return Err(refusal(
            "candidate author cannot approve or reject their own memory",
        ));
    }
    let subject = candidate.subject_key();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,84))")
        .bind(format!("{company_id}:{subject}"))
        .execute(&mut *tx)
        .await
        .map_err(db_err_json)?;
    let parent: Option<(Uuid,String)> = sqlx::query_as(
        "SELECT r.memory_id,r.content_digest FROM memory_revs r WHERE r.company_id=$1 AND r.subject_key=$2
         AND NOT EXISTS(SELECT 1 FROM memory_revs child WHERE child.company_id=r.company_id
             AND child.subject_key=r.subject_key AND child.parent_revision_digest=r.content_digest)",
    ).bind(company_id).bind(&subject).fetch_optional(&mut *tx).await.map_err(db_err_json)?;
    let parent_digest = parent
        .as_ref()
        .map(|(_, digest)| digest.clone())
        .unwrap_or_else(|| canonical_input_digest(&Value::Null));
    let approving = body.decision == "approve";
    if approving && body.expected_parent_digest.as_deref() != Some(parent_digest.as_str()) {
        return Err(refusal(
            "expected parent revision differs from the committed head; review the conflict",
        ));
    }
    let verification = if approving {
        let verification = body
            .verification
            .as_ref()
            .ok_or_else(|| refusal("approval requires a replay predicate and evidence IDs"))?;
        verify_replay_tx(&mut tx, company_id, verification)
            .await
            .map_err(refusal)?;
        Some(verification)
    } else {
        None
    };
    let content = candidate.content();
    let author = candidate
        .writer_principal_id
        .map(|id| format!("principal:{id}"))
        .unwrap_or_else(|| {
            format!(
                "writer:{}",
                canonical_input_digest(&json!(candidate.written_by))
            )
        });
    let reviewer = format!("principal:{reviewer_id}");
    let mut event = GovernanceRevisionEvent {
        schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
        revision_id: candidate_id,
        company_id,
        subject_type: "memory".into(),
        subject_id: subject.clone(),
        phase: GovernanceRevisionPhase::Candidate,
        actor_principal: author,
        content_digest: canonical_input_digest(&content),
        parent_revision_digest: parent_digest.clone(),
        evidence_ids: verification
            .map(|proof| proof.evidence_ids.clone())
            .unwrap_or_default(),
        review: None,
        replay_verification: None,
        previous_event_id: None,
        event_digest: String::new(),
    }
    .seal()
    .map_err(refusal)?;
    let first = append_revision_event_tx(&mut tx, &event)
        .await
        .map_err(refusal)?;
    event.phase = GovernanceRevisionPhase::Reviewed;
    event.actor_principal = reviewer.clone();
    event.previous_event_id = Some(first);
    event.review = Some(GovernanceReview {
        reviewer_principal: reviewer.clone(),
        decision: if approving {
            GovernanceReviewDecision::Approved
        } else {
            GovernanceReviewDecision::Rejected
        },
        note: body.note.as_deref().map(redact_secret_text),
    });
    event = event.seal().map_err(refusal)?;
    let reviewed = append_revision_event_tx(&mut tx, &event)
        .await
        .map_err(refusal)?;
    event.previous_event_id = Some(reviewed);
    event.review = None;
    event.actor_principal = "system:memory-evidence-commit".into();
    let memory_id = if let Some(verification) = verification {
        event.phase = GovernanceRevisionPhase::Committed;
        event.replay_verification = Some(verification.clone());
        event = event.seal().map_err(refusal)?;
        let commit_event = append_revision_event_tx(&mut tx, &event)
            .await
            .map_err(refusal)?;
        let mut req = candidate.request();
        if !crate::company_os::memory_arbitrator::memory_storage_budget_allows(&mut tx, &req)
            .await
            .map_err(db_err_json)?
        {
            return Err(refusal("company memory storage budget exceeded"));
        }
        let frozen_request = req.clone();
        let memory_id = crate::company_os::memory_arbitrator::insert_memory(&mut *tx, &mut req)
            .await
            .map_err(db_err_json)?;
        if req != frozen_request {
            return Err(refusal(
                "candidate content changed under current write policy; submit a new candidate",
            ));
        }
        // A quarantined consolidation keeps its parents only on the admission
        // receipt; approval must restore the lineage edges.
        crate::company_os::memory_arbitrator::restore_consolidation_lineage_tx(
            &mut tx,
            company_id,
            candidate_id,
            memory_id,
        )
        .await
        .map_err(db_err_json)?;
        if let Some((parent_id, _)) = parent {
            sqlx::query("UPDATE company_memory_entries SET is_latest=false,updated_at=now() WHERE id=$1 AND company_id=$2")
                .bind(parent_id).bind(company_id).execute(&mut *tx).await.map_err(db_err_json)?;
            // Archiving may remove the predecessor projection. Its immutable
            // parent digest remains authoritative even without this cache link.
            sqlx::query("UPDATE company_memory_entries SET supersedes_memory_id=(SELECT id FROM company_memory_entries WHERE id=$3 AND company_id=$2) WHERE id=$1 AND company_id=$2")
                .bind(memory_id).bind(company_id).bind(parent_id).execute(&mut *tx).await.map_err(db_err_json)?;
        }
        sqlx::query("INSERT INTO memory_revs(revision_id,company_id,memory_id,candidate_id,subject_key,content_digest,parent_revision_digest,evidence_ids,verification,content,reviewer_principal_id,commit_event_id)
            VALUES($1,$2,$3,$1,$4,$5,$6,$7,$8,$9,$10,$11)")
            .bind(candidate_id).bind(company_id).bind(memory_id).bind(&subject).bind(&event.content_digest)
            .bind(&parent_digest).bind(&event.evidence_ids).bind(json!(verification)).bind(&content)
            .bind(reviewer_id).bind(commit_event).execute(&mut *tx).await.map_err(db_err_json)?;
        Some(memory_id)
    } else {
        event.phase = GovernanceRevisionPhase::Archived;
        event = event.seal().map_err(refusal)?;
        append_revision_event_tx(&mut tx, &event)
            .await
            .map_err(refusal)?;
        None
    };
    sqlx::query("UPDATE company_memory_quarantine SET review_state=$3,reviewed_by=$4,reviewed_at=now(),review_note=$5 WHERE company_id=$1 AND candidate_id=$2")
        .bind(company_id).bind(candidate_id).bind(if approving {"released"} else {"discarded"})
        .bind(&reviewer).bind(body.note.as_deref().map(redact_secret_text)).execute(&mut *tx).await.map_err(db_err_json)?;
    write_memory_governance_receipt(
        &mut tx,
        company_id,
        &actor,
        "memory_candidate_reviewed",
        "memory_candidate",
        candidate_id,
        json!({"decision":body.decision,"memory_id":memory_id,"revision_id":candidate_id}),
        &governance,
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(db_err_json)?;
    Ok(Json(
        json!({"candidate_id":candidate_id,"memory_id":memory_id,
        "evidence_state":if approving {"verified"} else {"archived"},"revision":event}),
    ))
}

pub(super) async fn metadata(
    pool: &PgPool,
    company_id: Uuid,
    memory_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let mut tx = pool.begin().await?;
    bind_tenant(&mut tx, company_id).await?;
    let revision: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM memory_revs r WHERE company_id=$1 AND memory_id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(match revision {
        Some(revision) => json!({"evidence_state":"verified","revision":revision}),
        None => json!({"evidence_state":"asserted","revision":null}),
    })
}

pub(super) async fn annotate_rows(
    pool: &PgPool,
    company_id: Uuid,
    rows: Vec<CompanyMemoryRow>,
) -> Result<Vec<Value>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    bind_tenant(&mut tx, company_id).await?;
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let revisions:Vec<(Uuid,Uuid,String,Vec<Uuid>)> = sqlx::query_as(
        "SELECT memory_id,revision_id,content_digest,evidence_ids FROM memory_revs WHERE company_id=$1 AND memory_id=ANY($2)",
    ).bind(company_id).bind(&ids).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let revision = revisions.iter().find(|(id, _, _, _)| *id == row.id);
            let mut value = serde_json::to_value(row).expect("memory row JSON");
            value["evidence_state"] = json!(if revision.is_some() {
                "verified"
            } else {
                "asserted"
            });
            if let Some((_, id, digest, evidence)) = revision {
                value["revision_id"] = json!(id);
                value["content_digest"] = json!(digest);
                value["evidence_ids"] = json!(evidence);
            }
            value
        })
        .collect())
}

pub(super) async fn refuse_committed_patch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    memory_id: Uuid,
) -> Result<(), ApiError> {
    bind_tenant(tx, company_id).await.map_err(db_err_json)?;
    let verified: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM memory_revs WHERE company_id=$1 AND memory_id=$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err_json)?;
    if verified {
        return Err(refusal(
            "verified memory is immutable; submit and review a successor candidate",
        ));
    }
    Ok(())
}

pub(super) async fn archive_committed(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    memory_id: Uuid,
    actor: &str,
) -> Result<(), ApiError> {
    bind_tenant(tx, company_id).await.map_err(db_err_json)?;
    let row: Option<(Uuid,Value)> = sqlx::query_as(
        "SELECT e.id,e.payload FROM memory_revs r JOIN governance_events_stored e ON e.id=r.commit_event_id
         WHERE r.company_id=$1 AND r.memory_id=$2",
    ).bind(company_id).bind(memory_id).fetch_optional(&mut **tx).await.map_err(db_err_json)?;
    if let Some((commit_event, payload)) = row {
        let mut event: GovernanceRevisionEvent =
            serde_json::from_value(payload).map_err(db_err_json)?;
        event.phase = GovernanceRevisionPhase::Archived;
        event.actor_principal = actor.into();
        event.replay_verification = None;
        event.previous_event_id = Some(commit_event);
        event = event.seal().map_err(refusal)?;
        append_revision_event_tx(tx, &event)
            .await
            .map_err(refusal)?;
    }
    Ok(())
}

async fn bind_tenant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "memory_review_tests.rs"]
pub(super) mod tests;
