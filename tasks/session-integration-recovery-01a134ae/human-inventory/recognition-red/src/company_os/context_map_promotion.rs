//! Governance-gated promotion of trace-distilled context maps into shared memory.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::context_map_peek::{self, ContextMapEntry};
use super::memory_arbitrator::{self, MemoryWriteRequest};
use super::no_db;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/context-map-proposals",
            get(list_context_map_proposals),
        )
        .route(
            "/api/company/companies/:company_id/context-map-proposals/:proposal_id/verify",
            post(verify_context_map_proposal),
        )
}

#[derive(Deserialize)]
struct VerifyContextMapProposalBody {
    decision: String,
    #[serde(default)]
    verifier: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

async fn list_context_map_proposals(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(p)::jsonb
           FROM context_map_proposals p
           JOIN agent_run_traces trace
             ON trace.id = p.trace_id
            AND trace.company_id = p.company_id
           WHERE p.company_id = $1
             AND trace.outcome <> 'settlement_pending'
           ORDER BY p.created_at DESC
           LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();
    Ok(Json(json!({ "context_map_proposals": rows })))
}

async fn verify_context_map_proposal(
    State(st): State<ConsoleState>,
    Path((company_id, proposal_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<VerifyContextMapProposalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let decision = body.decision.trim();
    if !matches!(decision, "approve" | "reject") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "decision must be approve or reject"})),
        ));
    }

    #[derive(sqlx::FromRow)]
    struct Row {
        trace_id: Uuid,
        proposed_body: String,
        proposed_edits: SqlxJson<Value>,
        status: String,
        superseded_memory_id: Option<Uuid>,
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    // Verifier attribution comes from the revalidated authenticated principal
    // (matches `admission.actor`, enforced inside this call), never from the
    // client-supplied body field, so an admitted caller cannot attribute this
    // high-severity promotion to someone else.
    let (verifier, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    if body
        .verifier
        .as_deref()
        .map(str::trim)
        .filter(|claimed| !claimed.is_empty())
        .is_some_and(|claimed| !super::separate_verifier::actors_same(claimed, &verifier))
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"verifier does not match authenticated principal"})),
        ));
    }
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &verifier,
        &governance,
    )
    .await
    .map_err(db_err)?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &verifier,
            "context_map_promotion_refused",
            "context_map_proposal",
            proposal_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    let row = sqlx::query_as::<_, Row>(
        r#"SELECT trace_id, proposed_body, proposed_edits, status, superseded_memory_id
           FROM context_map_proposals
           WHERE id = $1 AND company_id = $2
           FOR UPDATE"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;

    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "context map proposal not found"})),
        ));
    };
    if row.status != "proposed" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": format!("cannot verify from status: {}", row.status)})),
        ));
    }

    if decision == "reject" {
        sqlx::query(
            r#"UPDATE context_map_proposals
               SET status = 'rejected', verifier = $1, verifier_notes = $2,
                   verified_at = now(), updated_at = now()
               WHERE id = $3 AND company_id = $4"#,
        )
        .bind(&verifier)
        .bind(body.notes.as_deref())
        .bind(proposal_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'context_map_rejected','context_map_proposal',$3,$4,'info','system')"#,
        )
        .bind(company_id)
        .bind(&verifier)
        .bind(proposal_id.to_string())
        .bind(SqlxJson(json!({
            "human_authority": {
                "principal_token_id":human_authority.token_id,
                "membership_id":human_authority.membership_id,
                "human_identity_id":human_authority.human_identity_id,
                "role":human_authority.role,
            },
            "reason":body.notes,
        })))
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        return Ok(Json(json!({
            "context_map_proposal_id": proposal_id,
            "status": "rejected",
        })));
    }

    let source_outcome: Option<String> = sqlx::query_scalar(
        r#"SELECT outcome
           FROM agent_run_traces
           WHERE id = $1 AND company_id = $2
           FOR SHARE"#,
    )
    .bind(row.trace_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    match source_outcome.as_deref() {
        Some("settlement_pending") => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "context_map_source_trace_settlement_pending",
                    "error": "context map source trace is settlement pending",
                })),
            ));
        }
        Some(_) => {}
        None => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "context_map_source_trace_unavailable",
                    "error": "context map source trace is unavailable for this company",
                })),
            ));
        }
    }

    let prior_body: String = if let Some(mid) = row.superseded_memory_id {
        let prior_body: Option<String> = sqlx::query_scalar(
            r#"SELECT COALESCE(body, '')
               FROM company_memory_entries
               WHERE id = $1 AND company_id = $2
               FOR SHARE"#,
        )
        .bind(mid)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        let Some(prior_body) = prior_body else {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "context_map_superseded_memory_unavailable",
                    "error": "superseded context-map memory is unavailable for this company",
                })),
            ));
        };
        prior_body
    } else {
        String::new()
    };

    let proposed = proposal_entries(&row.proposed_body, &row.proposed_edits.0, row.trace_id)?;
    let proposed_keys = proposed
        .iter()
        .map(|entry| entry.key.clone())
        .collect::<std::collections::HashSet<_>>();
    let (merged, retained) = context_map_peek::bounded_context_map(
        proposed,
        context_map_peek::parse_context_map_body(&prior_body),
        context_map_peek::configured_max_body_chars(),
    );
    if retained.is_empty()
        || !retained
            .iter()
            .any(|entry| proposed_keys.contains(&entry.key))
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "code": "context_map_budget_too_small",
                "error": "context map budget cannot retain a proposed entry",
            })),
        ));
    }
    let title = format!("Context map (trace {})", &row.trace_id.to_string()[..8]);
    let mut mem_req = MemoryWriteRequest::context_map_promotion(
        company_id,
        title,
        merged,
        vec![
            "artifact:context_map".into(),
            format!("ctx:trace:{}", row.trace_id),
            "peek:promoted".into(),
        ],
        verifier.as_str(),
    );
    let memory_id = match memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
        .await
        .map_err(db_err)?
    {
        memory_arbitrator::MemoryWriteTxOutcome::Stored { memory_id, .. } => memory_id,
        memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
            let denial_error = denial.error();
            memory_arbitrator::rollback_and_persist_memory_denial(pool, tx, denial)
                .await
                .map_err(db_err)?;
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "memory_admission_denied",
                    "error": denial_error.to_string(),
                })),
            ));
        }
    };

    if let Some(mid) = row.superseded_memory_id {
        let superseded = sqlx::query(
            r#"UPDATE company_memory_entries
               SET is_latest = false
               WHERE id = $1 AND company_id = $2"#,
        )
        .bind(mid)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?
        .rows_affected();
        if superseded != 1 {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "context_map_superseded_memory_unavailable",
                    "error": "superseded context-map memory changed during promotion",
                })),
            ));
        }
    }

    sqlx::query(
        r#"UPDATE context_map_proposals
           SET status = 'promoted', verifier = $1, verifier_notes = $2,
               verified_at = now(), updated_at = now(), promoted_memory_id = $3
           WHERE id = $4 AND company_id = $5"#,
    )
    .bind(&verifier)
    .bind(body.notes.as_deref())
    .bind(memory_id)
    .bind(proposal_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'context_map_promoted', 'context_map_proposal', $3, $4, 'high')"#,
    )
    .bind(company_id)
    .bind(&verifier)
    .bind(proposal_id)
    .bind(SqlxJson(json!({
        "trace_id": row.trace_id,
        "promoted_memory_id": memory_id,
        "human_authority": {
            "principal_token_id":human_authority.token_id,
            "membership_id":human_authority.membership_id,
            "human_identity_id":human_authority.human_identity_id,
            "role":human_authority.role,
        },
        "governance":governance,
    })))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "context_map_proposal_id": proposal_id,
        "status": "promoted",
        "promoted_memory_id": memory_id,
    })))
}

fn proposal_entries(
    body: &str,
    edits: &Value,
    trace_id: Uuid,
) -> Result<Vec<ContextMapEntry>, (StatusCode, Json<Value>)> {
    if edits.get("version").and_then(Value::as_u64) != Some(2) {
        // Proposals written before structured edits remain approvable.
        return Ok(context_map_peek::parse_context_map_body(body));
    }
    let Some(ops) = edits.get("ops").and_then(Value::as_array) else {
        return Err(invalid_proposal_edits());
    };
    let mut entries = Vec::with_capacity(ops.len());
    for op in ops {
        if op.get("op").and_then(Value::as_str) != Some("upsert") {
            return Err(invalid_proposal_edits());
        }
        let Some(value) = op.get("entry") else {
            return Err(invalid_proposal_edits());
        };
        let entry: ContextMapEntry =
            serde_json::from_value(value.clone()).map_err(|_| invalid_proposal_edits())?;
        if entry.trace_id != Some(trace_id) || !(1..=3).contains(&entry.priority) {
            return Err(invalid_proposal_edits());
        }
        entries.push(entry);
    }
    if entries.is_empty() {
        return Err(invalid_proposal_edits());
    }
    Ok(entries)
}

fn invalid_proposal_edits() -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "code": "context_map_invalid_proposal_edits",
            "error": "context map proposal edits are invalid",
        })),
    )
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.context_map_promotion", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": "database error"})),
    )
}

#[cfg(test)]
mod pending_source_trace_tests;

#[cfg(test)]
mod structured_edit_tests {
    use super::*;

    #[test]
    fn proposal_edits_must_cite_the_source_trace() {
        let source = Uuid::new_v4();
        let other = Uuid::new_v4();
        let edits = json!({
            "version": 2,
            "ops": [{
                "op": "upsert",
                "entry": {
                    "key": "path:a", "kind": "path", "priority": 3,
                    "text": "src/company_os", "trace_id": other,
                    "task_id": null, "turn": 1, "tool": "read_file"
                }
            }]
        });
        let err = proposal_entries("", &edits, source).unwrap_err();
        assert_eq!(err.1 .0["code"], "context_map_invalid_proposal_edits");
    }
}
