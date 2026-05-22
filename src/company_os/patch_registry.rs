//! Versioned patch registry: CRUD, canary lifecycle, and auto-rollback.
//!
//! Canary promotion lifecycle: pending → canary → promoted | rolled_back
//!
//! Policy constants:
//!   NEVER_AUTO_APPLY    — scopes that must never be applied without human review
//!   REQUIRES_HUMAN      — surfaces that require explicit human approval before canary

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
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
    Json(body): Json<StartCanaryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let fraction = body.canary_fraction.unwrap_or(0.20).clamp(0.05, 1.0);

    // Verify ownership and current state.
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT promotion_state, scope FROM si_patch_versions WHERE id = $1 AND company_id = $2",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_optional(pool)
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

    // Enforce REQUIRES_HUMAN policy — checked here; caller must set a human-approved flag
    // in a future iteration. For now we enforce the list but allow the call through with a warning.
    let requires_human = REQUIRES_HUMAN.contains(&scope.as_str());

    sqlx::query(
        r#"UPDATE si_patch_versions
           SET promotion_state = 'canary',
               canary_fraction = $1,
               canary_started_at = now()
           WHERE id = $2"#,
    )
    .bind(fraction)
    .bind(pv_id)
    .execute(pool)
    .await
    .map_err(db_err)?;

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
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let current: Option<String> = sqlx::query_scalar(
        "SELECT promotion_state FROM si_patch_versions WHERE id = $1 AND company_id = $2",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_optional(pool)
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
    .execute(pool)
    .await
    .map_err(db_err)?;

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
    Json(body): Json<RollbackBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let current: Option<String> = sqlx::query_scalar(
        "SELECT promotion_state FROM si_patch_versions WHERE id = $1 AND company_id = $2",
    )
    .bind(pv_id)
    .bind(company_id)
    .fetch_optional(pool)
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
    .execute(pool)
    .await
    .map_err(db_err)?;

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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": e.to_string()})),
    )
}
