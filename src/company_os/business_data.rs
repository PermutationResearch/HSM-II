//! Company Intelligence Data Layer v1.
//!
//! This is the canonical landing zone for business data that Company OS can
//! reason over: connector sync receipts, normalized business entities,
//! operator-owned definitions, quality checks, and analytics signals.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{bad_request, db_err, no_db, verify_company};

const SOURCE_KINDS: &[&str] = &[
    "crm",
    "erp",
    "finance",
    "orders",
    "inventory",
    "support",
    "warehouse",
    "manual",
];
const SOURCE_STATUSES: &[&str] = &["configured", "healthy", "degraded", "paused", "error"];
const SYNC_MODES: &[&str] = &[
    "manual",
    "scheduled",
    "webhook",
    "external_adapter",
    "connector",
];
const SYNC_STATUSES: &[&str] = &["queued", "running", "succeeded", "partial", "failed"];
/// Entity lists the Console CRM shows people as account activity.
const CRM_ACTIVITY_ENTITY_KINDS: &[&str] = &["orders", "invoices", "tickets"];

const ENTITY_KINDS: &[&str] = &[
    "customers",
    "products",
    "suppliers",
    "orders",
    "tickets",
    "invoices",
];
const ANALYTICS_ENGINES: &[&str] = &["postgres", "duckdb", "clickhouse", "warehouse"];

#[derive(Debug, Deserialize)]
struct UpsertSourceBody {
    source_kind: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    connector_id: Option<Uuid>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    sync_mode: Option<String>,
    #[serde(default)]
    config_summary: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct SyncRunBody {
    #[serde(default)]
    source_id: Option<Uuid>,
    #[serde(default)]
    source_snapshot_id: Option<Uuid>,
    #[serde(default)]
    source_kind: Option<String>,
    #[serde(default)]
    source_name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    entity_counts: Option<Value>,
    #[serde(default)]
    sample_payload: Option<Value>,
    #[serde(default)]
    records: Option<Value>,
    #[serde(default)]
    #[serde(rename = "actor")]
    _actor: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DefinitionBody {
    term_key: String,
    title: String,
    definition: String,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    tags: Option<Value>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnalyticsStoreBody {
    engine: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    connection_ref: Option<String>,
    #[serde(default)]
    config: Option<Value>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/intelligence/business-data",
            get(get_business_data_summary),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/sources",
            post(upsert_business_source),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/sync-runs",
            post(record_sync_run),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/definitions",
            post(upsert_business_definition),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/quality/run",
            post(run_quality_checks),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/analytics/run",
            post(run_analytics_signals),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/analytics-store",
            post(upsert_analytics_store),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/business-data/entities/:entity_kind",
            get(list_entities),
        )
}

async fn get_business_data_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    // Same-tenant read gate as the sibling `list_entities`: this surfaces sources,
    // config_summary, sync errors/actors and analytics connection_ref, so it needs a
    // verified company read principal, not just proof the company exists.
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("business_data.summary_begin", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let summary = fetch_business_data_summary_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("business_data.summary", e))?;
    tx.commit()
        .await
        .map_err(|error| db_err("business_data.summary_commit", error))?;
    Ok(Json(summary))
}

async fn upsert_business_source(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<UpsertSourceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let source_kind = normalize_allowed(&body.source_kind, SOURCE_KINDS, "source_kind")?;
    let status = normalize_allowed_default(
        body.status.as_deref(),
        SOURCE_STATUSES,
        "configured",
        "status",
    )?;
    let sync_mode =
        normalize_allowed_default(body.sync_mode.as_deref(), SYNC_MODES, "manual", "sync_mode")?;
    let name = non_empty(body.name.as_deref()).unwrap_or_else(|| source_kind.to_string());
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
    if let Some(connector_id) = body.connector_id {
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_connectors WHERE id = $1 AND company_id = $2)",
        )
        .bind(connector_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("business_data.upsert_source.verify_connector", e))?;
        if !owned {
            return Err(bad_request("connector_id does not belong to this company"));
        }
    }
    let source = upsert_source_row_tx(
        &mut tx,
        company_id,
        body.connector_id,
        &source_kind,
        &name,
        &status,
        &sync_mode,
        body.config_summary.unwrap_or_else(|| json!({})),
    )
    .await
    .map_err(|e| db_err("business_data.upsert_source", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "business_source_upserted",
        "business_source",
        source["id"].as_str().unwrap_or("unknown"),
        json!({
            "source_kind": source["source_kind"],
            "status": source["status"],
            "sync_mode": source["sync_mode"],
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
    Ok(Json(json!({ "source": source })))
}

async fn record_sync_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(company_id): Path<Uuid>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SyncRunBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let source_kind = normalize_allowed_default(
        body.source_kind.as_deref(),
        SOURCE_KINDS,
        "manual",
        "source_kind",
    )?;
    let status =
        normalize_allowed_default(body.status.as_deref(), SYNC_STATUSES, "succeeded", "status")?;
    let sample_payload = body.sample_payload.unwrap_or_else(|| json!({}));
    let records = body.records.unwrap_or_else(|| json!({}));

    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("business_data.record_sync.begin", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let source_id = match body.source_id {
        Some(source_id) => {
            // The caller can name any UUID here; without this check a source from
            // another tenant would bind this sync run's ingested rows to it (and a
            // later delete of that foreign source would cascade into this tenant).
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM company_business_sources WHERE company_id=$1 AND id=$2)",
            )
            .bind(company_id)
            .bind(source_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("business_data.record_sync.source", e))?;
            if !exists {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "business source not found" })),
                ));
            }
            Some(source_id)
        }
        None => {
            let name =
                non_empty(body.source_name.as_deref()).unwrap_or_else(|| source_kind.to_string());
            Some(
                upsert_source_tx(
                    &mut tx,
                    company_id,
                    None,
                    &source_kind,
                    &name,
                    if status == "failed" {
                        "error"
                    } else {
                        "healthy"
                    },
                    "connector",
                    json!({ "created_from": "sync_run" }),
                )
                .await?,
            )
        }
    };
    let source_snapshot_id = match body.source_snapshot_id {
        Some(snapshot_id) => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM company_business_source_snapshots WHERE company_id=$1 AND id=$2 AND source_id=$3)",
            )
            .bind(company_id)
            .bind(snapshot_id)
            .bind(source_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| db_err("business_data.record_sync.snapshot", e))?;
            if !exists {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "source snapshot not found for this business source" })),
                ));
            }
            Some(snapshot_id)
        }
        None => None,
    };

    let ingested_counts = ingest_records(&mut tx, company_id, source_id, &records).await?;
    let entity_counts = merge_counts(
        body.entity_counts.unwrap_or_else(|| json!({})),
        ingested_counts.clone(),
    );
    let sync_run = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        WITH inserted AS (
            INSERT INTO company_data_sync_runs
                (company_id, source_id, source_snapshot_id, source_kind, status, entity_counts, sample_payload, actor, error, started_at, finished_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,now(), CASE WHEN $5 IN ('succeeded','partial','failed') THEN now() ELSE NULL END)
            RETURNING *
        )
        SELECT to_jsonb(inserted) FROM inserted
        "#,
    )
    .bind(company_id)
    .bind(source_id)
    .bind(source_snapshot_id)
    .bind(&source_kind)
    .bind(&status)
    .bind(SqlxJson(entity_counts.clone()))
    .bind(SqlxJson(sample_payload))
    .bind(&actor)
    .bind(non_empty(body.error.as_deref()))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("business_data.record_sync.insert", e))?
    .0;

    if let Some(source_id) = source_id {
        sqlx::query(
            r#"
            UPDATE company_business_sources
            SET status = CASE
                    WHEN $3 = 'failed' THEN 'error'
                    WHEN $3 = 'succeeded' THEN 'healthy'
                    WHEN $3 = 'partial' THEN 'degraded'
                    ELSE status
                END,
                last_sync_at = now(),
                updated_at = now()
            WHERE company_id = $1 AND id = $2
            "#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(&status)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("business_data.record_sync.source_touch", e))?;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "business_data_sync_completed",
        "business_data_sync_run",
        sync_run["id"].as_str().unwrap_or("unknown"),
        json!({
            "source_kind": source_kind,
            "status": status,
            "source_snapshot_id": source_snapshot_id,
            "entity_counts": entity_counts,
        }),
        &governance,
    )
    .await?;

    tx.commit()
        .await
        .map_err(|e| db_err("business_data.record_sync.commit", e))?;

    // Canonical data just changed: refresh quality checks and analytics
    // signals in the same request so the intelligence lanes never depend on an
    // operator clicking "run". Fail-soft — a refresh error is reported in the
    // response but never fails the sync that already committed.
    let auto_refresh = if matches!(status.as_str(), "succeeded" | "partial") {
        let quality = match compute_quality_checks(pool, company_id).await {
            Ok(checks) => json!({ "status": "ok", "checks": checks.len() }),
            Err(e) => {
                tracing::warn!(
                    target: "hsm_business_data",
                    %company_id,
                    error = %e,
                    "post-sync quality refresh failed"
                );
                json!({ "status": "failed", "error": e.to_string() })
            }
        };
        let analytics = match compute_analytics_signals(pool, company_id).await {
            Ok(signals) => json!({ "status": "ok", "signals": signals.len() }),
            Err(e) => {
                tracing::warn!(
                    target: "hsm_business_data",
                    %company_id,
                    error = %e,
                    "post-sync analytics refresh failed"
                );
                json!({ "status": "failed", "error": e.to_string() })
            }
        };
        json!({ "quality": quality, "analytics": analytics })
    } else {
        json!({ "skipped": format!("sync status {status}") })
    };

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "sync_run": sync_run,
            "ingested_counts": ingested_counts,
            "entity_counts": entity_counts,
            "auto_refresh": auto_refresh
        })),
    ))
}

async fn upsert_business_definition(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DefinitionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let term_key = slug_key(&body.term_key);
    if term_key.is_empty() {
        return Err(bad_request("term_key is required"));
    }
    let title = required_trimmed(&body.title, "title")?;
    let definition_text = required_trimmed(&body.definition, "definition")?;
    let status = normalize_allowed_default(
        body.status.as_deref(),
        &["draft", "active", "needs_review", "archived"],
        "active",
        "status",
    )?;
    let source = non_empty(body.source.as_deref()).unwrap_or_else(|| "operator".to_string());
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
    let definition = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        WITH upserted AS (
            INSERT INTO company_business_definitions
                (company_id, term_key, title, definition, owner, source, tags, status)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
            ON CONFLICT (company_id, term_key) DO UPDATE SET
                title = EXCLUDED.title,
                definition = EXCLUDED.definition,
                owner = EXCLUDED.owner,
                source = EXCLUDED.source,
                tags = EXCLUDED.tags,
                status = EXCLUDED.status,
                updated_at = now()
            RETURNING *
        )
        SELECT to_jsonb(upserted) FROM upserted
        "#,
    )
    .bind(company_id)
    .bind(term_key)
    .bind(title)
    .bind(definition_text)
    .bind(non_empty(body.owner.as_deref()))
    .bind(source)
    .bind(SqlxJson(body.tags.unwrap_or_else(|| json!([]))))
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("business_data.definition", e))?
    .0;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "business_definition_upserted",
        "business_definition",
        definition["id"].as_str().unwrap_or("unknown"),
        json!({
            "term_key": definition["term_key"],
            "status": definition["status"],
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
    Ok(Json(json!({ "definition": definition })))
}

/// Gathering half of `compute_quality_checks`: reads only, persists nothing, so a handler-owned route
/// can run it BEFORE opening its transaction and then persist on that transaction.
async fn gather_quality_checks(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<QualityCheck>, sqlx::Error> {
    let metrics = load_quality_metrics(pool, company_id).await?;
    let checks = vec![
        quality_check(
            "customers",
            "customer_email_coverage",
            "Customer records have usable email coverage",
            if metrics.customers == 0
                || metrics.customers_missing_email * 100 <= metrics.customers * 15
            {
                "pass"
            } else {
                "warn"
            },
            "medium",
            json!({
                "total": metrics.customers,
                "missing_email": metrics.customers_missing_email,
                "why_it_matters": "CRM-backed outreach, support matching, and revenue analysis depend on clean customer identity."
            }),
        ),
        quality_check(
            "products",
            "inventory_integrity",
            "Product inventory is non-negative and present",
            if metrics.products == 0 || metrics.products_inventory_missing_or_negative == 0 {
                "pass"
            } else {
                "fail"
            },
            "high",
            json!({
                "total": metrics.products,
                "missing_or_negative_inventory": metrics.products_inventory_missing_or_negative,
                "why_it_matters": "Forecasts and fulfillment recommendations need a trustworthy inventory baseline."
            }),
        ),
        quality_check(
            "tickets",
            "open_high_priority_support_load",
            "High-priority support load stays visible",
            if metrics.open_high_priority_tickets > 10 {
                "warn"
            } else {
                "pass"
            },
            "medium",
            json!({
                "open_high_priority_tickets": metrics.open_high_priority_tickets,
                "why_it_matters": "Support spikes should become tasks, approvals, or escalation scenarios."
            }),
        ),
        quality_check(
            "invoices",
            "unpaid_invoice_visibility",
            "Unpaid invoices are visible to finance workflows",
            if metrics.unpaid_invoices > 25 {
                "warn"
            } else {
                "pass"
            },
            "medium",
            json!({
                "unpaid_invoices": metrics.unpaid_invoices,
                "why_it_matters": "Finance scenarios need receivables exposed as canonical company data."
            }),
        ),
    ];
    Ok(checks)
}

/// Compute and persist the deterministic quality checks. Shared by the manual
/// `/quality/run` endpoint and the post-sync auto-refresh in `record_sync_run`.
async fn compute_quality_checks(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<QualityCheck>, sqlx::Error> {
    let checks = gather_quality_checks(pool, company_id).await?;
    // Pool callers keep the original behaviour: gather, then persist in their own
    // transaction. Handler-owned routes call gather_quality_checks then persist_compute_quality_checks_tx instead.
    let mut tx = pool.begin().await?;
    persist_compute_quality_checks_tx(&mut tx, company_id, &checks).await?;
    tx.commit().await?;
    Ok(checks)
}

/// Persist step for `compute_quality_checks`, bound to the caller's transaction so these rows commit
/// with the authority revalidation that admitted the request. The gathering above stays
/// on the pool and runs before the transaction opens.
async fn persist_compute_quality_checks_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    checks: &[QualityCheck],
) -> Result<(), sqlx::Error> {
    for check in checks {
        upsert_quality_check_tx(&mut *tx, company_id, check).await?;
    }
    Ok(())
}

async fn run_quality_checks(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let checks = gather_quality_checks(pool, company_id)
        .await
        .map_err(|e| db_err("business_data.quality.run", e))?;
    let summary = fetch_business_data_summary(pool, company_id)
        .await
        .map_err(|e| db_err("business_data.quality.summary", e))?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("business_data.quality.run", e))?;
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
    persist_compute_quality_checks_tx(&mut tx, company_id, &checks)
        .await
        .map_err(|e| db_err("business_data.quality.run", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "business_quality_checks_run",
        "business_quality",
        &company_id.to_string(),
        json!({ "check_count": checks.len() }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("business_data.quality.run", e))?;
    Ok(Json(json!({ "checks": checks, "summary": summary })))
}

/// Gathering half of `compute_analytics_signals`: reads only, persists nothing, so a handler-owned route
/// can run it BEFORE opening its transaction and then persist on that transaction.
async fn gather_analytics_signals(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<AnalyticsSignal>, sqlx::Error> {
    let metrics = load_quality_metrics(pool, company_id).await?;
    let signals = vec![
        analytics_signal(
            "anomaly",
            "tickets",
            "high_priority_support_load",
            metrics.open_high_priority_tickets as f64,
            if metrics.open_high_priority_tickets > 0 {
                0.72
            } else {
                0.5
            },
            json!({
                "method": "threshold_over_canonical_support_tickets",
                "open_high_priority_tickets": metrics.open_high_priority_tickets,
                "threshold": 10
            }),
        ),
        analytics_signal(
            "optimization",
            "products",
            "inventory_attention_candidates",
            metrics.products_inventory_missing_or_negative as f64,
            0.7,
            json!({
                "method": "inventory_integrity_scan",
                "candidate_count": metrics.products_inventory_missing_or_negative,
                "recommendation": "Create replenishment or data-cleanup beads for products with missing or negative stock."
            }),
        ),
    ];
    Ok(signals)
}

/// Compute and persist the analytics signals. Shared by the manual
/// `/analytics/run` endpoint and the post-sync auto-refresh in `record_sync_run`.
async fn compute_analytics_signals(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<AnalyticsSignal>, sqlx::Error> {
    let signals = gather_analytics_signals(pool, company_id).await?;
    // Pool callers keep the original behaviour: gather, then persist in their own
    // transaction. Handler-owned routes call gather_analytics_signals then persist_compute_analytics_signals_tx instead.
    let mut tx = pool.begin().await?;
    persist_compute_analytics_signals_tx(&mut tx, company_id, &signals).await?;
    tx.commit().await?;
    Ok(signals)
}

/// Persist step for `compute_analytics_signals`, bound to the caller's transaction so these rows commit
/// with the authority revalidation that admitted the request. The gathering above stays
/// on the pool and runs before the transaction opens.
async fn persist_compute_analytics_signals_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    signals: &[AnalyticsSignal],
) -> Result<(), sqlx::Error> {
    for signal in signals {
        insert_analytics_signal_tx(&mut *tx, company_id, signal).await?;
    }
    Ok(())
}

async fn run_analytics_signals(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let signals = gather_analytics_signals(pool, company_id)
        .await
        .map_err(|e| db_err("business_data.analytics.run", e))?;
    let summary = fetch_business_data_summary(pool, company_id)
        .await
        .map_err(|e| db_err("business_data.analytics.summary", e))?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("business_data.analytics.run", e))?;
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
    persist_compute_analytics_signals_tx(&mut tx, company_id, &signals)
        .await
        .map_err(|e| db_err("business_data.analytics.run", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "business_analytics_signals_run",
        "business_analytics",
        &company_id.to_string(),
        json!({ "signal_count": signals.len() }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("business_data.analytics.run", e))?;
    Ok(Json(json!({ "signals": signals, "summary": summary })))
}

async fn upsert_analytics_store(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AnalyticsStoreBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let engine = normalize_allowed(&body.engine, ANALYTICS_ENGINES, "engine")?;
    let status = normalize_allowed_default(
        body.status.as_deref(),
        &["planned", "configured", "healthy", "degraded", "disabled"],
        if engine == "postgres" {
            "healthy"
        } else {
            "planned"
        },
        "status",
    )?;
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
    let store = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        WITH upserted AS (
            INSERT INTO company_analytics_store_configs
                (company_id, engine, status, connection_ref, config)
            VALUES ($1,$2,$3,$4,$5)
            ON CONFLICT (company_id, engine) DO UPDATE SET
                status = EXCLUDED.status,
                connection_ref = EXCLUDED.connection_ref,
                config = EXCLUDED.config,
                updated_at = now()
            RETURNING *
        )
        SELECT to_jsonb(upserted) FROM upserted
        "#,
    )
    .bind(company_id)
    .bind(engine)
    .bind(status)
    .bind(non_empty(body.connection_ref.as_deref()))
    .bind(SqlxJson(body.config.unwrap_or_else(|| json!({}))))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("business_data.analytics_store", e))?
    .0;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "analytics_store_upserted",
        "analytics_store_config",
        store["id"].as_str().unwrap_or("unknown"),
        json!({
            "engine": store["engine"],
            "status": store["status"],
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
    Ok(Json(json!({ "analytics_store": store })))
}

async fn list_entities(
    State(st): State<ConsoleState>,
    Path((company_id, entity_kind)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let entity_kind = normalize_allowed(&entity_kind, ENTITY_KINDS, "entity_kind")?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("business_data.entities_begin", error))?;
    if CRM_ACTIVITY_ENTITY_KINDS.contains(&entity_kind.as_str()) {
        super::http_ops::require_company_crm_read_principal_tx(&mut tx, company_id, &headers)
            .await?;
    } else {
        super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    }
    super::enterprise_context::ensure_entity_read_permitted_tx(&mut tx, company_id, &entity_kind)
        .await?;
    let sql = match entity_kind.as_str() {
        "customers" => {
            // Ingest and intake write the canonical external identity to `external_ref`
            // (see `resolve_canonical_customer`), not the legacy `external_id` column, so
            // this aliases it back to `external_id` for a listing shape consistent with
            // the other entity kinds below.
            "SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb) FROM (SELECT id, external_ref AS external_id, name, email, segment, status, lifetime_value, updated_at FROM company_customers WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 100) x"
        }
        "products" => {
            "SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb) FROM (SELECT id, external_id, sku, name, category, status, unit_price, inventory_on_hand, updated_at FROM company_products WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 100) x"
        }
        "suppliers" => {
            "SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb) FROM (SELECT id, external_id, name, status, risk_score, updated_at FROM company_suppliers WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 100) x"
        }
        "orders" => {
            "SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb) FROM (SELECT id, external_id, customer_external_id, status, total_amount, currency, updated_at FROM company_orders WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 100) x"
        }
        "tickets" => {
            "SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb) FROM (SELECT id, external_id, customer_external_id, subject, status, priority, sentiment, updated_at FROM company_tickets WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 100) x"
        }
        "invoices" => {
            "SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb) FROM (SELECT id, external_id, customer_external_id, status, total_amount, currency, updated_at FROM company_invoices WHERE company_id = $1 ORDER BY updated_at DESC LIMIT 100) x"
        }
        _ => unreachable!(),
    };
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(sql)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("business_data.entities", e))?
        .0;
    tx.commit()
        .await
        .map_err(|error| db_err("business_data.entities_commit", error))?;
    Ok(Json(json!({ "entity_kind": entity_kind, "rows": rows })))
}

pub async fn scenario_data_snapshot(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let counts = load_entity_counts_tx(tx, company_id).await?;
    let latest_sync = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.created_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, source_kind, status, entity_counts, finished_at, created_at
            FROM company_data_sync_runs
            WHERE company_id = $1
            ORDER BY created_at DESC
            LIMIT 5
        ) x
        "#,
        company_id,
    )
    .await?;
    let quality = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT entity_kind, check_key, title, severity, status, result, last_run_at, updated_at
            FROM company_data_quality_checks
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 8
        ) x
        "#,
        company_id,
    )
    .await?;
    let analytics = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.created_at DESC), '[]'::jsonb)
        FROM (
            SELECT signal_kind, entity_kind, metric_key, value, confidence, payload, created_at
            FROM company_analytics_signals
            WHERE company_id = $1
            ORDER BY created_at DESC
            LIMIT 8
        ) x
        "#,
        company_id,
    )
    .await?;
    Ok(json!({
        "kind": "canonical_business_data_summary",
        "source": "company_intelligence_data_layer",
        "entities": counts,
        "latest_sync_runs": latest_sync,
        "quality_checks": quality,
        "analytics_signals": analytics
    }))
}

async fn fetch_business_data_summary(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let counts = load_entity_counts_pool(pool, company_id).await?;
    let sources = query_json_pool(
        pool,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, source_kind, name, status, sync_mode, last_sync_at, config_summary, updated_at
            FROM company_business_sources
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    let sync_runs = query_json_pool(
        pool,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.created_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, source_id, source_kind, status, entity_counts, actor, error, started_at, finished_at, created_at
            FROM company_data_sync_runs
            WHERE company_id = $1
            ORDER BY created_at DESC
            LIMIT 25
        ) x
        "#,
        company_id,
    )
    .await?;
    let definitions = query_json_pool(
        pool,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, term_key, title, definition, owner, source, tags, status, updated_at
            FROM company_business_definitions
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    let quality_checks = query_json_pool(
        pool,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, entity_kind, check_key, title, severity, status, result, last_run_at, updated_at
            FROM company_data_quality_checks
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    let analytics_stores = query_json_pool(
        pool,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, engine, status, connection_ref, config, updated_at
            FROM company_analytics_store_configs
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 12
        ) x
        "#,
        company_id,
    )
    .await?;
    let analytics_signals = query_json_pool(
        pool,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.created_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, signal_kind, entity_kind, metric_key, value, confidence, payload, created_at
            FROM company_analytics_signals
            WHERE company_id = $1
              AND metric_key <> 'next_30d_revenue'
            ORDER BY created_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    Ok(json!({
        "status": "ready",
        "scope": "company_intelligence_data_layer_v1",
        "sync_surfaces": ["crm", "erp", "finance", "orders", "inventory", "support"],
        "canonical_entities": counts,
        "sources": sources,
        "sync_runs": sync_runs,
        "definitions": definitions,
        "quality_checks": quality_checks,
        "analytics_store": {
            "operational_store": "postgres",
            "configured_lanes": analytics_stores,
            "recommended_lanes": [
                {
                    "engine": "duckdb",
                    "use": "local analytical marts, scenario notebooks, reproducible eval snapshots"
                },
                {
                    "engine": "clickhouse",
                    "use": "high-volume events, product telemetry, support/order time-series"
                }
            ]
        },
        "analytics_signals": analytics_signals,
        "unavailable_analytics_signals": [{
            "metric_key": "next_30d_revenue",
            "status": "unavailable",
            "reason": "No forecasting model is configured; no revenue forecast was computed."
        }]
    }))
}

/// Same shape as `fetch_business_data_summary`, bound to a caller-owned transaction so the GET
/// handler can run it inside the same read-only, tenant-scoped, principal-checked transaction
/// that admitted the request, instead of falling back to the unauthenticated pool.
async fn fetch_business_data_summary_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let counts = load_entity_counts_tx(tx, company_id).await?;
    let sources = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, source_kind, name, status, sync_mode, last_sync_at, config_summary, updated_at
            FROM company_business_sources
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    let sync_runs = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.created_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, source_id, source_kind, status, entity_counts, actor, error, started_at, finished_at, created_at
            FROM company_data_sync_runs
            WHERE company_id = $1
            ORDER BY created_at DESC
            LIMIT 25
        ) x
        "#,
        company_id,
    )
    .await?;
    let definitions = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, term_key, title, definition, owner, source, tags, status, updated_at
            FROM company_business_definitions
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    let quality_checks = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, entity_kind, check_key, title, severity, status, result, last_run_at, updated_at
            FROM company_data_quality_checks
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    let analytics_stores = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.updated_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, engine, status, connection_ref, config, updated_at
            FROM company_analytics_store_configs
            WHERE company_id = $1
            ORDER BY updated_at DESC
            LIMIT 12
        ) x
        "#,
        company_id,
    )
    .await?;
    let analytics_signals = query_json_tx(
        tx,
        r#"
        SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.created_at DESC), '[]'::jsonb)
        FROM (
            SELECT id, signal_kind, entity_kind, metric_key, value, confidence, payload, created_at
            FROM company_analytics_signals
            WHERE company_id = $1
              AND metric_key <> 'next_30d_revenue'
            ORDER BY created_at DESC
            LIMIT 50
        ) x
        "#,
        company_id,
    )
    .await?;
    Ok(json!({
        "status": "ready",
        "scope": "company_intelligence_data_layer_v1",
        "sync_surfaces": ["crm", "erp", "finance", "orders", "inventory", "support"],
        "canonical_entities": counts,
        "sources": sources,
        "sync_runs": sync_runs,
        "definitions": definitions,
        "quality_checks": quality_checks,
        "analytics_store": {
            "operational_store": "postgres",
            "configured_lanes": analytics_stores,
            "recommended_lanes": [
                {
                    "engine": "duckdb",
                    "use": "local analytical marts, scenario notebooks, reproducible eval snapshots"
                },
                {
                    "engine": "clickhouse",
                    "use": "high-volume events, product telemetry, support/order time-series"
                }
            ]
        },
        "analytics_signals": analytics_signals,
        "unavailable_analytics_signals": [{
            "metric_key": "next_30d_revenue",
            "status": "unavailable",
            "reason": "No forecasting model is configured; no revenue forecast was computed."
        }]
    }))
}

/// Row-returning upsert bound to the caller's transaction, so the source row commits with the
/// authority revalidation that admitted it. Distinct from `upsert_source_tx`, which returns
/// only the id.
async fn upsert_source_row_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    connector_id: Option<Uuid>,
    source_kind: &str,
    name: &str,
    status: &str,
    sync_mode: &str,
    config_summary: Value,
) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"
        WITH upserted AS (
            INSERT INTO company_business_sources
                (company_id, connector_id, source_kind, name, status, sync_mode, config_summary)
            VALUES ($1,$2,$3,$4,$5,$6,$7)
            ON CONFLICT (company_id, source_kind, name) DO UPDATE SET
                connector_id = COALESCE(EXCLUDED.connector_id, company_business_sources.connector_id),
                status = EXCLUDED.status,
                sync_mode = EXCLUDED.sync_mode,
                config_summary = EXCLUDED.config_summary,
                updated_at = now()
            RETURNING *
        )
        SELECT to_jsonb(upserted) FROM upserted
        "#,
    )
    .bind(company_id)
    .bind(connector_id)
    .bind(source_kind)
    .bind(name)
    .bind(status)
    .bind(sync_mode)
    .bind(SqlxJson(config_summary))
    .fetch_one(&mut **tx)
    .await
    .map(|v| v.0)
}

async fn upsert_source_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    connector_id: Option<Uuid>,
    source_kind: &str,
    name: &str,
    status: &str,
    sync_mode: &str,
    config_summary: Value,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    // The only caller is the sourceless branch of `record_sync_run`, auto-creating (or
    // touching) the default source for a sync that named no source_id. On conflict this
    // must not overwrite `sync_mode`/`config_summary`: a name/kind collision with a
    // source an operator already configured (via `upsert_business_source`) would
    // otherwise silently rewrite their sync_mode to "connector" and discard their
    // config_summary on every such sync. `status` still tracks the latest sync outcome.
    sqlx::query_scalar::<_, Uuid>(
        r#"
        INSERT INTO company_business_sources
            (company_id, connector_id, source_kind, name, status, sync_mode, config_summary)
        VALUES ($1,$2,$3,$4,$5,$6,$7)
        ON CONFLICT (company_id, source_kind, name) DO UPDATE SET
            connector_id = COALESCE(EXCLUDED.connector_id, company_business_sources.connector_id),
            status = EXCLUDED.status,
            updated_at = now()
        RETURNING id
        "#,
    )
    .bind(company_id)
    .bind(connector_id)
    .bind(source_kind)
    .bind(name)
    .bind(status)
    .bind(sync_mode)
    .bind(SqlxJson(config_summary))
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("business_data.upsert_source_tx", e))
}

async fn ingest_records(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: &Value,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let mut counts = serde_json::Map::new();
    counts.insert(
        "customers".to_string(),
        json!(
            ingest_customers(tx, company_id, source_id, array_field(records, "customers")).await?
        ),
    );
    counts.insert(
        "products".to_string(),
        json!(ingest_products(tx, company_id, source_id, array_field(records, "products")).await?),
    );
    counts.insert(
        "suppliers".to_string(),
        json!(
            ingest_suppliers(tx, company_id, source_id, array_field(records, "suppliers")).await?
        ),
    );
    counts.insert(
        "orders".to_string(),
        json!(ingest_orders(tx, company_id, source_id, array_field(records, "orders")).await?),
    );
    counts.insert(
        "tickets".to_string(),
        json!(ingest_tickets(tx, company_id, source_id, array_field(records, "tickets")).await?),
    );
    counts.insert(
        "invoices".to_string(),
        json!(ingest_invoices(tx, company_id, source_id, array_field(records, "invoices")).await?),
    );
    Ok(Value::Object(counts))
}

/// Resolves the canonical customer a connector record belongs to, creating one the
/// first time a source identity is seen.
///
/// Resolution order is deliberate.  An existing mirror row wins outright, because it
/// already records which canonical entity this source id was bound to; only when no
/// mirror row exists does the external id fall back to the canonical key.  Connector
/// values never clobber governed ones - they only fill fields the canonical row left
/// empty - so ingest cannot quietly rewrite a profile a human curated, and the raw
/// source status stays on the mirror where it is not bound to the governed vocabulary.
async fn resolve_canonical_customer(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    external_id: Option<&str>,
    name: &str,
    email: Option<&str>,
    segment: Option<&str>,
    lifetime_value: Option<f64>,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    if let (Some(source_id), Some(external_id)) = (source_id, external_id) {
        let bound: Option<Uuid> = sqlx::query_scalar(
            "SELECT customer_id FROM company_customer_source_records
             WHERE company_id=$1 AND source_id=$2 AND external_id=$3",
        )
        .bind(company_id)
        .bind(source_id)
        .bind(external_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.resolve_customer.bound", e))?;
        if let Some(customer_id) = bound {
            return Ok(customer_id);
        }
    }

    if let Some(external_id) = external_id {
        return sqlx::query_scalar(
            r#"
            INSERT INTO company_customers
                (company_id, external_ref, name, email, segment, lifetime_value)
            VALUES ($1,$2,$3,$4,$5,$6)
            ON CONFLICT (company_id, external_ref) WHERE external_ref IS NOT NULL DO UPDATE SET
                email = COALESCE(company_customers.email, EXCLUDED.email),
                segment = COALESCE(company_customers.segment, EXCLUDED.segment),
                lifetime_value = COALESCE(company_customers.lifetime_value, EXCLUDED.lifetime_value),
                updated_at = now()
            RETURNING id
            "#,
        )
        .bind(company_id)
        .bind(external_id)
        .bind(name)
        .bind(email)
        .bind(segment)
        .bind(lifetime_value)
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.resolve_customer.canonical", e));
    }

    // No external identity of any kind, so this record cannot be matched against an
    // existing customer.  It becomes a canonical row with no mirror behind it.
    sqlx::query_scalar(
        r#"
        INSERT INTO company_customers
            (company_id, name, email, segment, lifetime_value)
        VALUES ($1,$2,$3,$4,$5)
        RETURNING id
        "#,
    )
    .bind(company_id)
    .bind(name)
    .bind(email)
    .bind(segment)
    .bind(lifetime_value)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("business_data.resolve_customer.anonymous", e))
}

async fn ingest_customers(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: Vec<Value>,
) -> Result<usize, (StatusCode, Json<Value>)> {
    for record in &records {
        let name = text_field(record, &["name", "customer_name", "company"])
            .unwrap_or_else(|| "Unknown customer".to_string());
        let external_id = text_field(record, &["external_id", "id", "customer_id"]);
        let email = text_field(record, &["email", "customer_email"]);
        let segment = text_field(record, &["segment", "tier"]);
        let status = text_field(record, &["status", "state"]);
        let lifetime_value = number_field(record, &["lifetime_value", "ltv", "revenue"]);

        // Canonical entity first: the mirror carries a foreign key to it, so one real
        // customer stays one canonical row however many sources report it.
        let customer_id = resolve_canonical_customer(
            tx,
            company_id,
            source_id,
            external_id.as_deref(),
            &name,
            email.as_deref(),
            segment.as_deref(),
            lifetime_value,
        )
        .await?;

        let (Some(source_id), Some(external_id)) = (source_id, external_id.as_deref()) else {
            // Without a source and an external id there is no per-source identity to
            // mirror, and the canonical row above already holds the record.
            continue;
        };

        sqlx::query(
            r#"
            INSERT INTO company_customer_source_records
                (company_id, customer_id, source_id, external_id, name, email, segment,
                 status, lifetime_value, raw)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
            ON CONFLICT (company_id, source_id, external_id) DO UPDATE SET
                customer_id = EXCLUDED.customer_id,
                name = EXCLUDED.name,
                email = EXCLUDED.email,
                segment = EXCLUDED.segment,
                status = EXCLUDED.status,
                lifetime_value = EXCLUDED.lifetime_value,
                raw = EXCLUDED.raw,
                last_seen_at = now(),
                updated_at = now()
            "#,
        )
        .bind(company_id)
        .bind(customer_id)
        .bind(source_id)
        .bind(external_id)
        .bind(&name)
        .bind(email.as_deref())
        .bind(segment.as_deref())
        .bind(status.as_deref())
        .bind(lifetime_value)
        .bind(SqlxJson(record.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.ingest_customers", e))?;
    }
    Ok(records.len())
}

async fn ingest_products(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: Vec<Value>,
) -> Result<usize, (StatusCode, Json<Value>)> {
    for record in &records {
        let name = text_field(record, &["name", "product_name", "title"])
            .unwrap_or_else(|| "Unknown product".to_string());
        let external_id = text_field(record, &["external_id", "id", "product_id", "sku"]);
        sqlx::query(
            r#"
            INSERT INTO company_products
                (company_id, source_id, external_id, sku, name, category, status, unit_price, inventory_on_hand, raw)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
            ON CONFLICT (company_id, source_id, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                sku = EXCLUDED.sku,
                name = EXCLUDED.name,
                category = EXCLUDED.category,
                status = EXCLUDED.status,
                unit_price = EXCLUDED.unit_price,
                inventory_on_hand = EXCLUDED.inventory_on_hand,
                raw = EXCLUDED.raw,
                last_seen_at = now(),
                updated_at = now()
            "#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(external_id)
        .bind(text_field(record, &["sku", "external_id", "id"]))
        .bind(name)
        .bind(text_field(record, &["category", "collection"]))
        .bind(text_field(record, &["status", "state"]))
        .bind(number_field(record, &["unit_price", "price"]))
        .bind(number_field(record, &["inventory_on_hand", "inventory", "stock", "quantity"]))
        .bind(SqlxJson(record.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.ingest_products", e))?;
    }
    Ok(records.len())
}

async fn ingest_suppliers(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: Vec<Value>,
) -> Result<usize, (StatusCode, Json<Value>)> {
    for record in &records {
        let name = text_field(record, &["name", "supplier_name", "vendor"])
            .unwrap_or_else(|| "Unknown supplier".to_string());
        let external_id = text_field(record, &["external_id", "id", "supplier_id", "vendor_id"]);
        sqlx::query(
            r#"
            INSERT INTO company_suppliers
                (company_id, source_id, external_id, name, status, risk_score, raw)
            VALUES ($1,$2,$3,$4,$5,$6,$7)
            ON CONFLICT (company_id, source_id, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                name = EXCLUDED.name,
                status = EXCLUDED.status,
                risk_score = EXCLUDED.risk_score,
                raw = EXCLUDED.raw,
                last_seen_at = now(),
                updated_at = now()
            "#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(external_id)
        .bind(name)
        .bind(text_field(record, &["status", "state"]))
        .bind(number_field(record, &["risk_score", "risk"]))
        .bind(SqlxJson(record.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.ingest_suppliers", e))?;
    }
    Ok(records.len())
}

async fn ingest_orders(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: Vec<Value>,
) -> Result<usize, (StatusCode, Json<Value>)> {
    for record in &records {
        let external_id = text_field(record, &["external_id", "id", "order_id"]);
        sqlx::query(
            r#"
            INSERT INTO company_orders
                (company_id, source_id, external_id, customer_external_id, status, total_amount, currency, raw)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
            ON CONFLICT (company_id, source_id, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                customer_external_id = EXCLUDED.customer_external_id,
                status = EXCLUDED.status,
                total_amount = EXCLUDED.total_amount,
                currency = EXCLUDED.currency,
                raw = EXCLUDED.raw,
                last_seen_at = now(),
                updated_at = now()
            "#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(external_id)
        .bind(text_field(record, &["customer_external_id", "customer_id"]))
        .bind(text_field(record, &["status", "state"]))
        .bind(number_field(record, &["total_amount", "total", "amount", "revenue"]))
        .bind(text_field(record, &["currency"]).unwrap_or_else(|| "USD".to_string()))
        .bind(SqlxJson(record.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.ingest_orders", e))?;
    }
    Ok(records.len())
}

async fn ingest_tickets(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: Vec<Value>,
) -> Result<usize, (StatusCode, Json<Value>)> {
    for record in &records {
        let subject = text_field(record, &["subject", "title", "summary"])
            .unwrap_or_else(|| "Untitled ticket".to_string());
        let external_id = text_field(record, &["external_id", "id", "ticket_id"]);
        sqlx::query(
            r#"
            INSERT INTO company_tickets
                (company_id, source_id, external_id, customer_external_id, subject, status, priority, sentiment, raw)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
            ON CONFLICT (company_id, source_id, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                customer_external_id = EXCLUDED.customer_external_id,
                subject = EXCLUDED.subject,
                status = EXCLUDED.status,
                priority = EXCLUDED.priority,
                sentiment = EXCLUDED.sentiment,
                raw = EXCLUDED.raw,
                last_seen_at = now(),
                updated_at = now()
            "#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(external_id)
        .bind(text_field(record, &["customer_external_id", "customer_id"]))
        .bind(subject)
        .bind(text_field(record, &["status", "state"]))
        .bind(text_field(record, &["priority", "severity"]))
        .bind(text_field(record, &["sentiment", "tone"]))
        .bind(SqlxJson(record.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.ingest_tickets", e))?;
    }
    Ok(records.len())
}

async fn ingest_invoices(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Option<Uuid>,
    records: Vec<Value>,
) -> Result<usize, (StatusCode, Json<Value>)> {
    for record in &records {
        let external_id = text_field(record, &["external_id", "id", "invoice_id"]);
        sqlx::query(
            r#"
            INSERT INTO company_invoices
                (company_id, source_id, external_id, customer_external_id, status, total_amount, currency, raw)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
            ON CONFLICT (company_id, source_id, external_id) WHERE external_id IS NOT NULL DO UPDATE SET
                customer_external_id = EXCLUDED.customer_external_id,
                status = EXCLUDED.status,
                total_amount = EXCLUDED.total_amount,
                currency = EXCLUDED.currency,
                raw = EXCLUDED.raw,
                last_seen_at = now(),
                updated_at = now()
            "#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(external_id)
        .bind(text_field(record, &["customer_external_id", "customer_id"]))
        .bind(text_field(record, &["status", "state"]))
        .bind(number_field(record, &["total_amount", "total", "amount"]))
        .bind(text_field(record, &["currency"]).unwrap_or_else(|| "USD".to_string()))
        .bind(SqlxJson(record.clone()))
        .execute(&mut **tx)
        .await
        .map_err(|e| db_err("business_data.ingest_invoices", e))?;
    }
    Ok(records.len())
}

#[derive(Debug)]
struct QualityMetrics {
    customers: i64,
    customers_missing_email: i64,
    products: i64,
    products_inventory_missing_or_negative: i64,
    open_high_priority_tickets: i64,
    unpaid_invoices: i64,
}

#[derive(Debug, Serialize)]
struct QualityCheck {
    entity_kind: &'static str,
    check_key: &'static str,
    title: &'static str,
    status: &'static str,
    severity: &'static str,
    result: Value,
}

#[derive(Debug, Serialize)]
struct AnalyticsSignal {
    signal_kind: &'static str,
    entity_kind: &'static str,
    metric_key: &'static str,
    value: f64,
    confidence: f64,
    payload: Value,
}

fn quality_check(
    entity_kind: &'static str,
    check_key: &'static str,
    title: &'static str,
    status: &'static str,
    severity: &'static str,
    result: Value,
) -> QualityCheck {
    QualityCheck {
        entity_kind,
        check_key,
        title,
        status,
        severity,
        result,
    }
}

fn analytics_signal(
    signal_kind: &'static str,
    entity_kind: &'static str,
    metric_key: &'static str,
    value: f64,
    confidence: f64,
    payload: Value,
) -> AnalyticsSignal {
    AnalyticsSignal {
        signal_kind,
        entity_kind,
        metric_key,
        value,
        confidence,
        payload,
    }
}

async fn load_quality_metrics(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<QualityMetrics, sqlx::Error> {
    let (
        customers,
        customers_missing_email,
        products,
        products_inventory_missing_or_negative,
        open_high_priority_tickets,
        unpaid_invoices,
    ) = sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64)>(
        r#"
        SELECT
            (SELECT COUNT(*)::bigint FROM company_customers WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_customers WHERE company_id = $1 AND (email IS NULL OR trim(email) = '')),
            (SELECT COUNT(*)::bigint FROM company_products WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_products WHERE company_id = $1 AND (inventory_on_hand IS NULL OR inventory_on_hand < 0)),
            (SELECT COUNT(*)::bigint FROM company_tickets WHERE company_id = $1 AND lower(COALESCE(status, 'open')) NOT IN ('closed','resolved','done') AND lower(COALESCE(priority, '')) IN ('high','urgent','critical')),
            (SELECT COUNT(*)::bigint FROM company_invoices WHERE company_id = $1 AND lower(COALESCE(status, 'unpaid')) IN ('unpaid','overdue','past_due'))
        "#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    Ok(QualityMetrics {
        customers,
        customers_missing_email,
        products,
        products_inventory_missing_or_negative,
        open_high_priority_tickets,
        unpaid_invoices,
    })
}

/// Persists one quality check row on the caller's transaction. The only caller is
/// `persist_compute_quality_checks_tx`, used both by the pool-based `compute_quality_checks`
/// and by handler-owned routes (`run_quality_checks`, `record_sync_run`) committing on the
/// transaction that revalidated mutation authority. There is no separate pool-only wrapper.
async fn upsert_quality_check_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    check: &QualityCheck,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO company_data_quality_checks
            (company_id, entity_kind, check_key, title, severity, status, result, last_run_at)
        VALUES ($1,$2,$3,$4,$5,$6,$7,now())
        ON CONFLICT (company_id, entity_kind, check_key) DO UPDATE SET
            title = EXCLUDED.title,
            severity = EXCLUDED.severity,
            status = EXCLUDED.status,
            result = EXCLUDED.result,
            last_run_at = now(),
            updated_at = now()
        "#,
    )
    .bind(company_id)
    .bind(check.entity_kind)
    .bind(check.check_key)
    .bind(check.title)
    .bind(check.severity)
    .bind(check.status)
    .bind(SqlxJson(check.result.clone()))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Persists one analytics signal row on the caller's transaction. The only caller is
/// `persist_compute_analytics_signals_tx`, used both by the pool-based `compute_analytics_signals`
/// and by handler-owned routes (`run_analytics_signals`, `record_sync_run`) committing on the
/// transaction that revalidated mutation authority. There is no separate pool-only wrapper.
async fn insert_analytics_signal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    signal: &AnalyticsSignal,
) -> Result<(), sqlx::Error> {
    // `window_start` is left NULL: the metrics behind every signal here (ticket/inventory
    // counts from `load_quality_metrics`) are
    // all-time aggregates with no date predicate, so stamping a fixed 30-day start would
    // misstate what was actually measured. `window_end` records when it was computed.
    sqlx::query(
        r#"
        INSERT INTO company_analytics_signals
            (company_id, signal_kind, entity_kind, metric_key, value, confidence, window_start, window_end, payload)
        VALUES ($1,$2,$3,$4,$5,$6,NULL,now(),$7)
        "#,
    )
    .bind(company_id)
    .bind(signal.signal_kind)
    .bind(signal.entity_kind)
    .bind(signal.metric_key)
    .bind(signal.value)
    .bind(signal.confidence)
    .bind(SqlxJson(signal.payload.clone()))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn load_entity_counts_pool(pool: &PgPool, company_id: Uuid) -> Result<Value, sqlx::Error> {
    let counts = sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64)>(
        r#"
        SELECT
            (SELECT COUNT(*)::bigint FROM company_customers WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_products WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_suppliers WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_orders WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_tickets WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_invoices WHERE company_id = $1)
        "#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    Ok(entity_counts_json(counts))
}

async fn load_entity_counts_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let counts = sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64)>(
        r#"
        SELECT
            (SELECT COUNT(*)::bigint FROM company_customers WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_products WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_suppliers WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_orders WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_tickets WHERE company_id = $1),
            (SELECT COUNT(*)::bigint FROM company_invoices WHERE company_id = $1)
        "#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(entity_counts_json(counts))
}

fn entity_counts_json(
    (customers, products, suppliers, orders, tickets, invoices): (i64, i64, i64, i64, i64, i64),
) -> Value {
    json!({
        "customers": customers,
        "products": products,
        "suppliers": suppliers,
        "orders": orders,
        "tickets": tickets,
        "invoices": invoices
    })
}

async fn query_json_pool(pool: &PgPool, sql: &str, company_id: Uuid) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(sql)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map(|v| v.0)
}

async fn query_json_tx(
    tx: &mut Transaction<'_, Postgres>,
    sql: &str,
    company_id: Uuid,
) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(sql)
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
        .map(|v| v.0)
}

fn array_field(value: &Value, key: &str) -> Vec<Value> {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map(|items| items.iter().take(1_000).cloned().collect())
        .unwrap_or_default()
}

fn text_field(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| value.get(*key))
        .and_then(|v| match v {
            Value::String(s) => non_empty(Some(s)),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
}

fn number_field(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        let v = value.get(*key)?;
        if let Some(n) = v.as_f64() {
            Some(n)
        } else {
            v.as_str()?.trim().parse::<f64>().ok()
        }
    })
}

fn non_empty(input: Option<&str>) -> Option<String> {
    input
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn required_trimmed(input: &str, field: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        Err(bad_request(&format!("{field} is required")))
    } else {
        Ok(trimmed.to_string())
    }
}

fn normalize_allowed(
    input: &str,
    allowed: &[&str],
    field: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    let normalized = input.trim().to_ascii_lowercase();
    if allowed.iter().any(|v| *v == normalized) {
        Ok(normalized)
    } else {
        Err(bad_request(&format!(
            "{field} must be one of {}",
            allowed.join(", ")
        )))
    }
}

fn normalize_allowed_default(
    input: Option<&str>,
    allowed: &[&str],
    fallback: &str,
    field: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    match non_empty(input) {
        Some(value) => normalize_allowed(&value, allowed, field),
        None => Ok(fallback.to_string()),
    }
}

fn slug_key(input: &str) -> String {
    input
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

fn merge_counts(existing: Value, ingested: Value) -> Value {
    let mut out = existing.as_object().cloned().unwrap_or_default();
    if let Some(map) = ingested.as_object() {
        for (key, value) in map {
            let base = out.get(key).and_then(Value::as_i64).unwrap_or(0);
            let added = value.as_i64().unwrap_or(0);
            out.insert(key.clone(), json!(base + added));
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod sync_auto_refresh_tests {
    use super::*;
    use axum::extract::{Extension, Path, State};
    use axum::http::{HeaderMap, StatusCode};

    async fn mutation_auth(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (
        HeaderMap,
        Extension<super::super::http_api::VerifiedMutationAdmission>,
    ) {
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .expect("bootstrap business-data owner");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .expect("bootstrap token")
                .parse()
                .expect("principal header"),
        );
        (
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".to_string(),
                platform_authority: false,
            }),
        )
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn successful_sync_refreshes_quality_and_analytics_automatically(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('sync-auto-refresh', 'Sync Auto Refresh') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-sync-auto-refresh-test"),
            Some(pool.clone()),
        );

        let (headers, admission) = mutation_auth(&pool, company_id).await;
        let (status, Json(resp)) = record_sync_run(
            State(state),
            headers,
            Path(company_id),
            admission,
            Json(SyncRunBody {
                source_id: None,
                source_snapshot_id: None,
                source_kind: Some("crm".to_string()),
                source_name: None,
                status: Some("succeeded".to_string()),
                entity_counts: None,
                sample_payload: None,
                records: None,
                _actor: None,
                error: None,
            }),
        )
        .await
        .expect("sync run accepted");

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            resp["auto_refresh"]["quality"]["status"],
            json!("ok"),
            "quality checks must refresh in the same request as the sync"
        );
        assert_eq!(resp["auto_refresh"]["analytics"]["status"], json!("ok"));

        let quality_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_data_quality_checks WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("quality rows");
        assert_eq!(
            quality_rows, 4,
            "all four deterministic checks persist without a manual run"
        );
        let signal_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_analytics_signals WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("signal rows");
        assert_eq!(signal_rows, 2, "both measured analytics signals persist");
        let metric_keys: Vec<String> = sqlx::query_scalar(
            "SELECT metric_key FROM company_analytics_signals WHERE company_id=$1 ORDER BY metric_key",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .expect("persisted metric keys");
        assert_eq!(
            metric_keys,
            [
                "high_priority_support_load",
                "inventory_attention_candidates"
            ]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_sync_skips_the_auto_refresh(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('sync-failed-skip', 'Sync Failed Skip') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-sync-failed-skip-test"),
            Some(pool.clone()),
        );

        let (headers, admission) = mutation_auth(&pool, company_id).await;
        let (_, Json(resp)) = record_sync_run(
            State(state),
            headers,
            Path(company_id),
            admission,
            Json(SyncRunBody {
                source_id: None,
                source_snapshot_id: None,
                source_kind: Some("crm".to_string()),
                source_name: None,
                status: Some("failed".to_string()),
                entity_counts: None,
                sample_payload: None,
                records: None,
                _actor: None,
                error: Some("connector down".to_string()),
            }),
        )
        .await
        .expect("failed sync still records");

        assert!(
            resp["auto_refresh"]["skipped"].is_string(),
            "a failed sync must not refresh intelligence lanes from bad data"
        );
        let quality_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_data_quality_checks WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("quality rows");
        assert_eq!(quality_rows, 0);
    }
}

#[cfg(test)]
mod customer_identity_tests {
    use super::*;
    use axum::extract::{Extension, Path, State};
    use axum::http::{HeaderMap, StatusCode};

    async fn mutation_auth(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (
        HeaderMap,
        Extension<super::super::http_api::VerifiedMutationAdmission>,
    ) {
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .expect("bootstrap business-data owner");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .expect("bootstrap token")
                .parse()
                .expect("principal header"),
        );
        (
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".to_string(),
                platform_authority: false,
            }),
        )
    }

    async fn sync(
        pool: &PgPool,
        company_id: Uuid,
        auth: (
            HeaderMap,
            Extension<super::super::http_api::VerifiedMutationAdmission>,
        ),
        source_kind: Option<&str>,
        records: Value,
    ) -> StatusCode {
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-customer-identity-test"),
            Some(pool.clone()),
        );
        let (headers, admission) = auth;
        let (status, Json(_)) = record_sync_run(
            State(state),
            headers,
            Path(company_id),
            admission,
            Json(SyncRunBody {
                source_id: None,
                source_snapshot_id: None,
                source_kind: source_kind.map(str::to_string),
                source_name: None,
                status: Some("succeeded".to_string()),
                entity_counts: None,
                sample_payload: None,
                records: Some(records),
                _actor: None,
                error: None,
            }),
        )
        .await
        .expect("sync run accepted");
        status
    }

    async fn count(pool: &PgPool, sql: &str, company_id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(company_id)
            .fetch_one(pool)
            .await
            .expect("count")
    }

    /// The defect this guards: `company_customers` once carried two disjoint
    /// identities, so the same customer arriving through the governed path and
    /// through a connector became two canonical rows that nothing reconciled.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn connector_ingest_binds_to_the_existing_governed_customer(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('customer-identity', 'Customer Identity') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");

        // A customer curated through the governed intake path: canonical key only.
        let governed_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_customers(company_id,name,email,external_ref,status)
             VALUES($1,'Jane Doe','jane@example.com','crm-77','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed governed customer");

        // The same customer arriving from a CRM connector, carrying a source status
        // that is deliberately outside the governed vocabulary.
        let status = sync(
            &pool,
            company_id,
            mutation_auth(&pool, company_id).await,
            Some("crm"),
            json!({"customers": [{
                "external_id": "crm-77",
                "name": "Jane Doe (CRM)",
                "email": "jane@example.com",
                "status": "lead",
                "lifetime_value": 4200.0
            }]}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM company_customers WHERE company_id=$1",
                company_id
            )
            .await,
            1,
            "one real customer must remain exactly one canonical row"
        );

        let bound: Uuid = sqlx::query_scalar(
            "SELECT customer_id FROM company_customer_source_records
             WHERE company_id=$1 AND external_id='crm-77'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("mirror row");
        assert_eq!(
            bound, governed_id,
            "the mirror must bind to the governed customer, not a shadow copy"
        );

        let canonical_name: String =
            sqlx::query_scalar("SELECT name FROM company_customers WHERE id=$1")
                .bind(governed_id)
                .fetch_one(&pool)
                .await
                .expect("canonical name");
        assert_eq!(
            canonical_name, "Jane Doe",
            "connector values must not clobber a curated profile"
        );

        let mirror_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM company_customer_source_records WHERE customer_id=$1",
        )
        .bind(governed_id)
        .fetch_one(&pool)
        .await
        .expect("mirror status");
        assert_eq!(
            mirror_status.as_deref(),
            Some("lead"),
            "the raw source status belongs on the mirror, which is not bound to the \
             governed status vocabulary"
        );
    }

    /// Before the split, a sourceless ingest wrote rows whose unique key contained a
    /// NULL, so no two rows ever conflicted and every replay appended another copy.
    ///
    /// Note on what this actually exercises: `record_sync_run` never leaves `source_id`
    /// as NULL internally — a request with no `source_id` still resolves to the
    /// deterministically upserted default source before `ingest_records` runs. So the
    /// dedup this proves goes through the `(company_id, source_id, external_id)` mirror
    /// bind in `resolve_canonical_customer`, not through a literal NULL `source_id`.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn repeated_sync_without_explicit_source_does_not_multiply_customers(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('customer-replay', 'Customer Replay') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");

        let auth = mutation_auth(&pool, company_id).await;
        let records = json!({"customers": [{"external_id": "erp-9", "name": "Acme Ltd"}]});
        for _ in 0..3 {
            assert_eq!(
                sync(&pool, company_id, auth.clone(), None, records.clone()).await,
                StatusCode::CREATED
            );
        }

        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM company_customers WHERE company_id=$1",
                company_id
            )
            .await,
            1,
            "replaying the same record must not append another customer"
        );
    }
}
