//! Bounded exact bytes retained atomically with an asserted property snapshot.
//!
//! Application hashing checks the caller's documentary digest. PostgreSQL hashes
//! the stored bytes independently; immutable generated metadata is the read-only
//! admission proof. Business interpretation remains asserted and human-reviewed.

use axum::{http::StatusCode, Json};
use base64::Engine as _;
use company_os_governed_compiler::property::{validate_evidence, PropertyEvidence};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

type HttpError = (StatusCode, Json<Value>);

pub(super) const MAX_REQUEST_BYTES: usize = 12 * 1024 * 1024;
const MAX_DOCUMENTS: usize = 500;
const MAX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const VERSION: &str = "company_os.retained_document_bindings.v1";
pub(super) const INTEGRITY: &str = "server_hashed_immutable_bytes";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RetainedDocumentInput {
    document_id: String,
    content_base64: String,
}

pub(super) struct PreparedDocument {
    document_id: String,
    content: Vec<u8>,
    digest: String,
}

#[derive(Debug, Serialize)]
pub(super) struct DocumentBindings {
    version: &'static str,
    documents: Vec<DocumentBinding>,
}

#[derive(Debug, Serialize)]
struct DocumentBinding {
    document_id: String,
    retained_document_id: Uuid,
    digest: String,
    byte_length: u64,
}

pub(super) fn refusal(code: &str, status: StatusCode, message: &str) -> HttpError {
    (
        status,
        Json(json!({"error": message, "code": code, "reason_code": code})),
    )
}

fn invalid(code: &str, message: &str) -> HttpError {
    refusal(code, StatusCode::BAD_REQUEST, message)
}

pub(super) fn invalid_request(status: StatusCode) -> HttpError {
    refusal(
        "invalid_snapshot_request",
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            status
        } else {
            StatusCode::BAD_REQUEST
        },
        "a valid source snapshot request with strict retained document fields is required",
    )
}

fn too_large() -> HttpError {
    refusal(
        "retained_document_too_large",
        StatusCode::PAYLOAD_TOO_LARGE,
        "retained documents exceed the 2 MiB per-document or 8 MiB combined byte limit",
    )
}

pub(super) fn validate_capture_time(
    captured_at: Option<&chrono::DateTime<chrono::Utc>>,
) -> Result<(), HttpError> {
    if captured_at.is_some_and(|time| *time > chrono::Utc::now()) {
        return Err(refusal(
            "source_snapshot_future",
            StatusCode::UNPROCESSABLE_ENTITY,
            "retained document intake cannot declare a future snapshot capture time",
        ));
    }
    Ok(())
}

pub(super) fn prepare(
    manifest: Option<&Value>,
    documents: Vec<RetainedDocumentInput>,
) -> Result<Vec<PreparedDocument>, HttpError> {
    if documents.is_empty() || documents.len() > MAX_DOCUMENTS {
        return Err(invalid(
            "retained_document_count_invalid",
            "one to 500 exact retained documents are required",
        ));
    }
    let property = manifest
        .and_then(|manifest| manifest.get("property_evidence"))
        .filter(|property| property.is_object())
        .ok_or_else(|| {
            invalid(
                "property_evidence_missing",
                "retained documents require a typed property_evidence manifest",
            )
        })?;
    let evidence: PropertyEvidence = serde_json::from_value(property.clone()).map_err(|_| {
        invalid(
            "property_evidence_invalid",
            "the property_evidence manifest does not match the supported typed documentary model",
        )
    })?;
    validate_evidence(&evidence).map_err(|error| invalid(error.code(), &error.to_string()))?;
    let expected: BTreeMap<_, _> = evidence
        .documents
        .iter()
        .map(|document| (document.document_id.as_str(), document.digest.as_str()))
        .collect();
    let mut seen = BTreeSet::new();
    let mut encoded_total = 0usize;
    // Reject encoded sizes before allocating decoded payloads. Per-document
    // padding can add at most four encoded bytes to the combined calculation.
    for document in &documents {
        if !seen.insert(document.document_id.as_str()) {
            return Err(invalid(
                "retained_document_duplicate",
                "each retained document ID must occur exactly once",
            ));
        }
        if !expected.contains_key(document.document_id.as_str()) {
            return Err(invalid(
                "retained_document_unknown",
                "retained document IDs must exactly match the property manifest",
            ));
        }
        encoded_total += document.content_base64.len();
        if document.content_base64.len() > MAX_DOCUMENT_BYTES.div_ceil(3) * 4 {
            return Err(too_large());
        }
    }
    if encoded_total > MAX_TOTAL_BYTES.div_ceil(3) * 4 + documents.len() * 4 {
        return Err(too_large());
    }
    if seen.len() != expected.len() {
        return Err(invalid(
            "retained_document_missing",
            "all property manifest documents must have retained exact bytes",
        ));
    }
    let mut total = 0usize;
    let mut prepared = Vec::with_capacity(documents.len());
    for document in documents {
        let content = base64::engine::general_purpose::STANDARD
            .decode(&document.content_base64)
            .map_err(|_| {
                invalid(
                    "retained_document_base64_invalid",
                    "retained document content must be valid standard base64",
                )
            })?;
        total += content.len();
        if content.is_empty() {
            return Err(invalid(
                "retained_document_empty",
                "retained document content must contain exact nonempty bytes",
            ));
        }
        if content.len() > MAX_DOCUMENT_BYTES || total > MAX_TOTAL_BYTES {
            return Err(too_large());
        }
        let digest = format!("sha256:{:x}", Sha256::digest(&content));
        if expected.get(document.document_id.as_str()).copied() != Some(digest.as_str()) {
            return Err(invalid(
                "retained_document_digest_mismatch",
                "retained bytes do not match the corresponding property document digest",
            ));
        }
        prepared.push(PreparedDocument {
            document_id: document.document_id,
            content,
            digest,
        });
    }
    prepared.sort_by(|left, right| left.document_id.cmp(&right.document_id));
    Ok(prepared)
}

pub(super) async fn insert_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    snapshot_id: Uuid,
    documents: Vec<PreparedDocument>,
) -> Result<DocumentBindings, HttpError> {
    let mut bindings = Vec::with_capacity(documents.len());
    for document in documents {
        let (id, digest, byte_length): (Uuid, String, i32) = sqlx::query_as(
            r#"INSERT INTO company_business_retained_documents(company_id,snapshot_id,document_id,content)
               VALUES($1,$2,$3,$4) RETURNING id,content_digest,byte_length"#,
        )
        .bind(company_id)
        .bind(snapshot_id)
        .bind(&document.document_id)
        .bind(&document.content)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| {
            tracing::warn!(
                %company_id,
                %snapshot_id,
                database_code = ?error.as_database_error().and_then(|error| error.code()).map(|code| code.into_owned()),
                "retained document storage failed"
            );
            refusal(
                "retained_document_storage_failed",
                StatusCode::INTERNAL_SERVER_ERROR,
                "retained document bytes could not be stored",
            )
        })?;
        if digest != document.digest || byte_length as usize != document.content.len() {
            return Err(refusal(
                "retained_document_storage_integrity_failed",
                StatusCode::INTERNAL_SERVER_ERROR,
                "stored generated document integrity metadata does not match admitted bytes",
            ));
        }
        bindings.push(DocumentBinding {
            document_id: document.document_id,
            retained_document_id: id,
            digest,
            byte_length: byte_length as u64,
        });
    }
    Ok(DocumentBindings {
        version: VERSION,
        documents: bindings,
    })
}

pub(super) async fn record_refusal(
    state: &crate::console::ConsoleState,
    company_id: Uuid,
    actor: &str,
    result: &Result<Json<Value>, HttpError>,
) {
    if let Err((status, Json(body))) = result {
        if status.is_client_error() {
            crate::company_os::http_worker::record_governance_refusal(
                state,
                company_id,
                actor,
                "tool_admission_refused",
                "business_source_snapshot",
                "retained_document_ingestion".into(),
                *status,
                body,
            )
            .await;
        }
    }
}
