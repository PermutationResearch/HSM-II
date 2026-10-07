//! Postgres system of record for company records synced from external sources.
//!
//! Obligations, invoices, conversation cases and deals were held only in the
//! out-of-repo MailOps SQLite. A source system now pushes each record here:
//!
//! - `PUT /api/company/companies/:company_id/external-records/:kind/:external_ref`
//!   upserts one record under `company_os:tasks` with handler-owned admission.
//!   The source reports a monotonic `source_version`: a newer version updates
//!   the row, an older or equal version is a no-op when its content is
//!   identical and a `409` otherwise. `deleted: true` tombstones the row
//!   (`deleted_at`); rows are never hard-deleted on this path.
//! - `GET /api/company/companies/:company_id/external-records` lists records
//!   (keyset paging by id) for an authenticated company-agent principal.
//! - `GET /api/company/companies/:company_id/external-records/obligations/at-risk`
//!   lists open obligations that are overdue or due within `within_days`.
//!
//! The typed columns (title, status, counterparty, owner, due_at,
//! amount_cents, currency) are extracted here from well-known payload keys so
//! records can be filtered without parsing JSON in SQL. Every row change is
//! appended to the immutable `company_external_record_events` stream by
//! database triggers (migration 20261001080000), which also journals it.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, put},
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{postgres::PgRow, types::Json as SqlxJson, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

const RECORD_SCHEMA: &str = "hsm.company_os.external_record.v1";
const LIST_SCHEMA: &str = "hsm.company_os.external_record_list.v1";
const AT_RISK_SCHEMA: &str = "hsm.company_os.external_obligations_at_risk.v1";
const SUBJECT_TYPE: &str = "external_record";

/// Record kinds accepted from source systems. Mirrors the table CHECK.
pub(crate) const KINDS: [&str; 4] = ["obligation", "invoice", "case", "deal"];
const EXTERNAL_REF_MAX_CHARS: usize = 200;
const SOURCE_SYSTEM_MAX_CHARS: usize = 64;
const PAYLOAD_MAX_BYTES: usize = 64 * 1024;
const EXTRACTED_TEXT_MAX_CHARS: usize = 512;
const LIST_DEFAULT_LIMIT: i64 = 50;
const LIST_MAX_LIMIT: i64 = 200;
const AT_RISK_DEFAULT_DAYS: i32 = 7;
const AT_RISK_MAX_DAYS: i32 = 365;
const AT_RISK_DEFAULT_LIMIT: i64 = 100;
const AT_RISK_MAX_LIMIT: i64 = 500;

/// Statuses (stored lowercased) that mean an obligation needs no more action.
/// A record with no status is treated as open.
pub(crate) const CLOSED_STATUSES: [&str; 13] = [
    "done",
    "closed",
    "completed",
    "complete",
    "paid",
    "cancelled",
    "canceled",
    "resolved",
    "fulfilled",
    "void",
    "archived",
    "won",
    "lost",
];

type ApiError = (StatusCode, Json<Value>);

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> ApiError {
    (
        status,
        Json(json!({ "error": code, "message": message.into() })),
    )
}

fn db_error(code: &'static str) -> impl Fn(sqlx::Error) -> ApiError {
    move |error_value| {
        let constraint_rejected = error_value
            .as_database_error()
            .and_then(|database| database.code())
            .is_some_and(|sqlstate| sqlstate == "23514");
        if constraint_rejected {
            return error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "external_record_rejected_by_database",
                error_value.to_string(),
            );
        }
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            code,
            error_value.to_string(),
        )
    }
}

// ---------------------------------------------------------------------------
// Validation and typed-column extraction (pure).
// ---------------------------------------------------------------------------

/// Body of the upsert route.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpsertBody {
    source_system: String,
    source_version: i64,
    payload: Value,
    #[serde(default)]
    deleted: bool,
}

/// A validated write for one external record.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExternalRecordWrite {
    pub kind: String,
    pub external_ref: String,
    pub source_system: String,
    pub source_version: i64,
    pub payload: Value,
    pub deleted: bool,
}

/// Typed columns derived from a payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ExtractedFields {
    pub title: Option<String>,
    pub status: Option<String>,
    pub counterparty: Option<String>,
    pub owner: Option<String>,
    pub due_at: Option<DateTime<Utc>>,
    pub amount_cents: Option<i64>,
    pub currency: Option<String>,
}

fn validate_kind(kind: &str) -> Result<(), ApiError> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_kind_invalid",
            format!("kind must be one of {}", KINDS.join(", ")),
        ))
    }
}

/// An identity string is non-empty, bounded, has no surrounding whitespace
/// and no control characters, so two spellings never name one record.
fn validate_identity(
    value: &str,
    max_chars: usize,
    code: &str,
    label: &str,
) -> Result<(), ApiError> {
    let chars = value.chars().count();
    if chars == 0
        || chars > max_chars
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            code,
            format!(
                "{label} must be 1-{max_chars} characters without surrounding whitespace or control characters"
            ),
        ));
    }
    Ok(())
}

fn validate_write(
    kind: &str,
    external_ref: &str,
    body: UpsertBody,
) -> Result<ExternalRecordWrite, ApiError> {
    validate_kind(kind)?;
    validate_identity(
        external_ref,
        EXTERNAL_REF_MAX_CHARS,
        "external_record_ref_invalid",
        "external_ref",
    )?;
    validate_identity(
        &body.source_system,
        SOURCE_SYSTEM_MAX_CHARS,
        "external_record_source_system_invalid",
        "source_system",
    )?;
    if body.source_version < 0 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_source_version_invalid",
            "source_version must be a non-negative integer",
        ));
    }
    if !body.payload.is_object() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_payload_invalid",
            "payload must be a JSON object",
        ));
    }
    let serialized_len = serde_json::to_vec(&body.payload)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if serialized_len > PAYLOAD_MAX_BYTES {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "external_record_payload_too_large",
            format!("payload must serialize to at most {PAYLOAD_MAX_BYTES} bytes"),
        ));
    }
    Ok(ExternalRecordWrite {
        kind: kind.to_string(),
        external_ref: external_ref.to_string(),
        source_system: body.source_system,
        source_version: body.source_version,
        payload: body.payload,
        deleted: body.deleted,
    })
}

/// Fold control characters to spaces, trim, drop empty, bound the length.
fn bounded_text(raw: &str) -> Option<String> {
    let folded: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = folded.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(EXTRACTED_TEXT_MAX_CHARS).collect())
}

/// First of `keys` holding a non-empty string, or an object with a string
/// `name` (so `{"client": {"name": "Acme"}}` yields "Acme").
fn first_text(payload: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| match payload.get(*key)? {
        Value::String(text) => bounded_text(text),
        Value::Object(object) => match object.get("name") {
            Some(Value::String(text)) => bounded_text(text),
            _ => None,
        },
        _ => None,
    })
}

/// RFC 3339 instant, or a calendar date `YYYY-MM-DD` read as 00:00 UTC.
pub(crate) fn parse_due(raw: &str) -> Option<DateTime<Utc>> {
    let text = raw.trim();
    if let Ok(instant) = DateTime::parse_from_rfc3339(text) {
        return Some(instant.with_timezone(&Utc));
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc())
}

/// Exact decimal-string to cents: up to two fractional digits are kept and a
/// third rounds half away from zero; further digits are ignored. Exponents,
/// separators and currency symbols are not accepted.
pub(crate) fn decimal_to_cents(raw: &str) -> Option<i64> {
    let text = raw.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let whole_value: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let mut fraction_digits = fraction.bytes().map(|byte| i64::from(byte - b'0'));
    let tenths = fraction_digits.next().unwrap_or(0);
    let hundredths = fraction_digits.next().unwrap_or(0);
    let round_up = fraction_digits.next().is_some_and(|digit| digit >= 5);
    let cents = whole_value
        .checked_mul(100)?
        .checked_add(tenths * 10 + hundredths)?
        .checked_add(i64::from(round_up))?;
    Some(if negative { -cents } else { cents })
}

fn integer_cents(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn decimal_amount_cents(value: &Value) -> Option<i64> {
    match value {
        // serde_json renders a finite f64 in its shortest round-trip form
        // ("12.34"), which the exact decimal parser reads without float error.
        Value::Number(number) => decimal_to_cents(&number.to_string()),
        Value::String(text) => decimal_to_cents(text),
        _ => None,
    }
}

/// Derive the typed query columns from well-known payload keys. Unknown or
/// unparseable values leave the column empty; the payload itself is kept
/// verbatim, so nothing the source sent is lost.
pub(crate) fn extract_fields(payload: &Map<String, Value>) -> ExtractedFields {
    let due_at =
        ["due_at", "due_date", "deadline"]
            .iter()
            .find_map(|key| match payload.get(*key) {
                Some(Value::String(text)) => parse_due(text),
                _ => None,
            });
    let amount_cents = payload
        .get("amount_cents")
        .and_then(integer_cents)
        .or_else(|| payload.get("amount").and_then(decimal_amount_cents));
    let currency = match payload.get("currency") {
        Some(Value::String(text)) => {
            let code = text.trim();
            (code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_alphabetic()))
                .then(|| code.to_ascii_uppercase())
        }
        _ => None,
    };
    ExtractedFields {
        title: first_text(payload, &["title", "subject", "name"]),
        status: first_text(payload, &["status"]).map(|status| {
            status
                .to_lowercase()
                .chars()
                .take(EXTRACTED_TEXT_MAX_CHARS)
                .collect()
        }),
        counterparty: first_text(payload, &["counterparty", "client", "customer"]),
        owner: first_text(payload, &["owner", "assignee"]),
        due_at,
        amount_cents,
        currency,
    }
}

// ---------------------------------------------------------------------------
// Upsert.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpsertStatus {
    Created,
    Updated,
    Unchanged,
}

impl UpsertStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Unchanged => "unchanged",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpsertOutcome {
    pub record_id: Uuid,
    pub status: UpsertStatus,
    /// The stored source_version after this write.
    pub source_version: i64,
    /// Governance receipt for a write that changed state; `None` when unchanged.
    pub receipt_id: Option<Uuid>,
}

fn version_conflict(write: &ExternalRecordWrite, stored_version: i64) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": "external_record_version_conflict",
            "message": "source_version is not newer than the stored version and the content differs",
            "kind": write.kind,
            "source_system": write.source_system,
            "external_ref": write.external_ref,
            "source_version": write.source_version,
            "stored_source_version": stored_version,
        })),
    )
}

/// Transaction core of the upsert. The caller has bound the tenant, taken the
/// mutation authority lock and revalidated `actor`; the caller commits.
pub(crate) async fn upsert_external_record_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    write: &ExternalRecordWrite,
    governance: &Value,
) -> Result<UpsertOutcome, ApiError> {
    let Some(payload_object) = write.payload.as_object() else {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_payload_invalid",
            "payload must be a JSON object",
        ));
    };
    let fields = extract_fields(payload_object);

    // One writer per record identity, including the very first insert.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!(
            "external_record:{company_id}:{}:{}:{}",
            write.kind, write.source_system, write.external_ref
        ))
        .execute(&mut **tx)
        .await
        .map_err(db_error("external_record_lock_failed"))?;
    // Event provenance for the trigger-appended history row.
    sqlx::query(
        r#"SELECT set_config('hsm.external_record_event_actor', $1, true),
                  set_config('hsm.external_record_event_reason', $2, true),
                  set_config('hsm.external_record_event_source_revision', $3, true)"#,
    )
    .bind(actor)
    .bind(format!("external record sync from {}", write.source_system))
    .bind(format!("{}:{}", write.source_system, write.source_version))
    .execute(&mut **tx)
    .await
    .map_err(db_error("external_record_provenance_failed"))?;

    let existing = sqlx::query(
        r#"SELECT id, source_version, payload = $5 AS same_payload,
                  deleted_at IS NOT NULL AS is_deleted
             FROM company_external_records
            WHERE company_id=$1 AND kind=$2 AND source_system=$3 AND external_ref=$4
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(&write.kind)
    .bind(&write.source_system)
    .bind(&write.external_ref)
    .bind(SqlxJson(write.payload.clone()))
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("external_record_lookup_failed"))?;

    let (record_id, status, previous_version) = match existing {
        None => {
            let record_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_external_records
                     (company_id, kind, source_system, external_ref, source_version, payload,
                      title, status, counterparty, owner, due_at, amount_cents, currency,
                      deleted_at)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::timestamptz,
                           $12::bigint, $13,
                           CASE WHEN $14::boolean THEN clock_timestamp() ELSE NULL END)
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(&write.kind)
            .bind(&write.source_system)
            .bind(&write.external_ref)
            .bind(write.source_version)
            .bind(SqlxJson(write.payload.clone()))
            .bind(&fields.title)
            .bind(&fields.status)
            .bind(&fields.counterparty)
            .bind(&fields.owner)
            .bind(fields.due_at)
            .bind(fields.amount_cents)
            .bind(&fields.currency)
            .bind(write.deleted)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_error("external_record_insert_failed"))?;
            (record_id, UpsertStatus::Created, None)
        }
        Some(row) => {
            let record_id: Uuid = row.get("id");
            let stored_version: i64 = row.get("source_version");
            let same_payload: bool = row.get("same_payload");
            let is_deleted: bool = row.get("is_deleted");
            let same_content = same_payload && is_deleted == write.deleted;
            if write.source_version <= stored_version {
                if same_content {
                    return Ok(UpsertOutcome {
                        record_id,
                        status: UpsertStatus::Unchanged,
                        source_version: stored_version,
                        receipt_id: None,
                    });
                }
                return Err(version_conflict(write, stored_version));
            }
            sqlx::query(
                r#"UPDATE company_external_records
                      SET source_version=$3, payload=$4, title=$5, status=$6,
                          counterparty=$7, owner=$8, due_at=$9::timestamptz,
                          amount_cents=$10::bigint, currency=$11,
                          deleted_at=CASE WHEN $12::boolean
                                          THEN COALESCE(deleted_at, clock_timestamp())
                                          ELSE NULL END,
                          updated_at=clock_timestamp()
                    WHERE company_id=$1 AND id=$2"#,
            )
            .bind(company_id)
            .bind(record_id)
            .bind(write.source_version)
            .bind(SqlxJson(write.payload.clone()))
            .bind(&fields.title)
            .bind(&fields.status)
            .bind(&fields.counterparty)
            .bind(&fields.owner)
            .bind(fields.due_at)
            .bind(fields.amount_cents)
            .bind(&fields.currency)
            .bind(write.deleted)
            .execute(&mut **tx)
            .await
            .map_err(db_error("external_record_update_failed"))?;
            (record_id, UpsertStatus::Updated, Some(stored_version))
        }
    };

    let action = match (status, write.deleted) {
        (_, true) => "external_record_tombstoned",
        (UpsertStatus::Created, false) => "external_record_created",
        _ => "external_record_updated",
    };
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        action,
        SUBJECT_TYPE,
        &record_id.to_string(),
        json!({
            "schema": RECORD_SCHEMA,
            "record_id": record_id,
            "kind": write.kind,
            "source_system": write.source_system,
            "external_ref": write.external_ref,
            "source_version": write.source_version,
            "previous_source_version": previous_version,
            "status": status.as_str(),
            "deleted": write.deleted,
        }),
        governance,
    )
    .await?;
    Ok(UpsertOutcome {
        record_id,
        status,
        source_version: write.source_version,
        receipt_id: Some(receipt_id),
    })
}

async fn put_external_record(
    State(state): State<ConsoleState>,
    Path((company_id, kind, external_ref)): Path<(Uuid, String, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<UpsertBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let write = validate_write(&kind, &external_ref, body)?;
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error("external_record_transaction_failed"))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let outcome =
        match upsert_external_record_tx(&mut tx, company_id, &actor, &write, &governance).await {
            Ok(outcome) => outcome,
            Err(refusal) => {
                drop(tx);
                if refusal.0 == StatusCode::CONFLICT {
                    super::http_worker::record_governance_refusal(
                        &state,
                        company_id,
                        &actor,
                        "external_record_upsert_refused",
                        SUBJECT_TYPE,
                        format!(
                            "{}:{}:{}",
                            write.kind, write.source_system, write.external_ref
                        ),
                        refusal.0,
                        &refusal.1 .0,
                    )
                    .await;
                }
                return Err(refusal);
            }
        };
    tx.commit()
        .await
        .map_err(db_error("external_record_commit_failed"))?;
    let status_code = if outcome.status == UpsertStatus::Created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status_code,
        Json(json!({
            "schema": RECORD_SCHEMA,
            "record_id": outcome.record_id,
            "kind": write.kind,
            "external_ref": write.external_ref,
            "source_system": write.source_system,
            "source_version": outcome.source_version,
            "status": outcome.status.as_str(),
            "receipt_event_id": outcome.receipt_id,
        })),
    ))
}

// ---------------------------------------------------------------------------
// Reads.
// ---------------------------------------------------------------------------

const RECORD_COLUMNS: &str = "id, kind, source_system, external_ref, source_version, payload, \
     title, status, counterparty, owner, due_at, amount_cents, currency, \
     created_at, updated_at, deleted_at";

fn record_json(row: &PgRow) -> Value {
    let payload: SqlxJson<Value> = row.get("payload");
    json!({
        "id": row.get::<Uuid, _>("id"),
        "kind": row.get::<String, _>("kind"),
        "source_system": row.get::<String, _>("source_system"),
        "external_ref": row.get::<String, _>("external_ref"),
        "source_version": row.get::<i64, _>("source_version"),
        "payload": payload.0,
        "title": row.get::<Option<String>, _>("title"),
        "status": row.get::<Option<String>, _>("status"),
        "counterparty": row.get::<Option<String>, _>("counterparty"),
        "owner": row.get::<Option<String>, _>("owner"),
        "due_at": row.get::<Option<DateTime<Utc>>, _>("due_at").map(|at| at.to_rfc3339()),
        "amount_cents": row.get::<Option<i64>, _>("amount_cents"),
        "currency": row.get::<Option<String>, _>("currency"),
        "created_at": row.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
        "updated_at": row.get::<DateTime<Utc>, _>("updated_at").to_rfc3339(),
        "deleted_at": row.get::<Option<DateTime<Utc>>, _>("deleted_at").map(|at| at.to_rfc3339()),
    })
}

/// Query string of the list route. Values are parsed by hand so a malformed
/// value is a JSON `400`, like every other refusal on this surface.
#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    kind: Option<String>,
    status: Option<String>,
    due_before: Option<String>,
    after_id: Option<String>,
    limit: Option<String>,
    include_deleted: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ListFilter {
    pub kind: Option<String>,
    pub status: Option<String>,
    pub due_before: Option<DateTime<Utc>>,
    pub after_id: Option<Uuid>,
    pub limit: i64,
    pub include_deleted: bool,
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn parse_flag(value: Option<&str>, name: &str) -> Result<bool, ApiError> {
    match value {
        None | Some("false") | Some("0") => Ok(false),
        Some("true") | Some("1") => Ok(true),
        Some(_) => Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_query_invalid",
            format!("{name} must be true or false"),
        )),
    }
}

fn parse_limit(value: Option<&str>, default: i64, max: i64) -> Result<i64, ApiError> {
    let Some(text) = value else {
        return Ok(default);
    };
    match text.parse::<i64>() {
        Ok(limit) if limit >= 1 => Ok(limit.min(max)),
        _ => Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_query_invalid",
            format!("limit must be an integer from 1 to {max}"),
        )),
    }
}

fn list_filter(query: &ListQuery) -> Result<ListFilter, ApiError> {
    let kind = non_empty(&query.kind).map(str::to_string);
    if let Some(kind) = kind.as_deref() {
        validate_kind(kind)?;
    }
    let due_before = match non_empty(&query.due_before) {
        None => None,
        Some(text) => Some(parse_due(text).ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                "external_record_query_invalid",
                "due_before must be an RFC 3339 instant or a YYYY-MM-DD date",
            )
        })?),
    };
    let after_id = match non_empty(&query.after_id) {
        None => None,
        Some(text) => Some(Uuid::parse_str(text).map_err(|_| {
            error(
                StatusCode::BAD_REQUEST,
                "external_record_query_invalid",
                "after_id must be a record id",
            )
        })?),
    };
    Ok(ListFilter {
        kind,
        status: non_empty(&query.status).map(str::to_lowercase),
        due_before,
        after_id,
        limit: parse_limit(non_empty(&query.limit), LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT)?,
        include_deleted: parse_flag(non_empty(&query.include_deleted), "include_deleted")?,
    })
}

/// Keyset page of records ordered by id. Tombstones are excluded unless
/// `include_deleted`.
pub(crate) async fn list_external_records_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    filter: &ListFilter,
) -> Result<Value, ApiError> {
    let rows = sqlx::query(&format!(
        r#"SELECT {RECORD_COLUMNS}
             FROM company_external_records
            WHERE company_id=$1
              AND ($2::text IS NULL OR kind=$2)
              AND ($3::text IS NULL OR status=$3)
              AND ($4::timestamptz IS NULL OR due_at < $4)
              AND ($5::uuid IS NULL OR id > $5)
              AND ($6::boolean OR deleted_at IS NULL)
            ORDER BY id
            LIMIT $7"#
    ))
    .bind(company_id)
    .bind(&filter.kind)
    .bind(&filter.status)
    .bind(filter.due_before)
    .bind(filter.after_id)
    .bind(filter.include_deleted)
    .bind(filter.limit + 1)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_error("external_record_list_failed"))?;
    let has_more = (rows.len() as i64) > filter.limit;
    let page: Vec<&PgRow> = rows.iter().take(filter.limit as usize).collect();
    let next_after_id = if has_more {
        page.last().map(|row| row.get::<Uuid, _>("id"))
    } else {
        None
    };
    Ok(json!({
        "schema": LIST_SCHEMA,
        "records": page.into_iter().map(record_json).collect::<Vec<_>>(),
        "next_after_id": next_after_id,
    }))
}

/// Open obligations that are overdue or due within `within_days`, soonest
/// first. Tombstoned and closed-status obligations are excluded; an
/// obligation without a due date cannot be at risk by date.
pub(crate) async fn at_risk_obligations_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    within_days: i32,
    limit: i64,
) -> Result<Value, ApiError> {
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await
        .map_err(db_error("external_record_clock_failed"))?;
    let closed: Vec<String> = CLOSED_STATUSES.iter().map(|s| s.to_string()).collect();
    let rows = sqlx::query(&format!(
        r#"SELECT {RECORD_COLUMNS}, (due_at < $2) AS overdue
             FROM company_external_records
            WHERE company_id=$1
              AND kind='obligation'
              AND deleted_at IS NULL
              AND due_at IS NOT NULL
              AND due_at <= $2 + make_interval(days => $3)
              AND (status IS NULL OR NOT (status = ANY($4)))
            ORDER BY due_at, id
            LIMIT $5"#
    ))
    .bind(company_id)
    .bind(as_of)
    .bind(within_days)
    .bind(&closed)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_error("external_record_at_risk_failed"))?;
    let obligations: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut record = record_json(row);
            if let Some(object) = record.as_object_mut() {
                object.insert("overdue".to_string(), json!(row.get::<bool, _>("overdue")));
            }
            record
        })
        .collect();
    Ok(json!({
        "schema": AT_RISK_SCHEMA,
        "as_of": as_of.to_rfc3339(),
        "within_days": within_days,
        "obligations": obligations,
    }))
}

const CRM_DEAL_KIND: &str = "deal";

/// Who may read: agents only, or (for `kind=deal`, the Console CRM) agents and
/// device-authorized humans.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReadAudience {
    Agents,
    CrmDeals,
}

impl ReadAudience {
    fn for_kind(kind: Option<&str>) -> Self {
        if kind == Some(CRM_DEAL_KIND) {
            Self::CrmDeals
        } else {
            Self::Agents
        }
    }
}

/// Open a tenant transaction bound to an authenticated read principal for
/// `audience`. A refusal leaves a governance receipt.
async fn begin_read<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    audience: ReadAudience,
) -> Result<Transaction<'a, Postgres>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error("external_record_transaction_failed"))?;
    let admitted = match audience {
        ReadAudience::Agents => {
            super::http_ops::require_company_read_principal_tx(&mut tx, company_id, headers).await
        }
        ReadAudience::CrmDeals => {
            super::http_ops::require_company_crm_read_principal_tx(&mut tx, company_id, headers)
                .await
        }
    };
    if let Err(refusal) = admitted {
        drop(tx);
        super::http_worker::record_governance_refusal(
            state,
            company_id,
            "unauthenticated",
            "external_record_read_refused",
            SUBJECT_TYPE,
            company_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    Ok(tx)
}

async fn list_external_records(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let filter = list_filter(&query)?;
    let audience = ReadAudience::for_kind(filter.kind.as_deref());
    let mut tx = begin_read(&state, company_id, &headers, audience).await?;
    let page = list_external_records_tx(&mut tx, company_id, &filter).await?;
    tx.commit()
        .await
        .map_err(db_error("external_record_commit_failed"))?;
    Ok(Json(page))
}

#[derive(Debug, Default, Deserialize)]
struct AtRiskQuery {
    within_days: Option<String>,
    limit: Option<String>,
}

fn parse_within_days(value: Option<&str>) -> Result<i32, ApiError> {
    let Some(text) = value else {
        return Ok(AT_RISK_DEFAULT_DAYS);
    };
    match text.parse::<i32>() {
        Ok(days) if (0..=AT_RISK_MAX_DAYS).contains(&days) => Ok(days),
        _ => Err(error(
            StatusCode::BAD_REQUEST,
            "external_record_query_invalid",
            format!("within_days must be an integer from 0 to {AT_RISK_MAX_DAYS}"),
        )),
    }
}

async fn at_risk_obligations(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<AtRiskQuery>,
) -> Result<Json<Value>, ApiError> {
    let within_days = parse_within_days(non_empty(&query.within_days))?;
    let limit = parse_limit(
        non_empty(&query.limit),
        AT_RISK_DEFAULT_LIMIT,
        AT_RISK_MAX_LIMIT,
    )?;
    let mut tx = begin_read(&state, company_id, &headers, ReadAudience::Agents).await?;
    let body = at_risk_obligations_tx(&mut tx, company_id, within_days, limit).await?;
    tx.commit()
        .await
        .map_err(db_error("external_record_commit_failed"))?;
    Ok(Json(body))
}

/// External-record routes. The upsert owns its admission (canonical lock and
/// `company_os:tasks` revalidation in its own transaction); reads require a
/// company-agent principal, except a `kind=deal` list, which a
/// device-authorized human may also read (the Console CRM). The static `obligations/at-risk` path takes
/// priority over the `:kind/:external_ref` template, and `obligations` is not
/// a valid kind.
pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/external-records",
            get(list_external_records),
        )
        .route(
            "/api/company/companies/:company_id/external-records/obligations/at-risk",
            get(at_risk_obligations),
        )
        .route(
            "/api/company/companies/:company_id/external-records/:kind/:external_ref",
            put(put_external_record),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use sqlx::PgPool;

    const SERVICE: &str = "mailops-service";

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    /// An owner delegating `company_os:tasks` to a company-agent service
    /// principal; returns headers carrying that principal's token.
    async fn seed_service_principal(pool: &PgPool, company_id: Uuid) -> HeaderMap {
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed owner");
        let service_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'member','active') RETURNING id",
        )
        .bind(company_id)
        .bind(SERVICE)
        .fetch_one(pool)
        .await
        .expect("seed service principal");
        let token = format!("hsmp_external_records_{company_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'owner','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(SERVICE)
        .bind(super::super::work_package_governance::hash_principal_token(
            &token,
        ))
        .bind(service_id)
        .execute(pool)
        .await
        .expect("seed token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner',$2,$3,now()+interval '1 hour','company_agent',$4,'company_agent',$5)"#,
        )
        .bind(company_id)
        .bind(SERVICE)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(owner_id)
        .bind(service_id)
        .execute(pool)
        .await
        .expect("seed delegation");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("token header"),
        );
        headers
    }

    struct Harness {
        pool: PgPool,
        company_id: Uuid,
        headers: HeaderMap,
    }

    impl Harness {
        async fn new(pool: PgPool, slug: &str) -> Self {
            let company_id = seed_company(&pool, slug).await;
            let headers = seed_service_principal(&pool, company_id).await;
            Self {
                pool,
                company_id,
                headers,
            }
        }

        fn state(&self) -> ConsoleState {
            ConsoleState::new(std::env::temp_dir(), Some(self.pool.clone()))
        }

        async fn put(
            &self,
            kind: &str,
            external_ref: &str,
            source_version: i64,
            payload: Value,
            deleted: bool,
        ) -> Result<(StatusCode, Value), (StatusCode, Value)> {
            put_external_record(
                State(self.state()),
                Path((self.company_id, kind.to_string(), external_ref.to_string())),
                self.headers.clone(),
                Extension(super::super::http_api::VerifiedMutationAdmission {
                    company_id: self.company_id,
                    actor: SERVICE.into(),
                    platform_authority: false,
                }),
                Json(UpsertBody {
                    source_system: "mailops".into(),
                    source_version,
                    payload,
                    deleted,
                }),
            )
            .await
            .map(|(status, body)| (status, body.0))
            .map_err(|(status, body)| (status, body.0))
        }

        async fn list(&self, query: ListQuery) -> Value {
            list_external_records(
                State(self.state()),
                Path(self.company_id),
                self.headers.clone(),
                Query(query),
            )
            .await
            .expect("list records")
            .0
        }
    }

    fn record_ids(page: &Value) -> Vec<String> {
        page["records"]
            .as_array()
            .expect("records array")
            .iter()
            .map(|record| {
                record["external_ref"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    // ---- pure -----------------------------------------------------------

    #[test]
    fn typed_columns_come_from_well_known_payload_keys() {
        let payload = json!({
            "subject": "  Renew insurance\n",
            "status": "Open",
            "client": {"name": "Acme Ltd"},
            "assignee": "alice",
            "due_date": "2026-10-05",
            "amount": "1234.565",
            "currency": "cad",
        });
        let fields = extract_fields(payload.as_object().unwrap());
        assert_eq!(fields.title.as_deref(), Some("Renew insurance"));
        assert_eq!(fields.status.as_deref(), Some("open"));
        assert_eq!(fields.counterparty.as_deref(), Some("Acme Ltd"));
        assert_eq!(fields.owner.as_deref(), Some("alice"));
        assert_eq!(
            fields.due_at.map(|at| at.to_rfc3339()).as_deref(),
            Some("2026-10-05T00:00:00+00:00")
        );
        assert_eq!(fields.amount_cents, Some(123_457), "third digit rounds");
        assert_eq!(fields.currency.as_deref(), Some("CAD"));
    }

    #[test]
    fn amount_cents_wins_over_amount_and_bad_values_leave_columns_empty() {
        let payload = json!({
            "amount_cents": 500,
            "amount": "9.99",
            "due_at": "next tuesday",
            "currency": "dollars",
            "title": 42,
        });
        let fields = extract_fields(payload.as_object().unwrap());
        assert_eq!(fields.amount_cents, Some(500));
        assert_eq!(fields.due_at, None);
        assert_eq!(fields.currency, None);
        assert_eq!(fields.title, None);
        assert_eq!(decimal_to_cents("12.34"), Some(1234));
        assert_eq!(decimal_to_cents("-0.5"), Some(-50));
        assert_eq!(decimal_to_cents("1e3"), None);
        assert_eq!(decimal_to_cents("1,000.00"), None);
        assert_eq!(
            decimal_amount_cents(&json!(12.34)),
            Some(1234),
            "a JSON float converts without binary rounding error"
        );
    }

    #[test]
    fn writes_are_validated_before_any_database_work() {
        let body = |payload: Value| UpsertBody {
            source_system: "mailops".into(),
            source_version: 1,
            payload,
            deleted: false,
        };
        let code = |result: Result<ExternalRecordWrite, ApiError>| {
            result.expect_err("refused").1 .0["error"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(
            code(validate_write("contract", "x", body(json!({})))),
            "external_record_kind_invalid"
        );
        assert_eq!(
            code(validate_write("deal", " x", body(json!({})))),
            "external_record_ref_invalid"
        );
        assert_eq!(
            code(validate_write("deal", &"x".repeat(201), body(json!({})))),
            "external_record_ref_invalid"
        );
        assert_eq!(
            code(validate_write("deal", "x", body(json!([1, 2])))),
            "external_record_payload_invalid"
        );
        assert_eq!(
            code(validate_write(
                "deal",
                "x",
                body(json!({"notes": "a".repeat(PAYLOAD_MAX_BYTES)}))
            )),
            "external_record_payload_too_large"
        );
        assert!(validate_write("case", "thread-1", body(json!({"subject": "Hi"}))).is_ok());
    }

    // ---- database -------------------------------------------------------

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_creates_then_updates_and_replays_are_unchanged(pool: PgPool) {
        let h = Harness::new(pool, "extrec-upsert").await;
        let created = h
            .put(
                "obligation",
                "obl-1",
                1,
                json!({"title": "Pay rent", "status": "open", "due_date": "2026-11-01", "amount": "1200", "currency": "CAD"}),
                false,
            )
            .await
            .expect("create");
        assert_eq!(created.0, StatusCode::CREATED);
        assert_eq!(created.1["status"], "created");
        let record_id = created.1["record_id"].as_str().unwrap().to_string();

        let replay = h
            .put(
                "obligation",
                "obl-1",
                1,
                json!({"currency": "CAD", "amount": "1200", "due_date": "2026-11-01", "status": "open", "title": "Pay rent"}),
                false,
            )
            .await
            .expect("replay");
        assert_eq!(replay.0, StatusCode::OK);
        assert_eq!(
            replay.1["status"], "unchanged",
            "same version, same content"
        );
        assert!(replay.1["receipt_event_id"].is_null());

        let updated = h
            .put(
                "obligation",
                "obl-1",
                2,
                json!({"title": "Pay rent", "status": "Paid", "due_date": "2026-11-01", "amount": "1200", "currency": "CAD"}),
                false,
            )
            .await
            .expect("update");
        assert_eq!(updated.1["status"], "updated");
        assert_eq!(updated.1["record_id"], record_id.as_str());
        assert_eq!(updated.1["source_version"], 2);

        let row: (i64, Option<String>, Option<i64>, Option<String>) = sqlx::query_as(
            "SELECT source_version, status, amount_cents, currency FROM company_external_records WHERE id=$1::uuid",
        )
        .bind(&record_id)
        .fetch_one(&h.pool)
        .await
        .expect("load record");
        assert_eq!(
            row,
            (2, Some("paid".into()), Some(120_000), Some("CAD".into()))
        );

        let receipts: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND subject_type='external_record' ORDER BY created_at",
        )
        .bind(h.company_id)
        .fetch_all(&h.pool)
        .await
        .expect("receipts");
        assert_eq!(
            receipts,
            vec!["external_record_created", "external_record_updated"],
            "an unchanged replay writes no receipt"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_stale_version_with_different_content_is_refused_with_a_receipt(pool: PgPool) {
        let h = Harness::new(pool, "extrec-stale").await;
        h.put("invoice", "inv-7", 5, json!({"amount": "10.00"}), false)
            .await
            .expect("create at v5");

        let older_same = h
            .put("invoice", "inv-7", 4, json!({"amount": "10.00"}), false)
            .await
            .expect("older identical replay");
        assert_eq!(older_same.1["status"], "unchanged");

        let (status, body) = h
            .put("invoice", "inv-7", 4, json!({"amount": "99.00"}), false)
            .await
            .expect_err("older different content");
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "external_record_version_conflict");
        assert_eq!(body["stored_source_version"], 5);

        let (status, _) = h
            .put("invoice", "inv-7", 5, json!({"amount": "99.00"}), false)
            .await
            .expect_err("same version different content");
        assert_eq!(status, StatusCode::CONFLICT);

        let stored: i64 = sqlx::query_scalar(
            "SELECT source_version FROM company_external_records WHERE company_id=$1 AND external_ref='inv-7'",
        )
        .bind(h.company_id)
        .fetch_one(&h.pool)
        .await
        .expect("load");
        assert_eq!(stored, 5, "a refused write changes nothing");
        let refusals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='external_record_upsert_refused' AND subject_id='invoice:mailops:inv-7'",
        )
        .bind(h.company_id)
        .fetch_one(&h.pool)
        .await
        .expect("refusal receipts");
        assert_eq!(refusals, 2, "each refusal leaves a receipt");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_tombstone_hides_the_record_unless_deleted_rows_are_requested(pool: PgPool) {
        let h = Harness::new(pool, "extrec-tombstone").await;
        h.put("deal", "deal-1", 1, json!({"name": "Big deal"}), false)
            .await
            .expect("create");
        h.put("deal", "deal-2", 1, json!({"name": "Other deal"}), false)
            .await
            .expect("create other");
        let tombstoned = h
            .put("deal", "deal-1", 2, json!({"name": "Big deal"}), true)
            .await
            .expect("tombstone");
        assert_eq!(tombstoned.1["status"], "updated");

        let visible = h.list(ListQuery::default()).await;
        assert_eq!(record_ids(&visible), vec!["deal-2"]);

        let everything = h
            .list(ListQuery {
                include_deleted: Some("true".into()),
                ..ListQuery::default()
            })
            .await;
        let mut refs = record_ids(&everything);
        refs.sort();
        assert_eq!(refs, vec!["deal-1", "deal-2"]);
        let tombstone = everything["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["external_ref"] == "deal-1")
            .unwrap();
        assert!(tombstone["deleted_at"].is_string());

        let stale_resurrection = h
            .put("deal", "deal-1", 1, json!({"name": "Big deal"}), false)
            .await
            .expect_err("an older live version cannot undo the tombstone");
        assert_eq!(stale_resurrection.0, StatusCode::CONFLICT);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn keyset_paging_walks_every_live_record_once(pool: PgPool) {
        let h = Harness::new(pool, "extrec-paging").await;
        for index in 0..5 {
            h.put(
                "case",
                &format!("case-{index}"),
                1,
                json!({"subject": "s"}),
                false,
            )
            .await
            .expect("create case");
        }
        let mut seen = Vec::new();
        let mut after_id: Option<String> = None;
        loop {
            let page = h
                .list(ListQuery {
                    kind: Some("case".into()),
                    limit: Some("2".into()),
                    after_id: after_id.clone(),
                    ..ListQuery::default()
                })
                .await;
            seen.extend(record_ids(&page));
            match page["next_after_id"].as_str() {
                Some(next) => after_id = Some(next.to_string()),
                None => break,
            }
        }
        seen.sort();
        assert_eq!(seen, vec!["case-0", "case-1", "case-2", "case-3", "case-4"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn event_stream_versions_follow_writes_and_replay_matches_projection(pool: PgPool) {
        let h = Harness::new(pool, "extrec-events").await;
        let created = h
            .put(
                "obligation",
                "obl-e",
                1,
                json!({"title": "File taxes"}),
                false,
            )
            .await
            .expect("create");
        let record_id = Uuid::parse_str(created.1["record_id"].as_str().unwrap()).unwrap();
        h.put(
            "obligation",
            "obl-e",
            1,
            json!({"title": "File taxes"}),
            false,
        )
        .await
        .expect("unchanged replay");
        h.put(
            "obligation",
            "obl-e",
            2,
            json!({"title": "File taxes", "status": "done"}),
            false,
        )
        .await
        .expect("update");
        h.put(
            "obligation",
            "obl-e",
            3,
            json!({"title": "File taxes", "status": "done"}),
            true,
        )
        .await
        .expect("tombstone");

        let events: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT aggregate_version, event_type, actor FROM company_external_record_events WHERE company_id=$1 AND external_record_id=$2 ORDER BY aggregate_version",
        )
        .bind(h.company_id)
        .bind(record_id)
        .fetch_all(&h.pool)
        .await
        .expect("events");
        let expected: Vec<(i64, String, String)> = vec![
            (1, "external_record_baseline.v1".into(), SERVICE.into()),
            (2, "external_record_changed.v1".into(), SERVICE.into()),
            (3, "external_record_changed.v1".into(), SERVICE.into()),
        ];
        assert_eq!(
            events, expected,
            "one event per state change; the unchanged replay appends none"
        );

        let replay_matches: bool = sqlx::query_scalar(
            r#"SELECT (SELECT snapshot FROM company_replay_external_record($1, $2))
                      = company_external_record_snapshot_normalize(to_jsonb(record))
                 FROM company_external_records AS record
                WHERE record.company_id=$1 AND record.id=$2"#,
        )
        .bind(h.company_id)
        .bind(record_id)
        .fetch_one(&h.pool)
        .await
        .expect("replay");
        assert!(replay_matches, "replayed history equals the projection");
        let drift: (bool, String) = sqlx::query_as(
            "SELECT has_drift, drift_kind FROM company_external_record_projection_drift($1, $2)",
        )
        .bind(h.company_id)
        .bind(record_id)
        .fetch_one(&h.pool)
        .await
        .expect("drift");
        assert_eq!(drift, (false, "in_sync".into()));

        let rewrite = sqlx::query(
            "UPDATE company_external_record_events SET actor='forged' WHERE external_record_id=$1",
        )
        .bind(record_id)
        .execute(&h.pool)
        .await
        .expect_err("history is append-only");
        assert_eq!(
            rewrite
                .as_database_error()
                .and_then(|database| database.code())
                .as_deref(),
            Some("23514")
        );
        let journaled: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_journal_pending WHERE company_id=$1 AND source_table='company_external_record_events'",
        )
        .bind(h.company_id)
        .fetch_one(&h.pool)
        .await
        .expect("journal pending");
        assert_eq!(
            journaled, 3,
            "every event is enqueued for the company journal"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn at_risk_lists_open_obligations_overdue_or_due_soon(pool: PgPool) {
        let h = Harness::new(pool, "extrec-at-risk").await;
        let now = Utc::now();
        let at = |days: i64| (now + Duration::days(days)).to_rfc3339();
        let cases = [
            (
                "obligation",
                "overdue",
                json!({"status": "open", "due_at": at(-2)}),
                false,
            ),
            ("obligation", "soon", json!({"due_at": at(3)}), false),
            (
                "obligation",
                "later",
                json!({"status": "open", "due_at": at(30)}),
                false,
            ),
            (
                "obligation",
                "closed",
                json!({"status": "Done", "due_at": at(-1)}),
                false,
            ),
            (
                "obligation",
                "gone",
                json!({"status": "open", "due_at": at(-1)}),
                true,
            ),
            ("obligation", "undated", json!({"status": "open"}), false),
            (
                "invoice",
                "invoice",
                json!({"status": "open", "due_at": at(1)}),
                false,
            ),
        ];
        for (kind, external_ref, payload, deleted) in cases {
            h.put(kind, external_ref, 1, payload, deleted)
                .await
                .expect("seed record");
        }
        let body = at_risk_obligations(
            State(h.state()),
            Path(h.company_id),
            h.headers.clone(),
            Query(AtRiskQuery {
                within_days: Some("7".into()),
                limit: None,
            }),
        )
        .await
        .expect("at-risk")
        .0;
        let listed: Vec<(String, bool)> = body["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| {
                (
                    record["external_ref"].as_str().unwrap().to_string(),
                    record["overdue"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            vec![("overdue".to_string(), true), ("soon".to_string(), false)],
            "open, live, dated obligations within the window, soonest first"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reads_without_a_principal_are_refused_with_a_receipt(pool: PgPool) {
        let h = Harness::new(pool, "extrec-read-refused").await;
        let (status, _) = list_external_records(
            State(h.state()),
            Path(h.company_id),
            HeaderMap::new(),
            Query(ListQuery::default()),
        )
        .await
        .expect_err("list without a principal");
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = at_risk_obligations(
            State(h.state()),
            Path(h.company_id),
            HeaderMap::new(),
            Query(AtRiskQuery::default()),
        )
        .await
        .expect_err("at-risk without a principal");
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='external_record_read_refused'",
        )
        .bind(h.company_id)
        .fetch_one(&h.pool)
        .await
        .expect("refusal receipts");
        assert_eq!(receipts, 2, "each refused read leaves a receipt");
    }

    /// A device-authorized human member token, approved by the seeded owner.
    async fn seed_human_member(pool: &PgPool, company_id: Uuid) -> HeaderMap {
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND role='owner' LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("owner");
        let human_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name) VALUES('crm reader') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .expect("human");
        let device_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
               VALUES($1,'crm laptop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2) RETURNING id"#,
        )
        .bind(human_id)
        .bind(super::super::work_package_governance::hash_principal_token(&format!("crm-device-{company_id}")))
        .fetch_one(pool)
        .await
        .expect("device");
        let membership_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_human_memberships(
                    company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
                ) VALUES($1,$2,'member','company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(human_id)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("membership");
        let authorization_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_device_authorizations(
                    company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source
                ) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device_id)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("device authorization");
        let token = format!("hsmp_crm_human_{company_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(
                    company_id,principal,token_hash,status,expires_at,created_by,
                    principal_kind,principal_id,device_authorization_id,authorization_version
                ) VALUES($1,$2,$3,'active',clock_timestamp()+interval '15 minutes',
                    'test','human_membership',$4,$5,1)"#,
        )
        .bind(company_id)
        .bind(format!("human-membership:{membership_id}"))
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(membership_id)
        .bind(authorization_id)
        .execute(pool)
        .await
        .expect("human token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("token header"),
        );
        headers
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_signed_in_member_reads_crm_deals_and_nothing_else(pool: PgPool) {
        let h = Harness::new(pool, "extrec-crm-human").await;
        h.put("deal", "acme-renewal", 1, json!({"title": "Acme renewal"}), false)
            .await
            .expect("seed deal");
        h.put("invoice", "inv-1", 1, json!({"title": "Invoice 1"}), false)
            .await
            .expect("seed invoice");
        let human = seed_human_member(&h.pool, h.company_id).await;
        let list = |kind: Option<&str>| ListQuery {
            kind: kind.map(str::to_string),
            ..ListQuery::default()
        };

        let deals = list_external_records(
            State(h.state()),
            Path(h.company_id),
            human.clone(),
            Query(list(Some("deal"))),
        )
        .await
        .expect("a member reads the CRM deal list")
        .0;
        assert_eq!(record_ids(&deals), vec!["acme-renewal"]);

        for kind in [None, Some("invoice")] {
            let (status, _) = list_external_records(
                State(h.state()),
                Path(h.company_id),
                human.clone(),
                Query(list(kind)),
            )
            .await
            .expect_err("other external records stay agent-only");
            assert_eq!(status, StatusCode::FORBIDDEN, "kind {kind:?}");
        }
        let (status, _) = at_risk_obligations(
            State(h.state()),
            Path(h.company_id),
            human,
            Query(AtRiskQuery::default()),
        )
        .await
        .expect_err("obligations stay agent-only");
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
