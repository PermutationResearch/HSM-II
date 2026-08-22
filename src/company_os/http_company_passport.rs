//! Durable Company Passport sessions, evidence extraction, and commissioning receipts.
//!
//! These routes sit behind the authenticated Company Console proxy. Sessions
//! intentionally precede `company_id`; commissioning later binds the immutable
//! receipt chain to the newly created tenant.

use std::{io::Cursor, path::Path as FilePath};

use axum::{
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;
use zip::ZipArchive;

use crate::console::ConsoleState;

use super::no_db;

const MAX_EVIDENCE_BYTES: usize = 5 * 1024 * 1024;
const MAX_EXTRACTED_TEXT_BYTES: usize = 2 * 1024 * 1024;
const ZERO_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/passports", post(create_passport))
        .route(
            "/api/company/passports/industry-packs",
            get(list_industry_packs),
        )
        .route(
            "/api/company/passports/:session_id",
            get(get_passport).patch(update_passport),
        )
        .route(
            "/api/company/passports/:session_id/evidence",
            post(upload_evidence),
        )
        .route(
            "/api/company/passports/:session_id/evidence/:evidence_id",
            axum::routing::delete(delete_evidence),
        )
        .route(
            "/api/company/passports/:session_id/receipts",
            get(list_receipts),
        )
        .layer(DefaultBodyLimit::max(MAX_EVIDENCE_BYTES + 512 * 1024))
}

#[derive(Debug, Deserialize)]
struct CreatePassportBody {
    #[serde(default)]
    session: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct UpdatePassportBody {
    version: i64,
    session: Value,
}

#[derive(Debug, Deserialize)]
struct VersionBody {
    version: i64,
}

async fn list_industry_packs() -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    serde_json::from_str(include_str!(
        "../../config/company-passport-industry-packs.v1.json"
    ))
    .map(Json)
    .map_err(internal_error)
}

async fn create_passport(
    State(st): State<ConsoleState>,
    Json(body): Json<CreatePassportBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let session = body.session.unwrap_or_else(|| json!({}));
    let fields = PassportFields::from_value(&session)?;
    let mut tx = pool.begin().await.map_err(internal_error)?;
    let session_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_passport_sessions(
               mode, current_stage, identity, operating_notes, decisions, draft,
               authority_confirmed, change_set_confirmed, source_freshness,
               industry_pack_id, industry_pack_version
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
           RETURNING id"#,
    )
    .bind(&fields.mode)
    .bind(&fields.current_stage)
    .bind(&fields.identity)
    .bind(&fields.operating_notes)
    .bind(&fields.decisions)
    .bind(&fields.draft)
    .bind(fields.authority_confirmed)
    .bind(fields.change_set_confirmed)
    .bind(&fields.source_freshness)
    .bind(&fields.industry_pack_id)
    .bind(fields.industry_pack_version)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal_error)?;
    append_receipt(
        &mut tx,
        session_id,
        "session_created",
        "ok",
        json!({ "mode": fields.mode, "stage": fields.current_stage }),
    )
    .await?;
    tx.commit().await.map_err(internal_error)?;
    let value = load_passport(pool, session_id).await?;
    Ok((StatusCode::CREATED, Json(value)))
}

async fn get_passport(
    State(st): State<ConsoleState>,
    Path(session_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    load_passport(pool, session_id).await.map(Json)
}

async fn update_passport(
    State(st): State<ConsoleState>,
    Path(session_id): Path<Uuid>,
    Json(body): Json<UpdatePassportBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let fields = PassportFields::from_value(&body.session)?;
    let mut tx = pool.begin().await.map_err(internal_error)?;
    let updated = sqlx::query(
        r#"UPDATE company_passport_sessions
           SET version=version+1, mode=$3, current_stage=$4, identity=$5,
               operating_notes=$6, decisions=$7, draft=$8,
               authority_confirmed=$9, change_set_confirmed=$10,
               source_freshness=$11, industry_pack_id=$12,
               industry_pack_version=$13, updated_at=now()
           WHERE id=$1 AND version=$2 AND status IN ('draft','ready')
           RETURNING version"#,
    )
    .bind(session_id)
    .bind(body.version)
    .bind(&fields.mode)
    .bind(&fields.current_stage)
    .bind(&fields.identity)
    .bind(&fields.operating_notes)
    .bind(&fields.decisions)
    .bind(&fields.draft)
    .bind(fields.authority_confirmed)
    .bind(fields.change_set_confirmed)
    .bind(&fields.source_freshness)
    .bind(&fields.industry_pack_id)
    .bind(fields.industry_pack_version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal_error)?;

    if updated.is_none() {
        tx.rollback().await.ok();
        let current = load_passport(pool, session_id).await?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "passport_version_conflict",
                "message": "This Passport was updated elsewhere. Review the current server copy before saving again.",
                "current": current
            })),
        ));
    }
    append_receipt(
        &mut tx,
        session_id,
        "session_updated",
        "ok",
        json!({ "from_version": body.version, "stage": fields.current_stage }),
    )
    .await?;
    tx.commit().await.map_err(internal_error)?;
    load_passport(pool, session_id).await.map(Json)
}

async fn upload_evidence(
    State(st): State<ConsoleState>,
    Path(session_id): Path<Uuid>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut upload: Option<(String, String, Vec<u8>)> = None;
    let mut expected_version = None;
    while let Some(field) = multipart.next_field().await.map_err(bad_request)? {
        if field.name() == Some("version") {
            expected_version = field.text().await.map_err(bad_request)?.parse::<i64>().ok();
            continue;
        }
        if field.name() == Some("file") {
            let raw_name = field
                .file_name()
                .map(str::to_owned)
                .ok_or_else(|| bad_request("file name required"))?;
            let media_type = field
                .content_type()
                .unwrap_or("application/octet-stream")
                .to_ascii_lowercase();
            let bytes = field.bytes().await.map_err(bad_request)?.to_vec();
            upload = Some((raw_name, media_type, bytes));
        }
    }
    let expected_version = expected_version.ok_or_else(|| bad_request("version field required"))?;
    let (raw_name, media_type, bytes) = upload.ok_or_else(|| bad_request("file field required"))?;
    let current_version = sqlx::query_scalar::<_, i64>(
        "SELECT version FROM company_passport_sessions WHERE id=$1 AND status IN ('draft','ready')",
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await
    .map_err(internal_error)?
    .ok_or_else(|| not_found("Passport session not found or no longer editable"))?;
    if current_version != expected_version {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "passport_version_conflict", "currentVersion": current_version }),
            ),
        ));
    }

    if bytes.is_empty() || bytes.len() > MAX_EVIDENCE_BYTES {
        return Err(bad_request("file must be between 1 byte and 5 MB"));
    }
    let file_name = safe_file_name(&raw_name)?;
    let extension = FilePath::new(&file_name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    validate_evidence(&extension, &media_type, &bytes)?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));

    let extraction_bytes = bytes.clone();
    let extraction_extension = extension.clone();
    let extraction = tokio::task::spawn_blocking(move || {
        extract_evidence(&extraction_bytes, &extraction_extension)
    })
    .await
    .map_err(|_| internal_error("evidence extraction worker failed"))?;

    let (status, engine, extracted_text, failure_code) = match extraction {
        Ok((text, engine)) => (
            "extracted",
            Some(engine),
            Some(limit_text(text, MAX_EXTRACTED_TEXT_BYTES)),
            None,
        ),
        Err(code) => ("failed", None, None, Some(code)),
    };

    let mut tx = pool.begin().await.map_err(internal_error)?;
    // Evidence rows are immutable. Resolve duplicate content with
    // INSERT-or-SELECT so the runtime role never needs UPDATE privilege.
    let inserted_evidence_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_passport_evidence(
               session_id, file_name, media_type, extension, byte_size, sha256,
               content, extraction_status, extraction_engine, extracted_text,
               failure_code, extracted_at
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,now())
           ON CONFLICT(session_id, sha256) DO NOTHING
           RETURNING id"#,
    )
    .bind(session_id)
    .bind(&file_name)
    .bind(&media_type)
    .bind(&extension)
    .bind(bytes.len() as i32)
    .bind(&sha256)
    .bind(bytes.as_slice())
    .bind(status)
    .bind(&engine)
    .bind(&extracted_text)
    .bind(&failure_code)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal_error)?;
    let evidence_id = match inserted_evidence_id {
        Some(id) => id,
        None => sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM company_passport_evidence WHERE session_id=$1 AND sha256=$2",
        )
        .bind(session_id)
        .bind(&sha256)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal_error)?,
    };
    let new_version: i64 = sqlx::query_scalar(
        "UPDATE company_passport_sessions SET version=version+1, updated_at=now() WHERE id=$1 AND version=$2 RETURNING version",
    )
    .bind(session_id)
    .bind(expected_version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal_error)?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({ "error": "passport_version_conflict" })),
        )
    })?;
    append_receipt(
        &mut tx,
        session_id,
        if status == "extracted" {
            "evidence_extracted"
        } else {
            "evidence_failed"
        },
        if status == "extracted" {
            "ok"
        } else {
            "failed"
        },
        json!({
            "evidence_id": evidence_id,
            "file_name": file_name,
            "byte_size": bytes.len(),
            "sha256": sha256,
            "engine": engine,
            "failure_code": failure_code
        }),
    )
    .await?;
    tx.commit().await.map_err(internal_error)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "evidence": {
                "id": evidence_id,
                "name": file_name,
                "size": bytes.len(),
                "kind": media_type,
                "sha256": sha256,
                "status": status,
                "engine": engine,
                "failureCode": failure_code,
                "extractedText": extracted_text
            },
            "version": new_version
        })),
    ))
}

async fn delete_evidence(
    State(st): State<ConsoleState>,
    Path((session_id, evidence_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<VersionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(internal_error)?;
    let locked_version = sqlx::query_scalar::<_, i64>(
        r#"SELECT version FROM company_passport_sessions
           WHERE id=$1 AND status IN ('draft','ready') FOR UPDATE"#,
    )
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal_error)?
    .ok_or_else(|| not_found("Passport session not found or no longer editable"))?;
    if locked_version != body.version {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "passport_version_conflict", "currentVersion": locked_version })),
        ));
    }
    let removed = sqlx::query(
        r#"DELETE FROM company_passport_evidence
           WHERE id=$1 AND session_id=$2 RETURNING file_name, sha256, byte_size"#,
    )
    .bind(evidence_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal_error)?
    .ok_or_else(|| not_found("Evidence item not found"))?;
    let new_version: i64 = sqlx::query_scalar(
        "UPDATE company_passport_sessions SET version=version+1, updated_at=now() WHERE id=$1 RETURNING version",
    )
    .bind(session_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal_error)?;
    append_receipt(
        &mut tx,
        session_id,
        "evidence_removed",
        "ok",
        json!({
            "evidence_id": evidence_id,
            "file_name": removed.get::<String, _>("file_name"),
            "sha256": removed.get::<String, _>("sha256"),
            "byte_size": removed.get::<i32, _>("byte_size")
        }),
    )
    .await?;
    tx.commit().await.map_err(internal_error)?;
    Ok(Json(json!({ "deleted": true, "version": new_version })))
}

async fn list_receipts(
    State(st): State<ConsoleState>,
    Path(session_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query(
        r#"SELECT id, sequence, kind, outcome, payload, previous_hash, receipt_hash, created_at
           FROM company_passport_receipts WHERE session_id=$1 ORDER BY sequence"#,
    )
    .bind(session_id)
    .fetch_all(pool)
    .await
    .map_err(internal_error)?;
    let receipts: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "sequence": row.get::<i64, _>("sequence"),
                "kind": row.get::<String, _>("kind"),
                "outcome": row.get::<String, _>("outcome"),
                "payload": row.get::<Value, _>("payload"),
                "previousHash": row.get::<String, _>("previous_hash"),
                "receiptHash": row.get::<String, _>("receipt_hash"),
                "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at")
            })
        })
        .collect();
    Ok(Json(json!({ "receipts": receipts })))
}

struct PassportFields {
    mode: String,
    current_stage: String,
    identity: Value,
    operating_notes: String,
    decisions: Value,
    draft: Option<Value>,
    authority_confirmed: bool,
    change_set_confirmed: bool,
    source_freshness: Value,
    industry_pack_id: Option<String>,
    industry_pack_version: Option<i32>,
}

impl PassportFields {
    fn from_value(value: &Value) -> Result<Self, (StatusCode, Json<Value>)> {
        let object = value
            .as_object()
            .ok_or_else(|| bad_request("session must be a JSON object"))?;
        let mode = string_field(object.get("mode"), "self_serve", 32)?;
        if !matches!(mode.as_str(), "self_serve" | "assisted" | "import") {
            return Err(bad_request("unsupported Passport mode"));
        }
        let current_stage = string_field(object.get("currentStage"), "identity", 32)?;
        if !matches!(
            current_stage.as_str(),
            "identity" | "evidence" | "operating" | "controls" | "verify"
        ) {
            return Err(bad_request("unsupported Passport stage"));
        }
        let identity = object.get("identity").cloned().unwrap_or_else(|| json!({}));
        let decisions = object
            .get("decisions")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let source_freshness = object
            .get("sourceFreshness")
            .cloned()
            .unwrap_or_else(|| json!([]));
        if !identity.is_object() || !decisions.is_object() || !source_freshness.is_array() {
            return Err(bad_request(
                "identity/decisions/sources have an invalid shape",
            ));
        }
        let operating_notes = string_field(object.get("operatingNotes"), "", 200_000)?;
        Ok(Self {
            mode,
            current_stage,
            identity,
            operating_notes,
            decisions,
            draft: object.get("draft").filter(|v| !v.is_null()).cloned(),
            authority_confirmed: object
                .get("authorityConfirmed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            change_set_confirmed: object
                .get("changeSetConfirmed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            source_freshness,
            industry_pack_id: object
                .get("industryPackId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            industry_pack_version: object
                .get("industryPackVersion")
                .and_then(Value::as_i64)
                .and_then(|value| i32::try_from(value).ok()),
        })
    }
}

async fn load_passport(
    pool: &sqlx::PgPool,
    session_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let row = sqlx::query(
        r#"SELECT id, version, status, mode, current_stage, identity,
                  operating_notes, decisions, draft, authority_confirmed,
                  change_set_confirmed, source_freshness, industry_pack_id,
                  industry_pack_version, company_id, created_at, updated_at,
                  commissioned_at
           FROM company_passport_sessions WHERE id=$1"#,
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await
    .map_err(internal_error)?
    .ok_or_else(|| not_found("Passport session not found"))?;
    let evidence_rows = sqlx::query(
        r#"SELECT id, file_name, media_type, byte_size, sha256,
                  extraction_status, extraction_engine, extracted_text,
                  failure_code, created_at
           FROM company_passport_evidence WHERE session_id=$1 ORDER BY created_at"#,
    )
    .bind(session_id)
    .fetch_all(pool)
    .await
    .map_err(internal_error)?;
    let mut extracted_parts = Vec::new();
    let evidence: Vec<Value> = evidence_rows
        .into_iter()
        .map(|evidence| {
            let text: Option<String> = evidence.get("extracted_text");
            if let Some(ref value) = text {
                extracted_parts.push(value.clone());
            }
            json!({
                "id": evidence.get::<Uuid, _>("id"),
                "name": evidence.get::<String, _>("file_name"),
                "size": evidence.get::<i32, _>("byte_size"),
                "kind": evidence.get::<String, _>("media_type"),
                "sha256": evidence.get::<String, _>("sha256"),
                "status": evidence.get::<String, _>("extraction_status"),
                "engine": evidence.get::<Option<String>, _>("extraction_engine"),
                "failureCode": evidence.get::<Option<String>, _>("failure_code"),
                "createdAt": evidence.get::<chrono::DateTime<chrono::Utc>, _>("created_at")
            })
        })
        .collect();
    Ok(json!({
        "id": row.get::<Uuid, _>("id"),
        "version": row.get::<i64, _>("version"),
        "status": row.get::<String, _>("status"),
        "session": {
            "mode": row.get::<String, _>("mode"),
            "currentStage": row.get::<String, _>("current_stage"),
            "identity": row.get::<Value, _>("identity"),
            "operatingNotes": row.get::<String, _>("operating_notes"),
            "evidence": evidence,
            "extractedText": extracted_parts.join("\n\n"),
            "draft": row.get::<Option<Value>, _>("draft"),
            "decisions": row.get::<Value, _>("decisions"),
            "authorityConfirmed": row.get::<bool, _>("authority_confirmed"),
            "changeSetConfirmed": row.get::<bool, _>("change_set_confirmed"),
            "sourceFreshness": row.get::<Value, _>("source_freshness"),
            "industryPackId": row.get::<Option<String>, _>("industry_pack_id"),
            "industryPackVersion": row.get::<Option<i32>, _>("industry_pack_version")
        },
        "companyId": row.get::<Option<Uuid>, _>("company_id"),
        "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
        "updatedAt": row.get::<chrono::DateTime<chrono::Utc>, _>("updated_at"),
        "commissionedAt": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("commissioned_at")
    }))
}

pub(super) async fn append_receipt(
    tx: &mut Transaction<'_, Postgres>,
    session_id: Uuid,
    kind: &str,
    outcome: &str,
    payload: Value,
) -> Result<String, (StatusCode, Json<Value>)> {
    // Serialize every append through the mutable parent row. Locking a receipt
    // with FOR UPDATE would require granting UPDATE on the append-only receipt
    // table even though updates are forbidden by its trigger.
    let session_exists = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM company_passport_sessions WHERE id=$1 FOR UPDATE",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal_error)?
    .is_some();
    if !session_exists {
        return Err(not_found("Passport session not found"));
    }
    let previous = sqlx::query(
        r#"SELECT sequence, receipt_hash FROM company_passport_receipts
           WHERE session_id=$1 ORDER BY sequence DESC LIMIT 1"#,
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal_error)?;
    let (sequence, previous_hash) = previous
        .map(|row| {
            (
                row.get::<i64, _>("sequence") + 1,
                row.get::<String, _>("receipt_hash"),
            )
        })
        .unwrap_or_else(|| (1, ZERO_HASH.to_string()));
    let canonical_payload = serde_json::to_string(&payload).map_err(internal_error)?;
    let material =
        format!("{previous_hash}|{session_id}|{sequence}|{kind}|{outcome}|{canonical_payload}");
    let receipt_hash = format!("{:x}", Sha256::digest(material.as_bytes()));
    sqlx::query(
        r#"INSERT INTO company_passport_receipts(
               session_id, sequence, kind, outcome, payload, previous_hash, receipt_hash
           ) VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
    )
    .bind(session_id)
    .bind(sequence)
    .bind(kind)
    .bind(outcome)
    .bind(payload)
    .bind(previous_hash)
    .bind(&receipt_hash)
    .execute(&mut **tx)
    .await
    .map_err(internal_error)?;
    Ok(receipt_hash)
}

fn safe_file_name(raw: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let name = FilePath::new(raw)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .trim();
    if name.is_empty() || name.len() > 255 || name.chars().any(char::is_control) {
        return Err(bad_request("invalid evidence file name"));
    }
    Ok(name.to_string())
}

fn validate_evidence(
    extension: &str,
    media_type: &str,
    bytes: &[u8],
) -> Result<(), (StatusCode, Json<Value>)> {
    let allowed_media = match extension {
        "txt" => ["text/plain", "application/octet-stream"].as_slice(),
        "csv" => [
            "text/csv",
            "text/plain",
            "application/vnd.ms-excel",
            "application/octet-stream",
        ]
        .as_slice(),
        "pdf" => ["application/pdf", "application/octet-stream"].as_slice(),
        "docx" => [
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/zip",
            "application/octet-stream",
        ]
        .as_slice(),
        "xlsx" => [
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "application/zip",
            "application/octet-stream",
        ]
        .as_slice(),
        _ => {
            return Err(bad_request(
                "supported evidence types are TXT, CSV, PDF, DOCX, and XLSX",
            ))
        }
    };
    if !allowed_media.contains(&media_type) {
        return Err(bad_request("file extension and media type do not match"));
    }
    match extension {
        "txt" | "csv" => {
            if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
                return Err(bad_request(
                    "text evidence must be valid UTF-8 and contain no binary data",
                ));
            }
        }
        "pdf" if !bytes.starts_with(b"%PDF-") => {
            return Err(bad_request("invalid PDF signature"));
        }
        "docx" | "xlsx" => validate_openxml(extension, bytes)?,
        _ => {}
    }
    Ok(())
}

fn validate_openxml(extension: &str, bytes: &[u8]) -> Result<(), (StatusCode, Json<Value>)> {
    if !bytes.starts_with(b"PK") {
        return Err(bad_request("invalid Office Open XML signature"));
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| bad_request("invalid Office Open XML archive"))?;
    let required_prefix = if extension == "docx" { "word/" } else { "xl/" };
    if archive.len() > 2_048 {
        return Err(bad_request("Office archive contains too many entries"));
    }
    let mut total_uncompressed = 0u64;
    let mut has_content_types = false;
    let mut has_required_part = false;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| bad_request("invalid Office Open XML entry"))?;
        if entry.enclosed_name().is_none() {
            return Err(bad_request("Office archive contains an unsafe path"));
        }
        total_uncompressed = total_uncompressed
            .checked_add(entry.size())
            .ok_or_else(|| bad_request("Office archive size overflow"))?;
        if total_uncompressed > 32 * 1024 * 1024 {
            return Err(bad_request("Office archive expands beyond 32 MB"));
        }
        has_content_types |= entry.name() == "[Content_Types].xml";
        has_required_part |= entry.name().starts_with(required_prefix);
    }
    if !has_content_types || !has_required_part {
        return Err(bad_request(
            "file contents do not match the Office extension",
        ));
    }
    Ok(())
}

fn extract_evidence(bytes: &[u8], extension: &str) -> Result<(String, String), String> {
    if matches!(extension, "txt" | "csv") {
        return std::str::from_utf8(bytes)
            .map(|text| (text.to_string(), "utf8".to_string()))
            .map_err(|_| "invalid_utf8".to_string());
    }
    super::document_parse::extract_document_bytes(bytes, extension)
        .map(|result| (result.text, format!("{:?}", result.engine).to_ascii_lowercase()))
        .map_err(|error| {
            tracing::warn!(target: "company_os", extension, %error, "Passport evidence extraction failed");
            "parser_unavailable_or_failed".to_string()
        })
}

fn limit_text(mut text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn string_field(
    value: Option<&Value>,
    default: &str,
    max_len: usize,
) -> Result<String, (StatusCode, Json<Value>)> {
    let value = value.and_then(Value::as_str).unwrap_or(default).trim();
    if value.len() > max_len {
        return Err(bad_request("Passport text field exceeds its limit"));
    }
    Ok(value.to_string())
}

fn bad_request(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": error.to_string() })),
    )
}

fn not_found(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": error.to_string() })),
    )
}

fn internal_error(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_rejects_mismatched_and_binary_text() {
        assert!(validate_evidence("pdf", "application/pdf", b"not a pdf").is_err());
        assert!(validate_evidence("txt", "text/plain", b"a\0b").is_err());
        assert!(validate_evidence("exe", "application/octet-stream", b"MZ").is_err());
    }

    #[test]
    fn text_limit_preserves_utf8_boundaries() {
        assert_eq!(limit_text("ééé".to_string(), 5), "éé");
    }

    #[test]
    fn passport_fields_fail_closed_on_invalid_modes_and_shapes() {
        assert!(PassportFields::from_value(&json!({ "mode": "root" })).is_err());
        assert!(PassportFields::from_value(&json!({ "identity": [] })).is_err());
        assert!(PassportFields::from_value(&json!({ "sourceFreshness": {} })).is_err());
    }
}
