//! Whole-answer reconciliation; supplied gold is validated, never replaced by a solver.

use super::{
    answer::PropertyAnswer,
    model::{PropertyCompileRequest, PropertyEvidence},
    validate::{amount, error},
    ANSWER_UNIT,
};
use crate::CompileError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Complete immutable calculation bindings and full structured expected/observed rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyMeasurementSet {
    pub model_digest: String,
    pub query_key: String,
    pub query_version: i32,
    pub parameters: Value,
    pub unit: String,
    pub rows: Vec<Value>,
}

/// Validate full structured answers, excluding only top-level runtime `as_of`.
///
/// # Errors
/// Refuses missing/unknown fields, malformed money, mismatched building/family, unknown
/// refusal/status values and any result shape other than one complete structured row.
pub fn normalize_rows(
    request: &PropertyCompileRequest,
    rows: &[Value],
) -> Result<Vec<Value>, CompileError> {
    super::validate::validate_request(request)?;
    if rows.len() != 1 {
        return Err(error(
            "invalid_property_result",
            "a property question returns exactly one complete structured answer",
        ));
    }
    let row = rows[0].as_object().ok_or_else(|| {
        error(
            "invalid_property_result",
            "property result row must be an object",
        )
    })?;
    if row.keys().any(|key| key != "answer" && key != "as_of")
        || row
            .get("as_of")
            .is_some_and(|v| !v.is_string() && !v.is_null())
    {
        return Err(error(
            "invalid_property_result",
            "only answer and optional string/null runtime as_of columns are permitted",
        ));
    }
    let answer: PropertyAnswer = serde_json::from_value(
        row.get("answer")
            .cloned()
            .ok_or_else(|| error("invalid_property_result", "structured answer is required"))?,
    )
    .map_err(|e| {
        error(
            "invalid_property_result",
            format!("malformed complete property answer: {e}"),
        )
    })?;
    if answer.building_key != request.query.building_key
        || serde_json::to_value(answer.kind).expect("answer kind serializes")
            != serde_json::to_value(&request.query.question).expect("question serializes")["kind"]
    {
        return Err(error(
            "property_answer_binding_mismatch",
            "answer family and building must match the admitted question",
        ));
    }
    for value in &answer.invoice_revisions {
        amount(&value.face_total)?;
    }
    for value in &answer.payment_acknowledgments {
        amount(&value.reported_amount)?;
        if let Some(v) = &value.reported_invoice_balance {
            amount(v)?;
        }
    }
    for value in &answer.currency_totals {
        for value in [
            Some(&value.invoice_face_total),
            value.acknowledged_payment_total.as_ref(),
            value.reported_invoice_balance_total.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            canonical_computed(value)?;
        }
    }
    for value in &answer.payment_comparisons {
        amount(&value.face_total)?;
        amount(&value.payment_amount)?;
        canonical_computed(&value.numeric_amount_difference)?;
        if let Some(v) = &value.reported_invoice_balance {
            amount(v)?;
        }
    }
    for value in [
        answer.matched_unit_count,
        answer.broker_incident_reference_count,
        answer.insurer_claim_reference_count,
        answer.annex_distinct_unit_count,
    ]
    .into_iter()
    .flatten()
    {
        if value > 500 {
            return Err(error(
                "invalid_property_result",
                "documentary counts are bounded at 500 and never current lifecycle inventory",
            ));
        }
    }
    let encoded = serde_json::to_value(&answer).expect("complete typed answer serializes");
    if row.get("answer") != Some(&encoded) {
        return Err(error("invalid_property_result", "every answer/source field, including explicit nulls, must be present; canonical comparison removes only runtime as_of"));
    }
    // Deserialize/re-serialize preserves every declared source field and rejects unknown ones.
    // Deliberately do not substitute source facts, recompute totals, or repair expected gold.
    Ok(vec![json!({"answer": answer})])
}

fn canonical_computed(value: &str) -> Result<(), CompileError> {
    amount(value)?;
    if crate::canonical_decimal(value)? != value {
        return Err(error(
            "invalid_property_result",
            "computed amount strings must already be lexically canonical; no financial rounding",
        ));
    }
    Ok(())
}

/// Validate all bindings against the actual loaded evidence, then retain supplied full gold.
///
/// # Errors
/// Returns `measurement_binding_mismatch` for different source facts, question/parameters,
/// model/key/version or unit; otherwise returns source or structured answer refusals.
pub fn validate_measurement_set(
    request: &PropertyCompileRequest,
    evidence: &PropertyEvidence,
    set: &PropertyMeasurementSet,
) -> Result<Vec<Value>, CompileError> {
    let candidate = super::compile(request, evidence)?;
    if set.model_digest != candidate.model_digest
        || set.query_key != candidate.query_definition.query_key
        || set.query_version != candidate.query_definition.version
        || set.parameters != candidate.parameters
        || set.unit != ANSWER_UNIT
    {
        return Err(error("measurement_binding_mismatch", "complete property model/key/version/parameters/unit must match the admitted snapshot and loaded evidence"));
    }
    normalize_rows(request, &set.rows)
}
