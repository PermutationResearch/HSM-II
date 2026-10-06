//! Versioned patch registry: CRUD, canary lifecycle, and auto-rollback.
//!
//! Canary promotion lifecycle: pending → canary → promoted | rolled_back
//!
//! Policy constants:
//!   NEVER_AUTO_APPLY    — scopes that must never be applied without human review
//!   REQUIRES_HUMAN      — surfaces that require explicit human approval before canary

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

use super::no_db;
use crate::console::ConsoleState;

// ---------------------------------------------------------------------------
// Policy constants
// ---------------------------------------------------------------------------

/// Patch scopes that must never be applied without explicit human approval.
#[allow(dead_code)]
pub const NEVER_AUTO_APPLY: &[&str] = &["system_policy", "access_control"];

/// Surfaces where human sign-off is required before canary starts.
pub const REQUIRES_HUMAN: &[&str] = &["prompt_prefix", "tool_description"];

/// Minimum promotion_score required for auto-promote (human override always allowed).
#[allow(dead_code)]
pub const AUTO_PROMOTE_THRESHOLD: f64 = 0.60;

/// Rollback trigger: promotion_score below this after 48h in canary.
pub const AUTO_ROLLBACK_THRESHOLD: f64 = 0.30;

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/self-improvement/patch-versions",
            get(list_patch_versions),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/patch-versions/:pv_id/start-canary",
            post(start_canary),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/patch-versions/:pv_id/promote",
            post(promote),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/patch-versions/:pv_id/rollback",
            post(rollback),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/patch-versions/:pv_id/metrics",
            get(get_metrics),
        )
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct StartCanaryBody {
    canary_fraction: Option<f64>,
}

async fn list_patch_versions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT row_to_json(p)::jsonb
           FROM si_patch_versions p
           WHERE p.company_id = $1
           ORDER BY p.created_at DESC
           LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();

    Ok(Json(json!({ "patch_versions": rows })))
}

async fn start_canary(
    State(st): State<ConsoleState>,
    Path((company_id, pv_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<StartCanaryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let fraction = body.canary_fraction.unwrap_or(0.20).clamp(0.05, 1.0);

    // Verify ownership and current state.
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT promotion_state, scope FROM si_patch_versions WHERE id = $1 AND company_id = $2",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;

    let Some((state, scope)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "patch version not found"})),
        ));
    };

    if state != "pending" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": format!("cannot start canary from state: {state}")})),
        ));
    }

    // Enforce both human-review policies. There is currently no channel for a
    // caller to attest that human sign-off happened, so these scopes fail
    // closed instead of proceeding into canary with only a warning echoed
    // back — matching the module doc's stated guarantee.
    let requires_human = REQUIRES_HUMAN.contains(&scope.as_str())
        || NEVER_AUTO_APPLY.contains(&scope.as_str());
    if requires_human {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "scope requires explicit human approval before canary; no approval channel is wired yet",
                "scope": scope,
                "requires_human_followup": true,
            })),
        ));
    }

    sqlx::query(
        r#"UPDATE si_patch_versions
           SET promotion_state = 'canary',
               canary_fraction = $1,
               canary_started_at = now()
           WHERE id = $2"#,
    )
    .bind(fraction)
    .bind(pv_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "si_patch_version_canary_started",
        "si_patch_version",
        &pv_id.to_string(),
        json!({
            "from_state": state,
            "canary_fraction": fraction,
            "scope": scope,
            "requires_human_followup": requires_human,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "patch_version_id": pv_id,
        "promotion_state": "canary",
        "canary_fraction": fraction,
        "requires_human_followup": requires_human,
    })))
}

async fn promote(
    State(st): State<ConsoleState>,
    Path((company_id, pv_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT promotion_state FROM si_patch_versions WHERE id = $1 AND company_id = $2",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;

    let Some(state) = current else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "patch version not found"})),
        ));
    };

    if state != "canary" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": format!("cannot promote from state: {state}")})),
        ));
    }

    sqlx::query(
        "UPDATE si_patch_versions SET promotion_state = 'promoted', promoted_at = now() WHERE id = $1",
    )
    .bind(pv_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "si_patch_version_promoted",
        "si_patch_version",
        &pv_id.to_string(),
        json!({ "from_state": state }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(
        json!({ "patch_version_id": pv_id, "promotion_state": "promoted" }),
    ))
}

#[derive(Deserialize)]
struct RollbackBody {
    reason: Option<String>,
}

async fn rollback(
    State(st): State<ConsoleState>,
    Path((company_id, pv_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RollbackBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,
    )
    .await?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT promotion_state FROM si_patch_versions WHERE id = $1 AND company_id = $2",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;

    let Some(state) = current else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "patch version not found"})),
        ));
    };

    if state == "rolled_back" || state == "pending" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": format!("cannot rollback from state: {state}")})),
        ));
    }

    let reason = body.reason.as_deref().unwrap_or("manual rollback");

    sqlx::query(
        r#"UPDATE si_patch_versions
           SET promotion_state = 'rolled_back',
               rolled_back_at = now(),
               rollback_reason = $1
           WHERE id = $2"#,
    )
    .bind(reason)
    .bind(pv_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "si_patch_version_rolled_back",
        "si_patch_version",
        &pv_id.to_string(),
        json!({ "from_state": state, "rollback_reason": reason }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "patch_version_id": pv_id,
        "promotion_state": "rolled_back",
        "rollback_reason": reason,
    })))
}

async fn get_metrics(
    State(st): State<ConsoleState>,
    Path((company_id, pv_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Verify ownership.
    let owned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM si_patch_versions WHERE id = $1 AND company_id = $2)",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;

    if !owned {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "patch version not found"})),
        ));
    }

    let metrics = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT row_to_json(m)::jsonb
           FROM si_canary_metrics m
           WHERE m.patch_version_id = $1
           ORDER BY m.measured_at DESC
           LIMIT 50"#,
    )
    .bind(pv_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();

    Ok(Json(json!({ "metrics": metrics })))
}

// ---------------------------------------------------------------------------
// Auto-rollback helper (called from maybe_run_weekly_nudges)
// ---------------------------------------------------------------------------

/// Roll back any canary patches that have been live for ≥48h and have
/// promotion_score below AUTO_ROLLBACK_THRESHOLD.
pub async fn auto_rollback_stale_canaries(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    // Find canary patches older than 48h with a recent low promotion_score.
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT p.id
           FROM si_patch_versions p
           JOIN si_canary_metrics m ON m.patch_version_id = p.id
           WHERE p.company_id = $1
             AND p.promotion_state = 'canary'
             AND p.canary_started_at < now() - INTERVAL '48 hours'
             AND m.promotion_score < $2
             AND m.measured_at = (
                 SELECT MAX(m2.measured_at)
                 FROM si_canary_metrics m2
                 WHERE m2.patch_version_id = p.id
             )"#,
    )
    .bind(company_id)
    .bind(AUTO_ROLLBACK_THRESHOLD)
    .fetch_all(pool)
    .await?;

    for &pv_id in &candidates {
        sqlx::query(
            r#"UPDATE si_patch_versions
               SET promotion_state = 'rolled_back',
                   rolled_back_at = now(),
                   rollback_reason = 'auto-rollback: promotion_score below threshold after 48h'
               WHERE id = $1"#,
        )
        .bind(pv_id)
        .execute(pool)
        .await?;

        tracing::info!(
            target: "hsm.patch_registry",
            patch_version_id = %pv_id,
            "auto-rolled-back canary patch"
        );
    }

    Ok(candidates)
}

/// Verified-platform variant used only by the manual global operation ledger.
/// Every rollback, tenant receipt, and append-only operation effect commits in
/// one generation-fenced transaction. The scheduler helper above deliberately
/// remains a distinct system-automation lane.
pub(crate) async fn auto_rollback_stale_canaries_for_operation(
    pool: &PgPool,
    company_id: Uuid,
    operation_id: Uuid,
    lease_generation: i64,
    cutoff_at: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT p.id
             FROM si_patch_versions p
             JOIN si_canary_metrics m ON m.patch_version_id=p.id
            WHERE p.company_id=$1 AND p.promotion_state='canary'
              AND p.canary_started_at<$2-interval '48 hours'
              AND m.promotion_score<$3 AND m.measured_at<=$2
              AND m.measured_at=(SELECT max(m2.measured_at) FROM si_canary_metrics m2
                                  WHERE m2.patch_version_id=p.id AND m2.measured_at<=$2)
            ORDER BY p.id"#,
    )
    .bind(company_id)
    .bind(cutoff_at)
    .bind(AUTO_ROLLBACK_THRESHOLD)
    .fetch_all(pool)
    .await?;
    let mut applied = Vec::new();
    for patch_id in candidates {
        let effect_key = patch_id.to_string();
        let mut tx = pool.begin().await?;
        let Some((actor, governance)) =
            super::self_improvement::lock_weekly_platform_generation_tx(
                &mut tx,
                operation_id,
                lease_generation,
            )
            .await?
        else {
            return Err(sqlx::Error::Protocol(
                "stale weekly platform operation generation".into(),
            ));
        };
        if super::self_improvement::platform_effect_exists_tx(
            &mut tx,
            operation_id,
            "canary_rollback",
            &effect_key,
        )
        .await?
        {
            tx.commit().await?;
            continue;
        }
        let updated = sqlx::query(
            r#"UPDATE si_patch_versions
                  SET promotion_state='rolled_back',rolled_back_at=clock_timestamp(),
                      rollback_reason='auto-rollback: promotion_score below threshold after 48h'
                WHERE id=$1 AND company_id=$2 AND promotion_state='canary'
                  AND canary_started_at<$3-interval '48 hours'"#,
        )
        .bind(patch_id)
        .bind(company_id)
        .bind(cutoff_at)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            tx.rollback().await?;
            continue;
        }
        let detail = json!({
            "operation_id":operation_id,
            "lease_generation":lease_generation,
            "effect_kind":"canary_rollback",
            "effect_key":effect_key.clone(),
            "subject_type":"si_patch_version",
            "subject_id":patch_id,
            "patch_version_id":patch_id,
            "reason":"promotion_score below threshold after 48h",
        });
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'self_improvement_canary_rollback','si_patch_version',$3,$4,'warn','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(patch_id.to_string())
        .bind(SqlxJson(super::work_package_governance::with_governance(
            detail.clone(), &governance,
        )))
        .fetch_one(&mut *tx)
        .await?;
        super::self_improvement::insert_platform_effect_tx(
            &mut tx,
            operation_id,
            company_id,
            lease_generation,
            "canary_rollback",
            &effect_key,
            "si_patch_version",
            &patch_id.to_string(),
            receipt_id,
            detail,
        )
        .await?;
        tx.commit().await?;
        applied.push(patch_id);
    }
    Ok(applied)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": e.to_string()})),
    )
}
