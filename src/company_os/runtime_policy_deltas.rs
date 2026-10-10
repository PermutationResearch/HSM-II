//! Review-only RuntimePolicyDelta inbox.
//!
//! This is the safe bridge between eval/meta-harness artifacts and live Company OS
//! behavior: proposals can be recorded, reviewed, and audited, but no worker
//! context or active runtime policy is changed by this module.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::db_err;
use super::no_db;
use super::separate_verifier;
use super::work_package_governance::require_company_agent_principal_tx;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runtime-policy/deltas",
            get(list_runtime_policy_deltas).post(create_runtime_policy_delta),
        )
        .route(
            "/api/company/companies/:company_id/runtime-policy/deltas/:delta_id/review",
            post(review_runtime_policy_delta),
        )
        .route(
            "/api/company/companies/:company_id/runtime-policy/deltas/:delta_id/verify",
            post(verify_runtime_policy_delta),
        )
}

#[derive(Deserialize)]
struct ListDeltasQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Deserialize)]
struct CreateDeltaBody {
    source: String,
    #[serde(default)]
    source_ref: Option<String>,
    title: String,
    rationale: String,
    #[serde(default)]
    delta: Value,
    #[serde(default)]
    evidence: Value,
    #[serde(default)]
    proposed_by: Option<String>,
    /// Optional optimistic baseline fence used by editors that clone the
    /// active full policy document before replacing one governed section.
    #[serde(default)]
    expected_active_policy_digest: Option<String>,
}

#[derive(Deserialize)]
struct ReviewDeltaBody {
    decision: String,
    #[serde(default)]
    reviewed_by: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

async fn list_runtime_policy_deltas(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListDeltasQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let status = q.status.unwrap_or_default();
    let source = q.source.unwrap_or_default();
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(rpd)::jsonb
           FROM runtime_policy_deltas rpd
           WHERE rpd.company_id = $1
             AND ($2::text = '' OR rpd.status = $2)
             AND ($3::text = '' OR rpd.source = $3)
           ORDER BY rpd.created_at DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(status.trim())
    .bind(source.trim())
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?
    .into_iter()
    .map(|row| {
        let mut row = row.0;
        if let Some(policy) = row.get("delta") {
            row["candidate_digest"] = Value::String(
                super::runtime_policy_activation::runtime_policy_digest(policy),
            );
        }
        row
    })
    .collect::<Vec<_>>();

    Ok(Json(json!({
        "runtime_policy_deltas": rows,
        "activation_note": "review-only; approved deltas are not live runtime policy until an explicit activation path consumes them"
    })))
}

async fn create_runtime_policy_delta(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CreateDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let source = clean_required("source", &body.source)?;
    let title = clean_required("title", &body.title)?;
    let rationale = clean_required("rationale", &body.rationale)?;
    let source_ref = body
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    super::governed_prompt::prompt_layers_from_runtime_policy(&body.delta).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error":"runtime_policy_prompt_program_invalid",
                "message":format!("typed prompt program was refused: {error:?}"),
            })),
        )
    })?;
    if body.delta.get("prompt_program").is_some() {
        let expected = body
            .expected_active_policy_digest
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error":"runtime_policy_prompt_baseline_required",
                        "message":"Typed prompt proposals must bind the active full-policy digest.",
                    })),
                )
            })?;
        if body
            .evidence
            .get("base_policy_digest")
            .and_then(Value::as_str)
            != Some(expected)
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error":"runtime_policy_prompt_baseline_evidence_mismatch",
                    "message":"Prompt proposal evidence must carry the expected active policy digest.",
                })),
            ));
        }
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;
    // zwzy D1 (agent-principal class): take the canonical authority lock inside
    // the handler's own transaction, before the class revalidation, so this route
    // can be registered handler-owned and the central guard hands its connection
    // back before the handler runs.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let authenticated = require_company_agent_principal_tx(&mut tx, company_id, &headers).await?;
    let proposed_by = separate_verifier::require_claim_matches_authenticated_proposer(
        &authenticated,
        body.proposed_by.as_deref(),
        "runtime_policy_delta_propose",
    )?;
    if let Some(expected_digest) = body
        .expected_active_policy_digest
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let active_policy: Option<SqlxJson<Value>> = sqlx::query_scalar(
            r#"SELECT policy FROM runtime_policy_versions
                WHERE company_id=$1 AND is_active=true
                ORDER BY activated_at DESC,id DESC LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("runtime_policy_active_baseline", error))?;
        let actual_digest = active_policy
            .as_ref()
            .map(|policy| super::runtime_policy_activation::runtime_policy_digest(&policy.0))
            .unwrap_or_else(super::runtime_policy_activation::no_active_policy_digest);
        if expected_digest != actual_digest {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"runtime_policy_active_baseline_changed",
                    "expected_active_policy_digest":expected_digest,
                    "actual_active_policy_digest":actual_digest,
                    "message":"Reload the active policy before proposing this prompt revision.",
                })),
            ));
        }
    }
    let candidate_digest = super::runtime_policy_activation::runtime_policy_digest(&body.delta);
    let delta_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_policy_deltas
           (company_id, source, source_ref, title, rationale, delta, evidence, proposed_by)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(source)
    .bind(source_ref)
    .bind(title)
    .bind(rationale)
    .bind(SqlxJson(body.delta))
    .bind(SqlxJson(body.evidence))
    .bind(proposed_by)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'runtime_policy_delta_proposed', 'runtime_policy_delta', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(proposed_by)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({
        "source": source,
        "source_ref": source_ref,
        "status": "pending_review",
        "activation": "none",
        "proposed_by_principal_id": authenticated.principal_id,
        "proposed_by_token_id": authenticated.principal_token_id,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    tx.commit()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;

    Ok(Json(json!({
        "runtime_policy_delta_id": delta_id,
        "candidate_digest":candidate_digest,
        "status": "pending_review",
        "activation": "none",
        "message": "RuntimePolicyDelta recorded for review; live worker behavior is unchanged."
    })))
}

#[derive(Deserialize)]
struct VerifyDeltaBody {
    #[serde(default)]
    verifier: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

async fn verify_runtime_policy_delta(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<VerifyDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;
    // Verification is a person-level review step. Revalidate the human
    // membership inside the write transaction before recording its identity.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let principal = super::http_api::require_human_approval_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.verifier.as_deref().unwrap_or(""),
    )
    .await;
    let (verifier, governance) = match principal {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                if let Err(error) = tx.rollback().await {
                    tracing::warn!(%company_id, %delta_id, %error, "runtime policy refusal rollback failed");
                }
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    "company-os-admission",
                    "runtime_policy_delta_verify_refused",
                    "runtime_policy_delta",
                    delta_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &verifier,
        &governance,
    )
    .await
    .map_err(|error| db_err("runtime policy verifier identity", error))?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &verifier,
            "runtime_policy_delta_verify_refused",
            "runtime_policy_delta",
            delta_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };

    let row: Option<(String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT delta.status, delta.proposed_by,
                  (SELECT (event.payload->>'proposed_by_principal_id')::uuid
                   FROM governance_events event
                   WHERE event.company_id=delta.company_id
                     AND event.action='runtime_policy_delta_proposed'
                     AND event.subject_type='runtime_policy_delta'
                     AND event.subject_id=delta.id::text
                     AND event.origin='system'
                   ORDER BY event.created_at DESC, event.id DESC LIMIT 1)
           FROM runtime_policy_deltas delta
           WHERE delta.id = $1 AND delta.company_id = $2
           FOR UPDATE OF delta"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    let Some((status, proposed_by, proposed_by_principal_id)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "runtime policy delta not found"})),
        ));
    };
    if status != "pending_review" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("cannot verify delta from status: {status}")
            })),
        ));
    }

    // Proposals are authored by an authenticated company agent; the verifier
    // is a human membership, a different principal class. The recorded agent
    // principal proves provenance, and the name fence keeps a visible actor
    // from verifying its own proposal.
    if proposed_by_principal_id.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"runtime_policy_proposer_principal_missing",
                "message":"Runtime policy verification requires authenticated proposer provenance",
            })),
        ));
    }
    separate_verifier::require_distinct_verifier(
        &verifier,
        &proposed_by,
        "runtime_policy_delta_verify",
    )?;

    let evidence_ok: bool = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_typeof(evidence) = 'object' AND evidence != '{}'::jsonb, false)
           FROM runtime_policy_deltas WHERE id = $1"#,
    )
    .bind(delta_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    if !evidence_ok {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "evidence object required before verify"})),
        ));
    }

    let affected = sqlx::query(
        r#"UPDATE runtime_policy_deltas
           SET verifier = $1, verified_at = now(), verifier_notes = $2, updated_at = now()
           WHERE id = $3 AND company_id = $4 AND status = 'pending_review'"#,
    )
    .bind(&verifier)
    .bind(body.notes.as_deref())
    .bind(delta_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?
    .rows_affected();
    if affected != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"runtime policy delta was concurrently reviewed"})),
        ));
    }

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'runtime_policy_delta_verified', 'runtime_policy_delta', $3, $4, 'medium', 'system')"#,
    )
    .bind(company_id)
    .bind(verifier)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({
        "activation": "none",
        "verifier_principal_id": human_authority.membership_id,
        "verifier_token_id": human_authority.token_id,
        "human_identity_id": human_authority.human_identity_id,
        "governance": governance,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    tx.commit()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;

    Ok(Json(json!({
        "runtime_policy_delta_id": delta_id,
        "verified": true,
        "message": "Verifier recorded; review approve then activate to apply policy"
    })))
}

async fn review_runtime_policy_delta(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ReviewDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let (decision, next_status) = match body.decision.trim() {
        "approve" => ("approve", "approved_review"),
        "reject" => ("reject", "rejected"),
        "supersede" => ("supersede", "superseded"),
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": format!("invalid decision: {other}; expected approve, reject, or supersede")
                })),
            ));
        }
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;
    // Review changes who may activate a runtime policy delta, so decisions are
    // made by a live device-authorized human in this write transaction.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let principal = super::http_api::require_human_approval_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.reviewed_by.as_deref().unwrap_or(""),
    )
    .await;
    let (reviewed_by, governance) = match principal {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                if let Err(error) = tx.rollback().await {
                    tracing::warn!(%company_id, %delta_id, %error, "runtime policy refusal rollback failed");
                }
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    "company-os-admission",
                    "runtime_policy_delta_review_refused",
                    "runtime_policy_delta",
                    delta_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &reviewed_by,
        &governance,
    )
    .await
    .map_err(|error| db_err("runtime policy human reviewer", error))?
    else {
        return Err(super::tool_call_approvals::human_membership_required());
    };
    let effect_class = "identity_or_permission_change";
    let required_authority =
        super::agent_oversight::required_authority_for_effect_class(effect_class);
    let authority_refusal = (decision == "approve")
        .then(|| {
            super::agent_oversight::effect_authority_refusal(
                effect_class,
                &human_authority.role,
                "approving a runtime policy delta",
            )
        })
        .flatten();
    if let Some(refusal) = authority_refusal {
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &reviewed_by,
            "runtime_policy_delta_review_refused",
            "runtime_policy_delta",
            delta_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let current: Option<(
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        String,
        Option<Uuid>,
    )> = sqlx::query_as(
        r#"SELECT delta.status, delta.verified_at, delta.proposed_by,
                  (SELECT (event.payload->>'proposed_by_principal_id')::uuid
                   FROM governance_events event
                   WHERE event.company_id=delta.company_id
                     AND event.action='runtime_policy_delta_proposed'
                     AND event.subject_type='runtime_policy_delta'
                     AND event.subject_id=delta.id::text
                     AND event.origin='system'
                   ORDER BY event.created_at DESC, event.id DESC LIMIT 1)
           FROM runtime_policy_deltas delta
           WHERE delta.id = $1 AND delta.company_id = $2
           FOR UPDATE OF delta"#,
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    let Some((current_status, verified_at, proposed_by, proposed_by_principal_id)) = current else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "runtime policy delta not found"})),
        ));
    };
    if current_status != "pending_review" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("cannot review delta from status: {current_status}")
            })),
        ));
    }

    // Proposals are authored by a company agent and reviewed by a human
    // membership (a distinct principal class); older proposals may lack the
    // agent principal ID. Either way the visible actors must differ.
    let _ = proposed_by_principal_id;
    separate_verifier::require_distinct_verifier(
        &reviewed_by,
        &proposed_by,
        "runtime_policy_delta_review",
    )?;

    if decision == "approve" && verified_at.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "delta must be verified before approval; POST .../verify first"
            })),
        ));
    }

    let affected = sqlx::query(
        r#"UPDATE runtime_policy_deltas
           SET status = $1,
               review_decision = $2,
               reviewed_by = $3,
               reviewed_at = now(),
               review_notes = $4,
               updated_at = now()
           WHERE id = $5 AND company_id = $6 AND status = 'pending_review'"#,
    )
    .bind(next_status)
    .bind(decision)
    .bind(&reviewed_by)
    .bind(body.notes.as_deref())
    .bind(delta_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?
    .rows_affected();
    if affected != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"runtime policy delta was concurrently reviewed"})),
        ));
    }

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'runtime_policy_delta_reviewed', 'runtime_policy_delta', $3, $4, 'medium', 'system')"#,
    )
    .bind(company_id)
    .bind(reviewed_by)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({
        "decision": decision,
        "status": next_status,
        "activation": "none",
        "effect_class":effect_class,
        "required_authority":required_authority,
        "reviewer_membership_id":human_authority.membership_id,
        "reviewer_human_identity_id":human_authority.human_identity_id,
        "reviewer_token_id":human_authority.token_id,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    tx.commit()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;

    Ok(Json(json!({
        "runtime_policy_delta_id": delta_id,
        "status": next_status,
        "activation": "none",
        "message": "Review recorded; live worker behavior is unchanged."
    })))
}

fn clean_required<'a>(
    field: &'static str,
    raw: &'a str,
) -> Result<&'a str, (StatusCode, Json<Value>)> {
    let value = raw.trim();
    if value.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("{field} is required")})),
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::super::work_package_governance::{hash_principal_token, PRINCIPAL_TOKEN_HEADER};
    use super::*;
    use sqlx::PgPool;

    fn authenticated(
        actor: &str,
    ) -> super::super::work_package_governance::AuthenticatedCompanyAgent {
        super::super::work_package_governance::AuthenticatedCompanyAgent {
            actor: actor.to_string(),
            principal_token_id: Uuid::nil(),
            principal_id: Uuid::nil(),
            principal_token: "test-token".to_string(),
        }
    }

    #[test]
    fn runtime_policy_verifier_is_the_authenticated_principal() {
        let codex = authenticated("codex");
        assert!(
            separate_verifier::require_claim_matches_authenticated_verifier(
                &codex,
                Some("operator"),
                "runtime_policy_delta_verify"
            )
            .is_err()
        );
        assert!(separate_verifier::require_distinct_authenticated_verifier(
            &codex,
            "codex",
            "runtime_policy_delta_verify"
        )
        .is_err());
        assert_eq!(
            separate_verifier::require_claim_matches_authenticated_verifier(
                &codex,
                None,
                "runtime_policy_delta_verify"
            )
            .unwrap(),
            "codex"
        );
    }

    async fn human_owner_headers(pool: &PgPool, company_id: Uuid, actor: &str) -> HeaderMap {
        let authority = super::super::tool_call_approvals::seed_test_human_decision_authority(
            pool, company_id, actor, "owner",
        )
        .await;
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            authority.principal_token.parse().unwrap(),
        );
        headers
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_policy_api_rejects_a_forged_operator_and_self_verification(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('runtime-verifier-auth','Runtime Verifier Auth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'candidate-a','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("principal");
        let token = "hsmp_runtime_verifier_auth";
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'candidate-a',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(hash_principal_token(token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .expect("principal token");
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-verifier-auth"),
            Some(pool.clone()),
        );
        let forged_proposer = create_runtime_policy_delta(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(CreateDeltaBody {
                source: "test".to_string(),
                source_ref: None,
                title: "Forged proposer".to_string(),
                rationale: "test".to_string(),
                delta: json!({}),
                evidence: json!({"proof": true}),
                proposed_by: Some("operator".to_string()),
                expected_active_policy_digest: None,
            }),
        )
        .await
        .expect_err("a submitted proposer cannot replace the token principal");
        assert_eq!(forged_proposer.0, StatusCode::FORBIDDEN);

        let created = create_runtime_policy_delta(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(CreateDeltaBody {
                source: "test".to_string(),
                source_ref: None,
                title: "Authenticated proposer".to_string(),
                rationale: "test".to_string(),
                delta: json!({}),
                evidence: json!({"proof": true}),
                proposed_by: None,
                expected_active_policy_digest: None,
            }),
        )
        .await
        .expect("authenticated proposer creates the delta");
        let delta_id = created.0["runtime_policy_delta_id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("created delta id");
        let stored_proposer: String =
            sqlx::query_scalar("SELECT proposed_by FROM runtime_policy_deltas WHERE id=$1")
                .bind(delta_id)
                .fetch_one(&pool)
                .await
                .expect("stored proposer");
        assert_eq!(stored_proposer, "candidate-a");
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at)
               VALUES($1,'attacker','runtime_policy_delta_proposed','runtime_policy_delta',$2,$3,'info','external',clock_timestamp()+interval '1 hour')"#,
        )
        .bind(company_id)
        .bind(delta_id.to_string())
        .bind(SqlxJson(json!({
            "proposed_by_principal_id": Uuid::new_v4(),
        })))
        .execute(&pool)
        .await
        .expect("external forged receipt");

        let human_candidate_headers = human_owner_headers(&pool, company_id, "candidate-a").await;
        let forged = verify_runtime_policy_delta(
            State(state.clone()),
            Path((company_id, delta_id)),
            human_candidate_headers.clone(),
            Json(VerifyDeltaBody {
                verifier: Some("operator".to_string()),
                notes: None,
            }),
        )
        .await
        .expect_err("a submitted operator name cannot replace the token principal");
        assert_eq!(forged.0, StatusCode::FORBIDDEN);

        let self_review = verify_runtime_policy_delta(
            State(state.clone()),
            Path((company_id, delta_id)),
            human_candidate_headers.clone(),
            Json(VerifyDeltaBody {
                verifier: None,
                notes: None,
            }),
        )
        .await
        .expect_err("the authenticated proposer cannot verify its own delta");
        assert_eq!(self_review.0, StatusCode::FORBIDDEN);
        sqlx::query("UPDATE company_agents SET name='candidate-renamed' WHERE id=$1")
            .bind(principal_id)
            .execute(&pool)
            .await
            .expect("rename proposer");
        let renamed_self_review = verify_runtime_policy_delta(
            State(state),
            Path((company_id, delta_id)),
            human_candidate_headers,
            Json(VerifyDeltaBody {
                verifier: None,
                notes: None,
            }),
        )
        .await
        .expect_err("renaming the proposer cannot bypass immutable distinctness");
        assert_eq!(renamed_self_review.0, StatusCode::FORBIDDEN);
        assert_eq!(
            renamed_self_review.1 .0["error"],
            "separate_verifier_required"
        );

        let reviewer_headers = human_owner_headers(&pool, company_id, "reviewer-b").await;
        let _ = verify_runtime_policy_delta(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-runtime-verifier-auth-success"),
                Some(pool.clone()),
            )),
            Path((company_id, delta_id)),
            reviewer_headers.clone(),
            Json(VerifyDeltaBody {
                verifier: None,
                notes: None,
            }),
        )
        .await
        .expect("distinct authenticated reviewer succeeds");
        let stored: Option<String> =
            sqlx::query_scalar("SELECT verifier FROM runtime_policy_deltas WHERE id=$1")
                .bind(delta_id)
                .fetch_one(&pool)
                .await
                .expect("stored verifier");
        assert_eq!(stored.as_deref(), Some("reviewer-b"));

        let approver_headers = human_owner_headers(&pool, company_id, "reviewer-c").await;
        let review_state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-reviewer-auth"),
            Some(pool.clone()),
        );
        let forged_review = review_runtime_policy_delta(
            State(review_state.clone()),
            Path((company_id, delta_id)),
            approver_headers.clone(),
            Json(ReviewDeltaBody {
                decision: "approve".to_string(),
                reviewed_by: Some("operator".to_string()),
                notes: None,
            }),
        )
        .await
        .expect_err("submitted reviewer cannot replace the token principal");
        assert_eq!(forged_review.0, StatusCode::FORBIDDEN);
        let _ = review_runtime_policy_delta(
            State(review_state),
            Path((company_id, delta_id)),
            approver_headers,
            Json(ReviewDeltaBody {
                decision: "approve".to_string(),
                reviewed_by: None,
                notes: None,
            }),
        )
        .await
        .expect("authenticated reviewer approves the verified delta");
        let reviewed_by: Option<String> =
            sqlx::query_scalar("SELECT reviewed_by FROM runtime_policy_deltas WHERE id=$1")
                .bind(delta_id)
                .fetch_one(&pool)
                .await
                .expect("stored reviewer");
        assert_eq!(reviewed_by.as_deref(), Some("reviewer-c"));

        let late_verify = verify_runtime_policy_delta(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-runtime-late-verifier"),
                Some(pool.clone()),
            )),
            Path((company_id, delta_id)),
            reviewer_headers,
            Json(VerifyDeltaBody {
                verifier: None,
                notes: Some("must not overwrite approved identity".to_string()),
            }),
        )
        .await
        .expect_err("verification cannot rewrite an already-reviewed delta");
        assert_eq!(late_verify.0, StatusCode::CONFLICT);
        let (verifier, verification_receipts): (Option<String>, i64) = sqlx::query_as(
            r#"SELECT verifier,
                      (SELECT count(*) FROM governance_events
                       WHERE company_id=$2 AND subject_id=$1::text
                         AND action='runtime_policy_delta_verified')
               FROM runtime_policy_deltas WHERE id=$1"#,
        )
        .bind(delta_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("stored verifier remains stable");
        assert_eq!(verifier.as_deref(), Some("reviewer-b"));
        assert_eq!(verification_receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_policy_proposer_cannot_approve_its_own_verified_delta(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('runtime-self-review','Runtime Self Review') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("company");
        let mut principal_headers = Vec::new();
        for (name, token) in [
            ("proposer-a", "hsmp_runtime_self_review_a"),
            ("verifier-b", "hsmp_runtime_self_review_b"),
        ] {
            let principal_id: Uuid = sqlx::query_scalar(
                "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,$2,'worker','active') RETURNING id",
            )
            .bind(company_id)
            .bind(name)
            .fetch_one(&pool)
            .await
            .expect("principal");
            sqlx::query(
                "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,$2,$3,'test','company_agent',$4)",
            )
            .bind(company_id)
            .bind(name)
            .bind(hash_principal_token(token))
            .bind(principal_id)
            .execute(&pool)
            .await
            .expect("principal token");
            let mut headers = HeaderMap::new();
            headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
            principal_headers.push(headers);
        }
        let proposer_headers = principal_headers[0].clone();
        let verifier_headers = human_owner_headers(&pool, company_id, "verifier-b").await;
        let human_proposer_headers = human_owner_headers(&pool, company_id, "proposer-a").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-runtime-self-review"),
            Some(pool.clone()),
        );
        let created = create_runtime_policy_delta(
            State(state.clone()),
            Path(company_id),
            proposer_headers.clone(),
            Json(CreateDeltaBody {
                source: "test".to_string(),
                source_ref: None,
                title: "Self review".to_string(),
                rationale: "test".to_string(),
                delta: json!({}),
                evidence: json!({"proof": true}),
                proposed_by: None,
                expected_active_policy_digest: None,
            }),
        )
        .await
        .expect("proposer creates the delta");
        let delta_id = created.0["runtime_policy_delta_id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("created delta id");
        verify_runtime_policy_delta(
            State(state.clone()),
            Path((company_id, delta_id)),
            verifier_headers,
            Json(VerifyDeltaBody {
                verifier: None,
                notes: None,
            }),
        )
        .await
        .expect("a distinct principal verifies the delta");

        let self_approval = review_runtime_policy_delta(
            State(state),
            Path((company_id, delta_id)),
            human_proposer_headers,
            Json(ReviewDeltaBody {
                decision: "approve".to_string(),
                reviewed_by: None,
                notes: None,
            }),
        )
        .await
        .expect_err("the proposer cannot approve its own delta");
        assert_eq!(self_approval.0, StatusCode::FORBIDDEN);
        assert_eq!(
            self_approval.1 .0["error"], "separate_verifier_required",
            "self-approval must be refused by the separate-verifier rule: {:?}",
            self_approval.1 .0
        );
        let (status, reviewed_by): (String, Option<String>) =
            sqlx::query_as("SELECT status, reviewed_by FROM runtime_policy_deltas WHERE id=$1")
                .bind(delta_id)
                .fetch_one(&pool)
                .await
                .expect("delta row");
        assert_eq!(
            status, "pending_review",
            "a refused self-approval must not change status"
        );
        assert_eq!(reviewed_by, None);
    }
}
