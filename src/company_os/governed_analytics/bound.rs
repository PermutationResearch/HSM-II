//! Admission over immutable server-hashed document bytes and explicit snapshot age rules.

use super::{evidence, policy};
use axum::{http::StatusCode, Json};
use chrono::{DateTime, Utc};
use company_os_governed_compiler::property::{self, bound as contract};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

type HttpError = (StatusCode, Json<Value>);

#[derive(FromRow)]
struct RetainedRow {
    document_id: String,
    retained_document_id: Uuid,
    digest: String,
    byte_length: i32,
}

pub(super) struct BoundEvidence {
    pub evidence: property::PropertyEvidence,
    pub bindings: contract::DocumentBindings,
    pub captured_at: DateTime<Utc>,
}

fn refusal(error: company_os_governed_compiler::CompileError) -> HttpError {
    let status = if matches!(
        error.code(),
        "source_snapshot_stale" | "source_snapshot_future"
    ) {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::BAD_REQUEST
    };
    policy::refusal(error.code(), status, &error.to_string())
}

pub(super) async fn load_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &contract::BoundCompileRequest,
) -> Result<BoundEvidence, HttpError> {
    let snapshot = evidence::property_snapshot_unaged_tx(
        tx,
        request.context.company_id,
        request.context.source_id,
        request.query.snapshot_id,
    )
    .await?;
    let evidence = serde_json::from_value(snapshot.evidence).map_err(|_| {
        policy::refusal(
            "property_evidence_invalid",
            StatusCode::BAD_REQUEST,
            "the pinned property evidence manifest is invalid",
        )
    })?;
    contract::validate_snapshot_for_query(
        request,
        &evidence,
        &snapshot.captured_at.to_rfc3339(),
        &Utc::now().to_rfc3339(),
    )
    .map_err(refusal)?;
    // These columns are generated from retained BYTEA on insertion. The table
    // is append-only and its bytes cannot be updated by runtime/read-only roles.
    // Admission checks that durable proof, never a caller-supplied verified flag.
    let rows: Vec<RetainedRow> = sqlx::query_as(
        "SELECT document_id,id AS retained_document_id,content_digest AS digest,byte_length FROM company_business_retained_documents WHERE company_id=$1 AND snapshot_id=$2 ORDER BY document_id LIMIT 501",
    )
    .bind(request.context.company_id)
    .bind(request.query.snapshot_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("retained property document bindings", error))?;
    let bindings = serde_json::from_value(json!({
        "version":contract::BINDINGS_VERSION,
        "documents":rows.iter().map(|row| json!({
            "document_id":row.document_id,"retained_document_id":row.retained_document_id,
            "digest":row.digest,"byte_length":row.byte_length
        })).collect::<Vec<_>>()
    }))
    .map_err(|_| {
        policy::refusal(
            "retained_document_bindings_invalid",
            StatusCode::CONFLICT,
            "stored retained-document metadata is invalid",
        )
    })?;
    contract::validate_document_bindings(&evidence, &bindings).map_err(refusal)?;
    Ok(BoundEvidence {
        evidence,
        bindings,
        captured_at: snapshot.captured_at,
    })
}

pub(super) async fn validate_rows_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &contract::BoundCompileRequest,
    rows: &[Value],
) -> Result<(), HttpError> {
    let source = load_tx(tx, request).await?;
    contract::validate_row_freshness(
        request,
        rows,
        &source.captured_at.to_rfc3339(),
        &Utc::now().to_rfc3339(),
    )
    .map_err(refusal)
}

pub(super) async fn integrity_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &contract::BoundCompileRequest,
) -> Result<Value, HttpError> {
    let source = load_tx(tx, request).await?;
    Ok(json!({
        "status":"retained_document_bytes_verified",
        "verification":"immutable_database_generated_sha256",
        "source_snapshot_id":request.query.snapshot_id,
        "source_captured_at":source.captured_at,
        "document_count":source.bindings.documents.len(),
        "freshness":request.query.freshness,
        "business_claims":"asserted",
        "scope":"exact retained bytes match all declared document digests; extraction and source authenticity require separate review"
    }))
}
