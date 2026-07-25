//! Review-only RuntimePolicyDelta inbox.
//!
//! This is the safe bridge between eval/meta-harness artifacts and live Company OS
//! behavior: proposals can be recorded, reviewed, and audited, but no worker
//! context or active runtime policy is changed by this module.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::separate_verifier;
use super::{db_err, verify_company};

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
    .map(|row| row.0)
    .collect::<Vec<_>>();

    Ok(Json(json!({
        "runtime_policy_deltas": rows,
        "activation_note": "review-only; approved deltas are not live runtime policy until an explicit activation path consumes them"
    })))
}

async fn create_runtime_policy_delta(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<CreateDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let source = clean_required("source", &body.source)?;
    let title = clean_required("title", &body.title)?;
    let rationale = clean_required("rationale", &body.rationale)?;
    let proposed_by = body
        .proposed_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("operator");
    let source_ref = body
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;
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
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_delta_proposed', 'runtime_policy_delta', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(proposed_by)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({
        "source": source,
        "source_ref": source_ref,
        "status": "pending_review",
        "activation": "none"
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    tx.commit()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;

    Ok(Json(json!({
        "runtime_policy_delta_id": delta_id,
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

/// A verifier identity must be **asserted**, never defaulted.
///
/// This previously fell back to `"operator"`, which
/// [`separate_verifier::is_platform_operator`] treats as a tie-breaking platform
/// actor and waves through. Omitting the field therefore turned the
/// separate-verifier gate off, letting whoever proposed a delta verify it by
/// sending an empty body. Defaulting an identity that exists solely to be
/// compared against another identity is never correct.
fn required_verifier(supplied: Option<&str>) -> Result<&str, (StatusCode, Json<Value>)> {
    supplied
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "verifier_required",
                    "message": "verify requires an explicit verifier; it is checked against the proposer and must never be defaulted",
                })),
            )
        })
}

async fn verify_runtime_policy_delta(
    State(st): State<ConsoleState>,
    Path((company_id, delta_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<VerifyDeltaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let verifier = required_verifier(body.verifier.as_deref())?;

    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT status, proposed_by FROM runtime_policy_deltas WHERE id = $1 AND company_id = $2",
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    let Some((status, proposed_by)) = row else {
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

    separate_verifier::require_distinct_verifier(
        verifier,
        &proposed_by,
        "runtime_policy_delta_verify",
    )?;

    let evidence_ok: bool = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_typeof(evidence) = 'object' AND evidence != '{}'::jsonb, false)
           FROM runtime_policy_deltas WHERE id = $1"#,
    )
    .bind(delta_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    if !evidence_ok {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "evidence object required before verify"})),
        ));
    }

    sqlx::query(
        r#"UPDATE runtime_policy_deltas
           SET verifier = $1, verified_at = now(), verifier_notes = $2, updated_at = now()
           WHERE id = $3 AND company_id = $4"#,
    )
    .bind(verifier)
    .bind(body.notes.as_deref())
    .bind(delta_id)
    .bind(company_id)
    .execute(pool)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_delta_verified', 'runtime_policy_delta', $3, $4, 'medium')"#,
    )
    .bind(company_id)
    .bind(verifier)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({ "activation": "none" })))
    .execute(pool)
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
            ))
        }
    };
    let reviewed_by = body
        .reviewed_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("operator");

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT status FROM runtime_policy_deltas WHERE id = $1 AND company_id = $2",
    )
    .bind(delta_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    let Some(current_status) = current else {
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

    if decision == "approve" && !super::env_flags::runtime_policy_skip_verify() {
        let verified: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "SELECT verified_at FROM runtime_policy_deltas WHERE id = $1 AND company_id = $2",
        )
        .bind(delta_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| db_err("runtime_policy_deltas", e))?;
        if verified.is_none() {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "delta must be verified before approval; POST .../verify first"
                })),
            ));
        }
    }

    sqlx::query(
        r#"UPDATE runtime_policy_deltas
           SET status = $1,
               review_decision = $2,
               reviewed_by = $3,
               reviewed_at = now(),
               review_notes = $4,
               updated_at = now()
           WHERE id = $5 AND company_id = $6"#,
    )
    .bind(next_status)
    .bind(decision)
    .bind(reviewed_by)
    .bind(body.notes.as_deref())
    .bind(delta_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("runtime_policy_deltas", e))?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'runtime_policy_delta_reviewed', 'runtime_policy_delta', $3, $4, 'medium')"#,
    )
    .bind(company_id)
    .bind(reviewed_by)
    .bind(delta_id.to_string())
    .bind(SqlxJson(json!({
        "decision": decision,
        "status": next_status,
        "activation": "none"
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
    use super::*;

    #[test]
    fn a_verifier_must_be_asserted_not_defaulted() {
        // The regression this guards: an omitted verifier used to default to
        // "operator", which the separate-verifier rule treats as a platform
        // actor and waves through — so a proposer could verify their own
        // runtime policy delta by sending an empty body.
        for omitted in [None, Some(""), Some("   ")] {
            let refused = required_verifier(omitted);
            assert!(refused.is_err(), "verifier {omitted:?} must be refused");
            assert_eq!(refused.unwrap_err().0, StatusCode::BAD_REQUEST);
        }
        assert_eq!(
            required_verifier(Some("  reviewer-b ")).unwrap(),
            "reviewer-b"
        );
    }

    #[test]
    fn defaulting_to_a_platform_name_would_have_bypassed_the_gate() {
        // Pins WHY the default was unsafe rather than merely that it is gone:
        // the old fallback value is on the bypass list, so the gate could not
        // have caught a self-verification.
        assert!(separate_verifier::is_platform_operator("operator"));
        assert!(
            separate_verifier::require_distinct_verifier("operator", "codex", "regression").is_ok(),
            "a platform-operator verifier bypasses the distinctness check"
        );
        // With a real, distinct identity the gate does its job in both directions.
        assert!(
            separate_verifier::require_distinct_verifier("codex", "codex", "regression").is_err(),
            "self-verification by a non-platform actor must be refused"
        );
        assert!(
            separate_verifier::require_distinct_verifier("reviewer-b", "codex", "regression")
                .is_ok()
        );
    }
}
