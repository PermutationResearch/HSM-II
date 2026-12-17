//! Governed enterprise context built on top of the business-data landing zone.
//!
//! The ERP remains the system of record. This module stores immutable snapshots,
//! lineage, mappings, semantic metric versions, reconciliation evidence, and
//! data-use policy heads so Company OS can make its operational decisions from
//! reconstructable enterprise context.

use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{bad_request, db_err, no_db, verify_company};

mod retained_documents;

const ENTITY_KINDS: &[&str] = &[
    "customer",
    "product",
    "supplier",
    "order",
    "invoice",
    "inventory",
    "gl_account",
    "gl_entry",
];
const POLICY_SCOPES: &[&str] = &[
    "customer",
    "product",
    "supplier",
    "order",
    "invoice",
    "inventory",
    "gl_account",
    "gl_entry",
    "metric",
    "analysis",
];
const POLICY_PURPOSES: &[&str] = &[
    "*",
    "operations",
    "validation",
    "scenario_analysis",
    "external_report",
];

#[derive(Debug, Deserialize)]
struct SnapshotBody {
    source_id: Uuid,
    snapshot_key: String,
    content_digest: String,
    #[serde(default)]
    schema_version: Option<String>,
    #[serde(default)]
    classification: Option<String>,
    #[serde(default)]
    captured_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    record_counts: Option<Value>,
    #[serde(default)]
    manifest: Option<Value>,
    #[serde(default)]
    retained_documents: Option<Vec<retained_documents::RetainedDocumentInput>>,
}

#[derive(Debug, Deserialize)]
struct LineageBody {
    source_snapshot_id: Uuid,
    target_kind: String,
    target_key: String,
    transform_ref: String,
    output_digest: String,
    #[serde(default)]
    quality_state: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct MappingBody {
    source_snapshot_id: Uuid,
    entity_kind: String,
    canonical_key: String,
    source_key: String,
    mapping_basis: String,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    supersedes_mapping_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
struct MetricBody {
    metric_key: String,
    title: String,
    expression: String,
    unit: String,
    owner: String,
    #[serde(default)]
    dimensions: Option<Value>,
    #[serde(default)]
    rules: Option<Value>,
    #[serde(default)]
    source_snapshot_id: Option<Uuid>,
    #[serde(default)]
    effective_from: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Deserialize)]
struct ReconciliationBody {
    case_key: String,
    event_kind: String,
    source_snapshot_id: Uuid,
    #[serde(default)]
    expected: Option<Value>,
    #[serde(default)]
    observed: Option<Value>,
    #[serde(default)]
    evidence: Option<Value>,
    #[serde(default)]
    rationale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PolicyBody {
    scope_kind: String,
    purpose: String,
    effect: String,
    owner: String,
    rationale: String,
}

// This is the server-owned purpose for the direct entity-list operation. It
// is deliberately not a query parameter; future run/tool paths must map their
// admitted capability to one of POLICY_PURPOSES before calling this policy seam.
const DIRECT_ENTITY_READ_PURPOSE: &str = "operations";

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context",
            get(get_enterprise_context_summary),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context/snapshots",
            post(record_snapshot)
                .layer(DefaultBodyLimit::max(retained_documents::MAX_REQUEST_BYTES)),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context/lineage",
            post(record_lineage),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context/mappings",
            post(record_mapping),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context/metrics",
            post(version_metric_definition),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context/reconciliations",
            post(record_reconciliation_event),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/enterprise-context/access-policies",
            post(version_access_policy),
        )
}

async fn get_enterprise_context_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("enterprise_context.summary_begin", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let snapshots = json_rows_tx(
        &mut tx,
        r#"SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.captured_at DESC), '[]'::jsonb)
             FROM (SELECT id, source_id, snapshot_key, content_digest, schema_version,
                          classification, evidence_state, evidence_artifact_id,
                          evidence_byte_size, captured_at, record_counts, created_at
                     FROM company_business_source_snapshots
                    WHERE company_id = $1 ORDER BY captured_at DESC LIMIT 25) x"#,
        company_id,
    )
    .await?;
    let metrics = json_rows_tx(
        &mut tx,
        r#"SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.metric_key), '[]'::jsonb)
             FROM (SELECT definition.metric_key, definition.version, definition.title,
                          definition.expression, definition.unit, definition.dimensions,
                          definition.rules, definition.owner, definition.effective_from,
                          definition.recorded_at
                     FROM company_metric_definition_heads head
                     JOIN company_metric_definition_versions definition
                       ON definition.company_id = head.company_id AND definition.id = head.definition_id
                    WHERE head.company_id = $1 ORDER BY definition.metric_key) x"#,
        company_id,
    )
    .await?;
    let reconciliations = json_rows_tx(
        &mut tx,
        r#"SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.recorded_at DESC), '[]'::jsonb)
             FROM (SELECT DISTINCT ON (case_key) case_key, sequence, event_kind,
                          source_snapshot_id, expected, observed, evidence, rationale,
                          recorded_by, recorded_at
                     FROM company_business_reconciliation_events
                    WHERE company_id = $1
                    ORDER BY case_key, sequence DESC) x"#,
        company_id,
    )
    .await?;
    let policies = json_rows_tx(
        &mut tx,
        r#"SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY x.scope_kind, x.purpose), '[]'::jsonb)
             FROM (SELECT policy.scope_kind, policy.purpose, policy.effect, policy.version,
                          policy.owner, policy.rationale, policy.recorded_at
                     FROM company_business_data_policy_heads head
                     JOIN company_business_data_policy_versions policy
                       ON policy.company_id = head.company_id AND policy.id = head.policy_id
                    WHERE head.company_id = $1
                    ORDER BY policy.scope_kind, policy.purpose) x"#,
        company_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("enterprise_context.summary_commit", error))?;
    Ok(Json(json!({
        "status": "ready",
        "scope": "enterprise_context_data_plane_v1",
        "snapshots": snapshots,
        "metric_definitions": metrics,
        "reconciliation_cases": reconciliations,
        "access_policies": policies,
        "boundaries": {
            "system_of_record": "ERP and other configured source systems remain authoritative",
            "company_os": "preserves context, governs decisions and effects, and retains evidence",
            "not_implemented": "This API does not itself connect to SAP or grant universal data-use enforcement outside its guarded read surface."
        }
    })))
}

async fn record_snapshot(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    body: Result<Json<SnapshotBody>, JsonRejection>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result = record_snapshot_inner(&st, company_id, &headers, &admission, body).await;
    retained_documents::record_refusal(&st, company_id, &admission.actor, &result).await;
    result
}

async fn record_snapshot_inner(
    st: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    body: Result<Json<SnapshotBody>, JsonRejection>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Json(body) = body.map_err(|error| retained_documents::invalid_request(error.status()))?;
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let snapshot_key = required(&body.snapshot_key, "snapshot_key")?;
    let content_digest = sha256_digest(&body.content_digest, "content_digest")?;
    let classification = allowed(
        body.classification.as_deref().unwrap_or("internal"),
        &["public", "internal", "confidential", "restricted"],
        "classification",
    )?;
    let schema_version =
        non_empty(body.schema_version.as_deref()).unwrap_or_else(|| "unknown".into());
    let prepared = body
        .retained_documents
        .map(|documents| {
            retained_documents::validate_capture_time(body.captured_at.as_ref())?;
            retained_documents::prepare(body.manifest.as_ref(), documents)
        })
        .transpose()?;
    let mut tx = begin_mutation(
        pool,
        company_id,
        headers,
        admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    ensure_source_tx(&mut tx.tx, company_id, body.source_id).await?;
    let snapshot = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"INSERT INTO company_business_source_snapshots
                (company_id, source_id, snapshot_key, content_digest, schema_version, classification,
                 captured_at, record_counts, manifest)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
            ON CONFLICT (company_id, source_id, snapshot_key) DO NOTHING
            RETURNING to_jsonb(company_business_source_snapshots)"#,
    )
    .bind(company_id)
    .bind(body.source_id)
    .bind(snapshot_key)
    .bind(content_digest)
    .bind(schema_version)
    .bind(classification)
    .bind(body.captured_at.unwrap_or_else(chrono::Utc::now))
    .bind(SqlxJson(object_or_empty(body.record_counts)))
    .bind(SqlxJson(object_or_empty(body.manifest)))
    .fetch_optional(&mut *tx.tx)
    .await
    .map_err(|e| db_err("enterprise_context.snapshot", e))?
    .map(|v| v.0);
    let snapshot = match snapshot {
        Some(snapshot) => snapshot,
        None => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error": "snapshot_key already exists for this source"})),
            ));
        }
    };
    let bindings = if let Some(documents) = prepared {
        let snapshot_id = snapshot["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| {
                retained_documents::refusal(
                    "retained_document_storage_integrity_failed",
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "new source snapshot identity is invalid",
                )
            })?;
        Some(retained_documents::insert_tx(&mut tx.tx, company_id, snapshot_id, documents).await?)
    } else {
        None
    };
    let mut receipt_payload =
        json!({"source_id": body.source_id, "classification": snapshot["classification"]});
    if let Some(bindings) = &bindings {
        receipt_payload["retained_document_bindings"] = json!(bindings);
        receipt_payload["document_byte_integrity"] = json!(retained_documents::INTEGRITY);
    }
    receipt(
        &mut tx,
        company_id,
        "enterprise_context_snapshot_recorded",
        "business_source_snapshot",
        &snapshot["id"].to_string(),
        receipt_payload,
    )
    .await?;
    tx.commit().await?;
    let mut response = json!({"snapshot": snapshot});
    if let Some(bindings) = bindings {
        response["retained_document_bindings"] = json!(bindings);
        response["document_byte_integrity"] = json!(retained_documents::INTEGRITY);
    }
    Ok(Json(response))
}

async fn record_lineage(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LineageBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let target_kind = allowed(&body.target_kind, POLICY_SCOPES, "target_kind")?;
    let target_key = required(&body.target_key, "target_key")?;
    let transform_ref = required(&body.transform_ref, "transform_ref")?;
    let output_digest = sha256_digest(&body.output_digest, "output_digest")?;
    let quality_state = allowed(
        body.quality_state.as_deref().unwrap_or("unknown"),
        &["unknown", "pass", "warn", "fail"],
        "quality_state",
    )?;
    let mut tx = begin_mutation(
        pool,
        company_id,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    ensure_snapshot_tx(&mut tx.tx, company_id, body.source_snapshot_id).await?;
    let lineage = sqlx::query_scalar::<_, SqlxJson<Value>>(r#"INSERT INTO company_business_lineage_records
            (company_id, source_snapshot_id, target_kind, target_key, transform_ref, output_digest, quality_state, metadata)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING to_jsonb(company_business_lineage_records)"#,
    )
    .bind(company_id)
    .bind(body.source_snapshot_id)
    .bind(target_kind)
    .bind(target_key)
    .bind(transform_ref)
    .bind(output_digest)
    .bind(quality_state)
    .bind(SqlxJson(object_or_empty(body.metadata)))
    .fetch_one(&mut *tx.tx)
    .await
    .map_err(|e| db_err("enterprise_context.lineage", e))?
    .0;
    receipt(
        &mut tx,
        company_id,
        "enterprise_context_lineage_recorded",
        "business_lineage",
        &lineage["id"].to_string(),
        json!({"snapshot_id": body.source_snapshot_id, "target_kind": lineage["target_kind"]}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"lineage": lineage})))
}

async fn record_mapping(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<MappingBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let entity_kind = allowed(&body.entity_kind, ENTITY_KINDS, "entity_kind")?;
    let canonical_key = required(&body.canonical_key, "canonical_key")?;
    let source_key = required(&body.source_key, "source_key")?;
    let mapping_basis = required(&body.mapping_basis, "mapping_basis")?;
    let confidence = body.confidence.unwrap_or(1.0);
    if !(0.0..=1.0).contains(&confidence) {
        return Err(bad_request("confidence must be between 0 and 1"));
    }
    let mut tx = begin_mutation(
        pool,
        company_id,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    ensure_snapshot_tx(&mut tx.tx, company_id, body.source_snapshot_id).await?;
    if let Some(id) = body.supersedes_mapping_id {
        ensure_mapping_tx(&mut tx.tx, company_id, id).await?;
    }
    let mapping = sqlx::query_scalar::<_, SqlxJson<Value>>(r#"INSERT INTO company_business_entity_mappings
        (company_id, source_snapshot_id, entity_kind, canonical_key, source_key, confidence, mapping_basis, supersedes_mapping_id)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING to_jsonb(company_business_entity_mappings)"#)
        .bind(company_id).bind(body.source_snapshot_id).bind(entity_kind).bind(canonical_key).bind(source_key)
        .bind(confidence).bind(mapping_basis).bind(body.supersedes_mapping_id)
        .fetch_one(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.mapping", e))?.0;
    receipt(
        &mut tx,
        company_id,
        "enterprise_context_mapping_recorded",
        "business_entity_mapping",
        &mapping["id"].to_string(),
        json!({"entity_kind": mapping["entity_kind"], "confidence": mapping["confidence"]}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"mapping": mapping})))
}

async fn version_metric_definition(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<MetricBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let metric_key = metric_key(&body.metric_key)?;
    let title = required(&body.title, "title")?;
    let expression = required(&body.expression, "expression")?;
    let unit = required(&body.unit, "unit")?;
    let owner = required(&body.owner, "owner")?;
    let mut tx = begin_mutation(
        pool,
        company_id,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    if let Some(id) = body.source_snapshot_id {
        ensure_snapshot_tx(&mut tx.tx, company_id, id).await?;
    }
    let definition = sqlx::query_scalar::<_, SqlxJson<Value>>(r#"WITH next_version AS (
          SELECT COALESCE(MAX(version), 0) + 1 AS version FROM company_metric_definition_versions
           WHERE company_id = $1 AND metric_key = $2
        ), inserted AS (
          INSERT INTO company_metric_definition_versions
            (company_id, metric_key, version, title, expression, unit, dimensions, rules, owner, source_snapshot_id, effective_from)
          SELECT $1,$2,next_version.version,$3,$4,$5,$6,$7,$8,$9,$10 FROM next_version
          RETURNING *
        ) SELECT to_jsonb(inserted) FROM inserted"#)
        .bind(company_id).bind(&metric_key).bind(title).bind(expression).bind(unit)
        .bind(SqlxJson(array_or_empty(body.dimensions))).bind(SqlxJson(object_or_empty(body.rules))).bind(owner)
        .bind(body.source_snapshot_id).bind(body.effective_from.unwrap_or_else(chrono::Utc::now))
        .fetch_one(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.metric", e))?.0;
    sqlx::query(r#"INSERT INTO company_metric_definition_heads (company_id, metric_key, definition_id)
        VALUES ($1,$2,$3) ON CONFLICT (company_id, metric_key) DO UPDATE SET definition_id=EXCLUDED.definition_id, updated_at=now()"#)
        .bind(company_id).bind(&metric_key).bind(definition["id"].as_str().ok_or_else(|| bad_request("metric definition id missing"))?.parse::<Uuid>().map_err(|_| bad_request("metric definition id invalid"))?)
        .execute(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.metric_head", e))?;
    receipt(
        &mut tx,
        company_id,
        "enterprise_context_metric_versioned",
        "metric_definition",
        &definition["id"].to_string(),
        json!({"metric_key": metric_key, "version": definition["version"]}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"metric_definition": definition})))
}

async fn record_reconciliation_event(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ReconciliationBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let case_key = required(&body.case_key, "case_key")?;
    let event_kind = allowed(
        &body.event_kind,
        &["opened", "evidence_recorded", "resolved", "waived"],
        "event_kind",
    )?;
    let mut tx = begin_mutation(
        pool,
        company_id,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    ensure_snapshot_tx(&mut tx.tx, company_id, body.source_snapshot_id).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("{company_id}:{case_key}"))
        .execute(&mut *tx.tx)
        .await
        .map_err(|e| db_err("enterprise_context.reconciliation_lock", e))?;
    let next: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(sequence), 0) + 1 FROM company_business_reconciliation_events WHERE company_id=$1 AND case_key=$2")
        .bind(company_id).bind(&case_key).fetch_one(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.reconciliation_sequence", e))?;
    if (next == 1 && event_kind != "opened") || (next > 1 && event_kind == "opened") {
        return Err(bad_request(
            "a reconciliation case must begin with opened and cannot be opened twice",
        ));
    }
    let event = sqlx::query_scalar::<_, SqlxJson<Value>>(r#"INSERT INTO company_business_reconciliation_events
        (company_id, case_key, sequence, event_kind, source_snapshot_id, expected, observed, evidence, rationale, recorded_by)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING to_jsonb(company_business_reconciliation_events)"#)
        .bind(company_id).bind(&case_key).bind(next).bind(event_kind).bind(body.source_snapshot_id)
        .bind(SqlxJson(object_or_empty(body.expected))).bind(SqlxJson(object_or_empty(body.observed))).bind(SqlxJson(object_or_empty(body.evidence)))
        .bind(non_empty(body.rationale.as_deref())).bind(&tx.actor)
        .fetch_one(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.reconciliation", e))?.0;
    receipt(
        &mut tx,
        company_id,
        "enterprise_context_reconciliation_recorded",
        "business_reconciliation",
        &case_key,
        json!({"sequence": next, "event_kind": event["event_kind"]}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"reconciliation_event": event})))
}

async fn version_access_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PolicyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let scope_kind = allowed(&body.scope_kind, POLICY_SCOPES, "scope_kind")?;
    let purpose = allowed(&body.purpose, POLICY_PURPOSES, "purpose")?;
    let effect = allowed(&body.effect, &["allow", "deny"], "effect")?;
    let owner = required(&body.owner, "owner")?;
    let rationale = required(&body.rationale, "rationale")?;
    let mut tx = begin_mutation(
        pool,
        company_id,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let policy = sqlx::query_scalar::<_, SqlxJson<Value>>(r#"WITH next_version AS (
          SELECT COALESCE(MAX(version), 0) + 1 AS version FROM company_business_data_policy_versions
           WHERE company_id=$1 AND scope_kind=$2 AND purpose=$3
        ), inserted AS (
          INSERT INTO company_business_data_policy_versions (company_id, scope_kind, purpose, effect, owner, rationale, version)
          SELECT $1,$2,$3,$4,$5,$6,next_version.version FROM next_version RETURNING *
        ) SELECT to_jsonb(inserted) FROM inserted"#)
        .bind(company_id).bind(&scope_kind).bind(&purpose).bind(effect).bind(owner).bind(rationale)
        .fetch_one(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.policy", e))?.0;
    let policy_id = policy["id"]
        .as_str()
        .ok_or_else(|| bad_request("policy id missing"))?
        .parse::<Uuid>()
        .map_err(|_| bad_request("policy id invalid"))?;
    sqlx::query(r#"INSERT INTO company_business_data_policy_heads (company_id, scope_kind, purpose, policy_id)
        VALUES ($1,$2,$3,$4) ON CONFLICT (company_id, scope_kind, purpose) DO UPDATE SET policy_id=EXCLUDED.policy_id, updated_at=now()"#)
        .bind(company_id).bind(&scope_kind).bind(&purpose).bind(policy_id).execute(&mut *tx.tx).await.map_err(|e| db_err("enterprise_context.policy_head", e))?;
    receipt(&mut tx, company_id, "enterprise_context_access_policy_versioned", "business_data_policy", &policy_id.to_string(), json!({"scope_kind": scope_kind, "purpose": purpose, "effect": policy["effect"], "version": policy["version"]})).await?;
    tx.commit().await?;
    Ok(Json(json!({"access_policy": policy})))
}

pub(crate) async fn ensure_entity_read_permitted_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    entity_kind: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let scope_kind = singular_entity_kind(entity_kind)?;
    let denied: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
        SELECT 1 FROM company_business_data_policy_heads head
        JOIN company_business_data_policy_versions policy
          ON policy.company_id=head.company_id AND policy.id=head.policy_id
       WHERE head.company_id=$1 AND head.scope_kind=$2
         AND head.purpose IN ($3, '*') AND policy.effect='deny'
    )"#,
    )
    .bind(company_id)
    .bind(scope_kind)
    .bind(DIRECT_ENTITY_READ_PURPOSE)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("enterprise_context.read_policy", e))?;
    if denied {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error": "business data access denied by the active purpose policy", "purpose": DIRECT_ENTITY_READ_PURPOSE, "entity_kind": entity_kind}),
            ),
        ));
    }
    Ok(())
}

struct MutationTx<'a> {
    tx: Transaction<'a, Postgres>,
    actor: String,
    governance: Value,
}

async fn begin_mutation<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    scope: &str,
) -> Result<MutationTx<'a>, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_err("enterprise_context.begin", e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope).await?;
    let (actor, governance) =
        super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, scope)
            .await?;
    Ok(MutationTx {
        tx,
        actor,
        governance,
    })
}

impl MutationTx<'_> {
    async fn commit(self) -> Result<(), (StatusCode, Json<Value>)> {
        self.tx
            .commit()
            .await
            .map_err(|e| db_err("enterprise_context.commit", e))
    }
}

async fn receipt(
    tx: &mut MutationTx<'_>,
    company_id: Uuid,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx.tx,
        company_id,
        &tx.actor,
        action,
        subject_type,
        subject_id,
        payload,
        &tx.governance,
    )
    .await
}

async fn ensure_source_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM company_business_sources WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(source_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_err("enterprise_context.source", e))?;
    if exists {
        Ok(())
    } else {
        Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "business source not found"})),
        ))
    }
}
async fn ensure_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM company_business_source_snapshots WHERE company_id=$1 AND id=$2)").bind(company_id).bind(snapshot_id).fetch_one(&mut **tx).await.map_err(|e| db_err("enterprise_context.snapshot_lookup", e))?;
    if exists {
        Ok(())
    } else {
        Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "source snapshot not found"})),
        ))
    }
}
async fn ensure_mapping_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    mapping_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM company_business_entity_mappings WHERE company_id=$1 AND id=$2)").bind(company_id).bind(mapping_id).fetch_one(&mut **tx).await.map_err(|e| db_err("enterprise_context.mapping_lookup", e))?;
    if exists {
        Ok(())
    } else {
        Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "mapping to supersede not found"})),
        ))
    }
}

async fn json_rows_tx(
    tx: &mut Transaction<'_, Postgres>,
    sql: &str,
    company_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(sql)
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
        .map(|v| v.0)
        .map_err(|e| db_err("enterprise_context.summary", e))
}

fn object_or_empty(value: Option<Value>) -> Value {
    value.filter(Value::is_object).unwrap_or_else(|| json!({}))
}
fn array_or_empty(value: Option<Value>) -> Value {
    value.filter(Value::is_array).unwrap_or_else(|| json!([]))
}
fn non_empty(input: Option<&str>) -> Option<String> {
    input
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}
fn required(value: &str, field: &str) -> Result<String, (StatusCode, Json<Value>)> {
    non_empty(Some(value)).ok_or_else(|| bad_request(&format!("{field} is required")))
}
fn allowed(
    value: &str,
    permitted: &[&str],
    field: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    let normalized = value.trim().to_ascii_lowercase();
    if permitted.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(bad_request(&format!(
            "{field} must be one of {}",
            permitted.join(", ")
        )))
    }
}
fn sha256_digest(value: &str, field: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let normalized = required(value, field)?;
    if normalized.len() == 71
        && normalized.starts_with("sha256:")
        && normalized[7..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        Ok(normalized)
    } else {
        Err(bad_request(&format!("{field} must be a sha256: digest")))
    }
}
fn metric_key(value: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let key = required(value, "metric_key")?
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>();
    if key.len() <= 120 && key.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
        Ok(key)
    } else {
        Err(bad_request(
            "metric_key must begin with a letter and be at most 120 characters",
        ))
    }
}
fn singular_entity_kind(value: &str) -> Result<&'static str, (StatusCode, Json<Value>)> {
    match value {
        "customers" | "customer" => Ok("customer"),
        "products" | "product" => Ok("product"),
        "suppliers" | "supplier" => Ok("supplier"),
        "orders" | "order" => Ok("order"),
        // Tickets contain customer-linked support content, so the customer
        // data-use policy governs this legacy landing-zone entity.
        "tickets" | "ticket" => Ok("customer"),
        "invoices" | "invoice" => Ok("invoice"),
        "inventory" => Ok("inventory"),
        "gl_accounts" | "gl_account" => Ok("gl_account"),
        "gl_entries" | "gl_entry" => Ok("gl_entry"),
        _ => Err(bad_request(
            "unsupported entity_kind for enterprise-context policy",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn tickets_resolve_to_the_customer_data_policy_scope() {
        assert_eq!(singular_entity_kind("tickets").unwrap(), "customer");
    }

    async fn seed_snapshot(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let source_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_business_sources (company_id, source_kind, name) VALUES ($1, 'erp', 'SAP') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed source");
        let snapshot_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_business_source_snapshots
                (company_id, source_id, snapshot_key, content_digest, captured_at)
             VALUES ($1,$2,'sap-fi-2026-09-18',$3,now()) RETURNING id",
        )
        .bind(company_id)
        .bind(source_id)
        .bind(DIGEST)
        .fetch_one(pool)
        .await
        .expect("seed snapshot");
        (company_id, snapshot_id)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshots_are_immutable_and_tenant_bound(pool: PgPool) {
        let (company_id, snapshot_id) = seed_snapshot(&pool, "enterprise-context-snapshot").await;
        let mutation = sqlx::query(
            "UPDATE company_business_source_snapshots SET snapshot_key='rewritten' WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(snapshot_id)
        .execute(&pool)
        .await;
        assert!(mutation.is_err(), "the source snapshot must be append-only");

        let other_company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('enterprise-context-other', 'Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed other company");
        let cross_tenant_lineage = sqlx::query(
            "INSERT INTO company_business_lineage_records
                (company_id, source_snapshot_id, target_kind, target_key, transform_ref, output_digest)
             VALUES ($1,$2,'invoice','invoice-1','test-transform',$3)",
        )
        .bind(other_company_id)
        .bind(snapshot_id)
        .bind(DIGEST)
        .execute(&pool)
        .await;
        assert!(
            cross_tenant_lineage.is_err(),
            "lineage cannot bind another company's source snapshot"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_deny_policy_blocks_the_business_data_read_surface(pool: PgPool) {
        let (company_id, _) = seed_snapshot(&pool, "enterprise-context-policy").await;
        let policy_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_business_data_policy_versions
                (company_id, scope_kind, purpose, effect, owner, rationale, version)
             VALUES ($1,'invoice','operations','deny','finance','not approved for operations',1)
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed deny policy");
        sqlx::query(
            "INSERT INTO company_business_data_policy_heads (company_id, scope_kind, purpose, policy_id)
             VALUES ($1,'invoice','operations',$2)",
        )
        .bind(company_id)
        .bind(policy_id)
        .execute(&pool)
        .await
        .expect("set policy head");

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("tenant context");
        let refusal = ensure_entity_read_permitted_tx(&mut tx, company_id, "invoices")
            .await
            .expect_err("an active deny must reject the entity read");
        assert_eq!(refusal.0, StatusCode::FORBIDDEN);
    }
}
