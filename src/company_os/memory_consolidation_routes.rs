//! Draft submission for memory consolidation candidates.
//! Nested under `company_memory` so every mutation uses its authority guard
//! (`memory_mutation_guard_tx`), like `memory_review`.
//!
//! A draft is written through `memory_arbitrator::consolidate_memory` with
//! `RequireReview`: the arbitrator verifies the parent lineage and holds the
//! draft in quarantine, so a human approves every consolidated memory. The
//! approval path restores the `derives` edges from the admission receipt
//! (`memory_arbitrator::restore_consolidation_lineage_tx`).
//!
//! Bead: `hsm-memory-consolidation-worker-vlce`.

use super::*;
use crate::company_os::memory_arbitrator::{
    consolidate_memory, ConsolidationWriteRequest, MemoryWriteAdmission, MemoryWriteProvenance,
    MemoryWriteRequest,
};

/// Method label recorded on the admission receipt and `derives` edges.
const CONSOLIDATION_METHOD: &str = "agent-draft-reviewed-v1";
const MAX_TITLE_CHARS: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftBody {
    title: String,
    body: String,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct CandidateRow {
    status: String,
    parent_ids: Vec<Uuid>,
    group_key: String,
    scope: String,
    company_agent_id: Option<Uuid>,
    project_id: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CandidateListRow {
    id: Uuid,
    status: String,
    group_key: String,
    scope: String,
    parent_ids: Vec<Uuid>,
    task_id: Option<Uuid>,
    quarantine_candidate_id: Option<Uuid>,
    memory_id: Option<Uuid>,
    drafted_by: Option<String>,
    last_error: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// The quarantine candidate id from the arbitrator's denial error
/// (`memory admission quarantine candidate <uuid>: <reason>`).
fn quarantine_candidate_from_error(message: &str) -> Option<Uuid> {
    let rest = message
        .split("memory admission quarantine candidate ")
        .nth(1)?;
    let id = rest.split(':').next()?.trim();
    Uuid::parse_str(id).ok()
}

/// `context:<key>` groups keep their context key on the consolidated memory.
fn context_key_of(group_key: &str) -> Option<String> {
    group_key
        .strip_prefix("context:")
        .map(str::to_string)
        .filter(|key| !key.is_empty())
}

async fn post_draft(
    State(st): State<ConsoleState>,
    Path((company_id, candidate_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<DraftBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let title = redact_secret_text(body.title.trim());
    let draft = redact_secret_text(body.body.trim());
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS || draft.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": format!("title (1-{MAX_TITLE_CHARS} chars) and body are required") }),
            ),
        ));
    }
    let claimed_actor = body.actor.as_deref().unwrap_or("operator");
    let mut tx = pool.begin().await.map_err(db_err_json)?;
    let (actor, governance) =
        memory_mutation_guard_tx(&mut tx, company_id, &headers, claimed_actor).await?;

    // The row lock serializes drafts for one candidate.
    let candidate: CandidateRow = sqlx::query_as(
        r#"SELECT status, parent_ids, group_key, scope, company_agent_id, project_id
           FROM company_memory_consolidation_candidates
           WHERE company_id = $1 AND id = $2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(candidate_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err_json)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "consolidation candidate not found" })),
        )
    })?;
    if candidate.status != "open" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "consolidation candidate is not open",
                "status": candidate.status,
            })),
        ));
    }
    let live_parents: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_memory_entries
           WHERE company_id = $1 AND id = ANY($2::uuid[]) AND is_latest"#,
    )
    .bind(company_id)
    .bind(&candidate.parent_ids)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err_json)?;
    if live_parents != candidate.parent_ids.len() as i64 {
        sqlx::query(
            r#"UPDATE company_memory_consolidation_candidates
               SET status = 'superseded', last_error = 'a parent memory changed or was removed',
                   updated_at = now()
               WHERE company_id = $1 AND id = $2"#,
        )
        .bind(company_id)
        .bind(candidate_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err_json)?;
        tx.commit().await.map_err(db_err_json)?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "a parent memory changed since this candidate was proposed; it was closed",
                "status": "superseded",
            })),
        ));
    }

    let request = ConsolidationWriteRequest {
        memory: MemoryWriteRequest {
            admission: MemoryWriteAdmission::RequireReview,
            company_id,
            scope: candidate.scope.clone(),
            company_agent_id: candidate.company_agent_id,
            project_id: candidate.project_id,
            title: title.clone(),
            body: draft,
            tags: vec!["memory:consolidation".to_string()],
            source: "memory_consolidation".to_string(),
            kind: Some("general".to_string()),
            context_key: context_key_of(&candidate.group_key),
            artifact_type: Some("general".to_string()),
            summary_l0: None,
            summary_l1: None,
            source_type: Some("system".to_string()),
            source_uri: Some(format!(
                "company-os://memory/consolidation-candidates/{candidate_id}"
            )),
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some(actor.clone()),
                writer_model: None,
                policy_version: None,
                run_id: None,
            },
            is_latest: None,
            ingest: None,
            supersession: None,
        },
        parent_memory_ids: candidate.parent_ids.clone(),
        method: CONSOLIDATION_METHOD.to_string(),
    };
    // consolidate_memory owns its own transaction; the candidate row lock held
    // here keeps a second draft for this candidate from racing it.
    let (status, quarantine_id, memory_id, error) = match consolidate_memory(pool, request).await {
        Ok(memory_id) => ("merged", None, Some(memory_id), None),
        Err(error) => {
            let message = error.to_string();
            match quarantine_candidate_from_error(&message) {
                Some(id) => ("drafted", Some(id), None, None),
                None => ("open", None, None, Some(message)),
            }
        }
    };
    sqlx::query(
        r#"UPDATE company_memory_consolidation_candidates
           SET status = $3, quarantine_candidate_id = COALESCE($4, quarantine_candidate_id),
               memory_id = COALESCE($5, memory_id), drafted_by = $6, last_error = $7,
               updated_at = now()
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(candidate_id)
    .bind(status)
    .bind(quarantine_id)
    .bind(memory_id)
    .bind(&actor)
    .bind(error.as_deref())
    .execute(&mut *tx)
    .await
    .map_err(db_err_json)?;
    write_memory_governance_receipt(
        &mut tx,
        company_id,
        &actor,
        if error.is_some() {
            "memory_consolidation_draft_refused"
        } else {
            "memory_consolidation_drafted"
        },
        "memory_consolidation_candidate",
        candidate_id,
        json!({
            "status": status,
            "quarantine_candidate_id": quarantine_id,
            "memory_id": memory_id,
            "parent_ids": candidate.parent_ids,
            "title": title,
            "error": error,
        }),
        &governance,
    )
    .await
    .map_err(db_err_json)?;
    tx.commit().await.map_err(db_err_json)?;
    if let Some(error) = error {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "error": "memory admission refused the draft; the candidate stays open",
                "detail": error,
            })),
        ));
    }
    Ok(Json(json!({
        "candidate_id": candidate_id,
        "status": status,
        "quarantine_candidate_id": quarantine_id,
        "memory_id": memory_id,
        "next": if status == "drafted" {
            "a human reviews the draft under memory-candidates; it is not live until approved"
        } else {
            "the draft matched an existing memory exactly; nothing new was stored"
        },
    })))
}

async fn list_candidates(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err_json)?;
    let rows: Vec<CandidateListRow> = sqlx::query_as(
        r#"SELECT id, status, group_key, scope, parent_ids, task_id, quarantine_candidate_id,
                  memory_id, drafted_by, last_error, created_at, updated_at
           FROM company_memory_consolidation_candidates
           WHERE company_id = $1
           ORDER BY created_at DESC
           LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err_json)?;
    let _ = tx.rollback().await;
    Ok(Json(json!({ "candidates": rows })))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/memory-consolidation",
            get(list_candidates),
        )
        .route(
            "/api/company/companies/:company_id/memory-consolidation/:candidate_id/draft",
            post(post_draft),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarantine_id_is_read_from_the_arbitrator_error() {
        let id = Uuid::new_v4();
        assert_eq!(
            quarantine_candidate_from_error(&format!(
                "error communicating with database: memory admission quarantine candidate {id}: evidence_review_required"
            )),
            Some(id)
        );
        assert_eq!(
            quarantine_candidate_from_error(&format!(
                "memory admission reject candidate {id}: unverified_consolidation_parent"
            )),
            None,
            "a reject is not a draft"
        );
    }

    #[test]
    fn only_context_groups_carry_a_context_key() {
        assert_eq!(
            context_key_of("context:billing").as_deref(),
            Some("billing")
        );
        assert_eq!(context_key_of("entity:customer:acme"), None);
        assert_eq!(context_key_of("context:"), None);
    }
}
