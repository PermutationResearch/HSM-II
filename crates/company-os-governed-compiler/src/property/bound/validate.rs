//! Metadata coverage and exact intake-time checks. Actual bytes are checked by the runtime.

use super::model::{BoundCompileRequest, DocumentBindings, SnapshotFreshness};
use crate::{
    property::{self, PropertyEvidence},
    CompileError,
};
use chrono::{DateTime, Duration, FixedOffset};
use serde_json::Value;
use std::collections::BTreeSet;

/// Maximum retained bytes in a single document, matching the retention law.
pub const MAX_DOCUMENT_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum retained bytes across all documents of one snapshot.
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Exact metadata vocabulary, independent from byte verification or semantic truth.
pub const BINDINGS_VERSION: &str = "company_os.retained_document_bindings.v1";
/// Upper reviewed recent-intake window, in seconds.
pub const MAX_RECENT_AGE_SECONDS: u32 = 604_800;

pub(super) fn error(code: &'static str, message: impl Into<String>) -> CompileError {
    CompileError::new(code, message)
}
pub(super) fn validate_request(request: &BoundCompileRequest) -> Result<(), CompileError> {
    if let SnapshotFreshness::RecentSnapshot { max_age_seconds } = request.query.freshness {
        if !(1..=MAX_RECENT_AGE_SECONDS).contains(&max_age_seconds) {
            return Err(error(
                "invalid_snapshot_freshness",
                "recent snapshot intake window must be 1..604800 seconds",
            ));
        }
    }
    Ok(())
}
/// Validate complete metadata coverage without pretending the metadata proves actual bytes.
///
/// # Errors
/// Refuses missing/duplicate/unknown bindings, nil retained IDs, digest mismatch and size limits.
pub fn validate_document_bindings(
    evidence: &PropertyEvidence,
    bindings: &DocumentBindings,
) -> Result<(), CompileError> {
    property::validate_evidence(evidence)?;
    validate_binding_shape(bindings)?;
    for binding in &bindings.documents {
        let source = evidence
            .documents
            .iter()
            .find(|doc| doc.document_id == binding.document_id)
            .ok_or_else(|| {
                error(
                    "invalid_document_bindings",
                    "binding names an unknown source document",
                )
            })?;
        if binding.digest != source.digest {
            return Err(error(
                "retained_document_digest_mismatch",
                "retained metadata digest differs from its declared source document",
            ));
        }
    }
    let names: BTreeSet<_> = bindings
        .documents
        .iter()
        .map(|binding| &binding.document_id)
        .collect();
    if names.len() != evidence.documents.len() {
        return Err(error(
            "retained_document_binding_missing",
            "all declared source documents require retained byte bindings",
        ));
    }
    Ok(())
}
fn timestamp(value: &str) -> Result<DateTime<FixedOffset>, CompileError> {
    DateTime::parse_from_rfc3339(value).map_err(|_| {
        error(
            "invalid_snapshot_time",
            "snapshot and execution clocks must be RFC3339 timestamps",
        )
    })
}
fn check_age(
    request: &BoundCompileRequest,
    captured: DateTime<FixedOffset>,
    now: DateTime<FixedOffset>,
) -> Result<(), CompileError> {
    validate_request(request)?;
    if captured > now {
        return Err(error(
            "source_snapshot_future",
            "snapshot intake cannot follow the authoritative runtime clock",
        ));
    }
    if let SnapshotFreshness::RecentSnapshot { max_age_seconds } = request.query.freshness {
        if now.signed_duration_since(captured) > Duration::seconds(i64::from(max_age_seconds)) {
            return Err(error("source_snapshot_stale","snapshot intake exceeds the exact reviewed recent window; this says nothing about external source recency"));
        }
    }
    Ok(())
}
/// Validate documentary chronology and historical/recent intake against trusted runtime clocks.
///
/// # Errors
/// Rejects invalid/future capture times, future documentary dates and stale recent intake.
pub fn validate_snapshot_for_query(
    request: &BoundCompileRequest,
    evidence: &PropertyEvidence,
    captured_at: &str,
    now: &str,
) -> Result<(), CompileError> {
    property::validate_snapshot_for_query(&request.base_request(), evidence, captured_at)?;
    check_age(request, timestamp(captured_at)?, timestamp(now)?)
}
/// Validate observed SQL row clocks against actual snapshot capture and runtime time.
///
/// # Errors
/// Refuses missing/null/malformed/mismatched as_of or stale/future snapshot intake.
pub fn validate_row_freshness(
    request: &BoundCompileRequest,
    rows: &[Value],
    captured_at: &str,
    now: &str,
) -> Result<(), CompileError> {
    let captured = timestamp(captured_at)?;
    check_age(request, captured, timestamp(now)?)?;
    if rows.len() != 1 {
        return Err(error(
            "invalid_property_result",
            "one complete structured property row is required",
        ));
    }
    for row in rows {
        let actual = row.get("as_of").and_then(Value::as_str).ok_or_else(|| {
            error(
                "property_snapshot_result_time_mismatch",
                "SQL row requires its actual snapshot as_of timestamp",
            )
        })?;
        if timestamp(actual)? != captured {
            return Err(error(
                "property_snapshot_result_time_mismatch",
                "SQL row as_of must equal the actual immutable snapshot capture time",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_binding_shape(bindings: &DocumentBindings) -> Result<(), CompileError> {
    if bindings.version != BINDINGS_VERSION || bindings.documents.len() > 500 {
        return Err(error(
            "invalid_document_bindings",
            "unsupported binding version or document count",
        ));
    }
    if bindings.documents.is_empty() {
        return Err(error(
            "retained_document_binding_missing",
            "all declared source documents require retained byte bindings",
        ));
    }
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut total = 0u64;
    for binding in &bindings.documents {
        let digest = binding.digest.strip_prefix("sha256:").is_some_and(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        if binding.document_id.is_empty()
            || binding.document_id.len() > 160
            || binding.retained_document_id.is_nil()
            || !names.insert(&binding.document_id)
            || !ids.insert(binding.retained_document_id)
            || !digest
        {
            return Err(error("invalid_document_bindings","retained IDs and document IDs must be unique and nonempty, with an exact SHA-256 digest"));
        }
        if binding.byte_length == 0 || binding.byte_length > MAX_DOCUMENT_BYTES {
            return Err(error(
                "retained_document_size_limit",
                "each retained document requires 1..2097152 bytes",
            ));
        }
        total += binding.byte_length;
        if total > MAX_TOTAL_BYTES {
            return Err(error(
                "retained_document_size_limit",
                "snapshot retained bytes exceed 8388608 bytes",
            ));
        }
    }
    Ok(())
}
