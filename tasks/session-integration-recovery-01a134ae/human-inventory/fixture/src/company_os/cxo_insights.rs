//! DB-to-CXO productization: persist dashboards, install checks, anomaly → task routing.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::{bad_request, db_err, not_found, verify_company};

/// Relative drift from a check's stored baseline that counts as a meaningful
/// business change rather than floating-point noise. Matches the sibling
/// "material" convention this codebase already uses for deciding whether a
/// numeric change is real or noise (see
/// `region_promotion_gate::MATERIAL_IMPROVEMENT_FRACTION`, also 5%): small
/// enough to still catch a genuine KPI move, large enough that ordinary
/// float rounding or single-sample jitter in `observed` never crosses it.
const ANOMALY_DRIFT_FRACTION: f64 = 0.05;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/intelligence/dashboards",
            get(list_dashboards).post(promote_dashboard),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/dashboards/:dashboard_id/activate",
            post(activate_dashboard),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/checks",
            get(list_checks).post(install_check),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/db-preview/promote",
            post(promote_db_preview),
        )
}

#[derive(Deserialize)]
struct PromoteDashboardBody {
    title: String,
    #[serde(default)]
    version: Option<String>,
    spec: Value,
    #[serde(default)]
    source_preview: Value,
    #[serde(default)]
    promoted_by: Option<String>,
}

#[derive(Deserialize)]
struct InstallCheckBody {
    title: String,
    #[serde(default)]
    dashboard_version_id: Option<Uuid>,
    #[serde(default)]
    check_kind: Option<String>,
    spec: Value,
    #[serde(default)]
    interval_sec: Option<i32>,
    #[serde(default)]
    baseline_value: Option<Value>,
}

#[derive(Deserialize)]
struct PromoteDbPreviewBody {
    preview: Value,
    #[serde(default)]
    promoted_by: Option<String>,
}

async fn list_dashboards(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(d)::jsonb FROM executive_dashboard_versions d
           WHERE d.company_id = $1 ORDER BY d.created_at DESC LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("cxo_insights", e))?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();
    Ok(Json(json!({ "dashboards": rows })))
}

async fn promote_dashboard(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PromoteDashboardBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(bad_request("title is required"));
    }
    let version = body
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("dashboard-{}", Utc::now().format("%Y%m%d%H%M%S")));
    let source_preview = with_promoted_by(body.source_preview, body.promoted_by.as_deref());
    let mut tx = pool.begin().await.map_err(|e| db_err("cxo_insights", e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let id = insert_dashboard_draft_tx(
        &mut tx,
        company_id,
        &version,
        title,
        body.spec,
        source_preview,
    )
    .await
    .map_err(|e| db_err("cxo_insights", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "executive_dashboard_promoted",
        "executive_dashboard_version",
        &id.to_string(),
        json!({ "version": version, "status": "draft" }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("cxo_insights", e))?;
    Ok(Json(json!({
        "dashboard_id": id,
        "version": version,
        "status": "draft"
    })))
}

async fn activate_dashboard(
    State(st): State<ConsoleState>,
    Path((company_id, dashboard_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("cxo_insights", e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    sqlx::query(
        "UPDATE executive_dashboard_versions SET status = 'superseded' WHERE company_id = $1 AND status = 'active'",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("cxo_insights", e))?;
    let affected = sqlx::query(
        r#"UPDATE executive_dashboard_versions
           SET status = 'active', activated_at = now(), activated_by = 'operator'
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(dashboard_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("cxo_insights", e))?
    .rows_affected();
    if affected == 0 {
        return Err(not_found("dashboard not found"));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "executive_dashboard_activated",
        "executive_dashboard_version",
        &dashboard_id.to_string(),
        json!({ "status": "active" }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("cxo_insights", e))?;
    Ok(Json(
        json!({ "dashboard_id": dashboard_id, "status": "active" }),
    ))
}

async fn list_checks(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(c)::jsonb FROM scheduled_insight_checks c
           WHERE c.company_id = $1 ORDER BY c.created_at DESC LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("cxo_insights", e))?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();
    Ok(Json(json!({ "checks": rows })))
}

async fn install_check(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<InstallCheckBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(bad_request("title is required"));
    }
    let kind = body
        .check_kind
        .as_deref()
        .unwrap_or("kpi_threshold")
        .trim()
        .to_string();
    let interval = body.interval_sec.unwrap_or(86400).clamp(300, 604_800);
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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO scheduled_insight_checks
           (company_id, dashboard_version_id, title, check_kind, spec, interval_sec, baseline_value)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.dashboard_version_id)
    .bind(title)
    .bind(&kind)
    .bind(SqlxJson(body.spec))
    .bind(interval)
    .bind(body.baseline_value.as_ref().map(SqlxJson))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("cxo_insights", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "insight_check_installed",
        "scheduled_insight_check",
        &id.to_string(),
        json!({ "check_kind": kind, "interval_sec": interval }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "check_id": id, "status": "active" })))
}

async fn promote_db_preview(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PromoteDbPreviewBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let executive = body
        .preview
        .get("executive_dashboard")
        .cloned()
        .unwrap_or_else(|| body.preview.clone());
    let title = executive
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Executive dashboard")
        .to_string();
    let version = format!("db-preview-{}", Utc::now().format("%Y%m%d%H%M%S"));
    let source_preview = with_promoted_by(body.preview.clone(), body.promoted_by.as_deref());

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
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let dashboard_id = insert_dashboard_draft_tx(
        &mut tx,
        company_id,
        &version,
        &title,
        executive.clone(),
        source_preview,
    )
    .await
    .map_err(|e| db_err("cxo_insights", e))?;

    let workflows = body
        .preview
        .get("scheduled_insight_workflows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut installed_checks = Vec::new();
    for wf in workflows.iter().take(20) {
        let wf_title = wf
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Insight check")
            .to_string();
        let interval = wf
            .get("cadence")
            .and_then(|v| v.as_str())
            .map(|c| if c == "hourly" { 3600 } else { 86400 })
            .unwrap_or(86400);
        let check_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO scheduled_insight_checks
               (company_id, dashboard_version_id, title, check_kind, spec, interval_sec)
               VALUES ($1, $2, $3, 'db_preview_workflow', $4, $5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(dashboard_id)
        .bind(&wf_title)
        .bind(SqlxJson(wf.clone()))
        .bind(interval)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("cxo_insights", e))?;
        installed_checks.push(json!({ "check_id": check_id, "title": wf_title }));
    }

    // Optional RuntimePolicyDelta bridge for eval/harness promotion path
    let delta_id: Option<Uuid> = if body
        .preview
        .get("promote_runtime_policy")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        Some(
            sqlx::query_scalar(
                r#"INSERT INTO runtime_policy_deltas
               (company_id, source, source_ref, title, rationale, delta, evidence, proposed_by)
               VALUES ($1, 'db_to_cxo', $2, $3, $4, $5, $6, $7)
               RETURNING id"#,
            )
            .bind(company_id)
            .bind(format!("dashboard:{dashboard_id}"))
            .bind(format!("DB-to-CXO: {title}"))
            .bind("Promoted from db-preview intelligence scan")
            .bind(SqlxJson(json!({ "executive_dashboard_id": dashboard_id })))
            .bind(SqlxJson(
                json!({ "preview_status": body.preview.get("status") }),
            ))
            .bind(body.promoted_by.as_deref().unwrap_or("operator"))
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("cxo_insights", e))?,
        )
    } else {
        None
    };

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "db_preview_promoted",
        "executive_dashboard_version",
        &dashboard_id.to_string(),
        json!({
            "version": version,
            "installed_checks": installed_checks.len(),
            "runtime_policy_delta": delta_id,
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
        "dashboard_id": dashboard_id,
        "version": version,
        "installed_checks": installed_checks,
        "runtime_policy_delta_id": delta_id,
        "next": "POST .../intelligence/dashboards/{id}/activate to go live"
    })))
}

/// Automation tick: run due insight checks and route anomalies to tasks + governance.
pub async fn insight_check_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct CheckRow {
        id: Uuid,
        company_id: Uuid,
        title: String,
        check_kind: String,
        spec: SqlxJson<Value>,
        interval_sec: i32,
        last_run_at: Option<chrono::DateTime<Utc>>,
        baseline_value: Option<SqlxJson<Value>>,
    }

    let checks = sqlx::query_as::<_, CheckRow>(
        r#"SELECT id, company_id, title, check_kind, spec, interval_sec, last_run_at, baseline_value
           FROM scheduled_insight_checks
           WHERE status = 'active'
           ORDER BY last_run_at NULLS FIRST
           LIMIT 20"#,
    )
    .fetch_all(pool)
    .await?;

    for c in checks {
        if let Some(last) = c.last_run_at {
            if last + chrono::Duration::seconds(c.interval_sec as i64) > Utc::now() {
                continue;
            }
        }

        let measured = evaluate_check(&c.check_kind, &c.spec.0);
        let anomaly = detect_anomaly(c.baseline_value.as_ref().map(|b| &b.0), &measured);

        sqlx::query(
            r#"UPDATE scheduled_insight_checks
               SET last_run_at = now(), last_value = $1, updated_at = now(),
                   anomaly_count = anomaly_count + $2
               WHERE id = $3"#,
        )
        .bind(SqlxJson(measured.clone()))
        .bind(if anomaly { 1_i32 } else { 0_i32 })
        .bind(c.id)
        .execute(pool)
        .await?;

        if anomaly {
            route_anomaly(pool, c.company_id, c.id, &c.title, &measured).await?;
        }
    }
    Ok(())
}

fn evaluate_check(kind: &str, spec: &Value) -> Value {
    let threshold = spec
        .get("threshold")
        .and_then(|v| v.as_f64())
        .or_else(|| {
            spec.get("on_anomaly")
                .and_then(|v| v.get("threshold"))
                .and_then(|v| v.as_f64())
        })
        .unwrap_or(0.0);
    let observed = spec
        .get("observed")
        .and_then(|v| v.as_f64())
        .unwrap_or(threshold);
    json!({ "kind": kind, "threshold": threshold, "observed": observed })
}

fn detect_anomaly(baseline: Option<&Value>, measured: &Value) -> bool {
    let observed = measured.get("observed").and_then(|v| v.as_f64());
    let threshold = measured.get("threshold").and_then(|v| v.as_f64());

    if let (Some(base_obs), Some(obs)) = (
        baseline.and_then(|b| b.get("observed").and_then(|v| v.as_f64())),
        observed,
    ) {
        // A meaningful drift, not `f64::EPSILON`: comparing to machine epsilon made
        // almost any nonzero float difference "anomalous", firing a high-severity
        // governance event and opening a task on nearly every tick. `.max(f64::EPSILON)`
        // only matters when the baseline itself is exactly zero, where any nonzero
        // move is inherently a real change, not noise.
        let drift_threshold = (base_obs.abs() * ANOMALY_DRIFT_FRACTION).max(f64::EPSILON);
        if (obs - base_obs).abs() > drift_threshold {
            return true;
        }
    }

    match (observed, threshold) {
        (Some(o), Some(t)) => o > t,
        _ => false,
    }
}

fn with_promoted_by(mut preview: Value, promoted_by: Option<&str>) -> Value {
    if let Some(by) = promoted_by.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(obj) = preview.as_object_mut() {
            obj.insert("promoted_by".into(), json!(by));
        } else {
            preview = json!({ "promoted_by": by, "payload": preview });
        }
    }
    preview
}

/// Transaction-bound draft insert so the dashboard row commits with the authority
/// revalidation that admitted it, rather than through a second pool connection.
async fn insert_dashboard_draft_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    version: &str,
    title: &str,
    spec: Value,
    source_preview: Value,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO executive_dashboard_versions
           (company_id, version, title, spec, source_preview, status)
           VALUES ($1, $2, $3, $4, $5, 'draft')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(version)
    .bind(title)
    .bind(SqlxJson(spec))
    .bind(SqlxJson(source_preview))
    .fetch_one(&mut **tx)
    .await
}

async fn route_anomaly(
    pool: &PgPool,
    company_id: Uuid,
    check_id: Uuid,
    title: &str,
    measured: &Value,
) -> Result<(), sqlx::Error> {
    let task_title = format!("Anomaly: {title}");
    let spec = format!(
        "Scheduled insight check `{check_id}` detected an anomaly.\n\nMeasured: {measured}"
    );

    let mut tx = pool.begin().await?;
    let display_num: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(display_number), 0) + 1 FROM tasks WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;

    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks (company_id, title, specification, state, priority, display_number)
           VALUES ($1, $2, $3, 'open', 2, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&task_title)
    .bind(&spec)
    .bind(display_num)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'cxo_insight_worker', 'insight_anomaly_detected', 'scheduled_insight_check', $2, $3, 'high')"#,
    )
    .bind(company_id)
    .bind(check_id.to_string())
    .bind(SqlxJson(json!({
        "task_id": task_id,
        "title": title,
        "measured": measured
    })))
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(observed: f64, threshold: f64) -> Value {
        json!({ "observed": observed, "threshold": threshold })
    }

    fn baseline(observed: f64) -> Value {
        json!({ "observed": observed })
    }

    #[test]
    fn detect_anomaly_ignores_negligible_float_noise_from_baseline() {
        // Regression: comparing to `f64::EPSILON` made almost any nonzero float
        // difference "anomalous". A rounding-level difference like this one must
        // not fire, and observed stays well under its own threshold too.
        let base = baseline(100.0);
        let noisy = measured(100.0 + 1e-9, 1_000.0);
        assert!(
            !detect_anomaly(Some(&base), &noisy),
            "a difference this small must read as noise, not a business-meaningful drift"
        );
    }

    #[test]
    fn detect_anomaly_fires_on_a_material_drift_from_baseline() {
        // 10% above baseline clears the 5% material-drift bar.
        let base = baseline(100.0);
        let drifted = measured(110.0, 1_000.0);
        assert!(
            detect_anomaly(Some(&base), &drifted),
            "a 10% move off baseline must be flagged as an anomaly"
        );
    }

    #[test]
    fn detect_anomaly_does_not_fire_below_the_material_drift_fraction() {
        // 2% above baseline stays under the 5% bar and below its own threshold.
        let base = baseline(100.0);
        let close = measured(102.0, 1_000.0);
        assert!(
            !detect_anomaly(Some(&base), &close),
            "a 2% move off baseline is within normal variation, not an anomaly"
        );
    }

    #[test]
    fn detect_anomaly_still_fires_when_observed_breaches_its_own_threshold() {
        // No baseline at all, but observed clears the check's configured threshold.
        let breach = measured(1_500.0, 1_000.0);
        assert!(
            detect_anomaly(None, &breach),
            "breaching the check's own configured threshold must still be an anomaly"
        );
    }

    #[test]
    fn detect_anomaly_handles_a_zero_baseline_as_any_nonzero_move_being_material() {
        let base = baseline(0.0);
        let moved = measured(1.0, 1_000.0);
        assert!(
            detect_anomaly(Some(&base), &moved),
            "any nonzero move off an exact-zero baseline is inherently a real change"
        );
    }
}
