//! Exact lexical decimal encoding and canonical result grain for reconciliation.

use crate::{CompileError, CompileRequest, Dimension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A canonical grain key and exact decimal text, independent of volatile freshness metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalMeasurement {
    /// Exactly the requested dimensions; null remains distinct from any text value.
    pub dimensions: BTreeMap<Dimension, Option<String>>,
    /// Plain decimal text with redundant zeros removed, without numeric conversion.
    pub value: String,
}

/// Query and source bindings that must agree before expected and observed rows can match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasurementSet {
    /// Full semantic manifest digest reconstructed by the admitted runtime.
    pub model_digest: String,
    /// Immutable compiled definition key.
    pub query_key: String,
    /// Exact approved registry version.
    pub query_version: i32,
    /// Complete bound parameters, including tenant, source, currency, dates and optional status.
    pub parameters: Value,
    /// Concrete metric unit, such as orders, USD or USD/order.
    pub unit: String,
    /// Canonical measurements, independently validated before comparison.
    pub rows: Vec<CanonicalMeasurement>,
}

/// Two explicit sides of reconciliation; equality does not confer approval or certification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconciliationComparison {
    /// Authoritative expected measurements and exact calculation bindings.
    pub expected: MeasurementSet,
    /// Server-computed measurements and admitted calculation bindings.
    pub observed: MeasurementSet,
}

/// Validate stored reconciliation bindings against a freshly compiled admitted request.
///
/// Typed rows still pass through the public normalizer: deserialization alone does not
/// establish canonical decimal values, complete dimension keys or unique row grain.
///
/// # Errors
/// Returns `measurement_binding_mismatch` for a different model, query version, parameter
/// set or unit; otherwise returns compilation or measurement normalization refusals.
pub fn validate_measurement_set(
    request: &CompileRequest,
    set: &MeasurementSet,
) -> Result<Vec<CanonicalMeasurement>, CompileError> {
    let candidate = crate::compile(request)?;
    if set.model_digest != candidate.model_digest
        || set.query_key != candidate.query_definition.query_key
        || set.query_version != candidate.query_definition.version
        || set.parameters != candidate.parameters
        || candidate
            .query_definition
            .units
            .get("value")
            .and_then(Value::as_str)
            != Some(set.unit.as_str())
    {
        return Err(CompileError::new(
            "measurement_binding_mismatch",
            "measurement model, query key/version, complete admitted parameters and unit must match the current compiled calculation",
        ));
    }
    let rows: Vec<_> = set
        .rows
        .iter()
        .map(|row| {
            let mut object = serde_json::Map::new();
            object.insert("value".into(), Value::String(row.value.clone()));
            for (dimension, value) in &row.dimensions {
                object.insert(
                    dimension.name().into(),
                    value
                        .as_ref()
                        .map_or(Value::Null, |value| Value::String(value.clone())),
                );
            }
            Value::Object(object)
        })
        .collect();
    normalize_measurements(request, &rows)
}

/// Normalize exact decimal-string measurements and reject ambiguous or undeclared grain.
///
/// Rows require `value` and every requested dimension. Optional `as_of` must be string/null
/// and is excluded from comparison because the runtime checks freshness separately. No
/// other fields are accepted. Between one and 500 rows are required. The output is sorted lexically by the canonical dimension
/// keys, with null preceding text. Numeric JSON values are always refused, even if small.
///
/// # Errors
/// Returns request validation errors or `invalid_measurements` for malformed decimals,
/// missing/unknown dimensions, non-string dimensions, unknown columns or duplicate grains.
pub fn normalize_measurements(
    request: &CompileRequest,
    rows: &[Value],
) -> Result<Vec<CanonicalMeasurement>, CompileError> {
    crate::compile::validate(request)?;
    if rows.is_empty() || rows.len() > crate::MAX_GROUPS {
        return Err(CompileError::new(
            "invalid_measurements",
            "measurements require between 1 and 500 complete grain rows",
        ));
    }
    let dimensions: BTreeSet<_> = request.query.dimensions.iter().copied().collect();
    let names: BTreeSet<_> = dimensions
        .iter()
        .map(|dimension| dimension.name())
        .collect();
    let mut result = Vec::with_capacity(rows.len());
    let mut grains = BTreeSet::new();
    for (index, row) in rows.iter().enumerate() {
        let object = row
            .as_object()
            .ok_or_else(|| invalid(index, "row must be an object"))?;
        for key in object.keys() {
            if key != "value" && key != "as_of" && !names.contains(key.as_str()) {
                return Err(invalid(index, format!("unknown measurement column {key}")));
            }
        }
        if object
            .get("as_of")
            .is_some_and(|value| !value.is_null() && !value.is_string())
        {
            return Err(invalid(index, "as_of must be string or null when present"));
        }
        let raw_value = object.get("value").and_then(Value::as_str).ok_or_else(|| {
            invalid(
                index,
                "value must be a plain decimal string; JSON numbers are unsupported",
            )
        })?;
        let value = canonical_decimal(raw_value).map_err(|error| invalid(index, error))?;
        let mut grain = BTreeMap::new();
        for dimension in &dimensions {
            let value = match object.get(dimension.name()) {
                Some(Value::String(value)) => Some(value.clone()),
                Some(Value::Null) => None,
                _ => {
                    return Err(invalid(
                        index,
                        format!(
                            "dimension {} must be present as string or null",
                            dimension.name()
                        ),
                    ))
                }
            };
            grain.insert(*dimension, value);
        }
        if !grains.insert(grain.clone()) {
            return Err(invalid(index, "duplicate measurement grain"));
        }
        result.push(CanonicalMeasurement {
            dimensions: grain,
            value,
        });
    }
    result.sort_by(|left, right| left.dimensions.cmp(&right.dimensions));
    Ok(result)
}

fn invalid(index: usize, message: impl std::fmt::Display) -> CompileError {
    CompileError::new(
        "invalid_measurements",
        format!("measurement row {index}: {message}"),
    )
}

/// Canonicalize a plain decimal string without numeric conversion or financial rounding.
///
/// Leading integer zeros, trailing fractional zeros and the sign of zero are removed.
/// All remaining digits are preserved exactly, regardless of magnitude or precision.
///
/// # Errors
/// Returns `invalid_measurements` for whitespace, exponents, plus signs, missing integer
/// digits, empty fractions, nonfinite text or any non-ASCII decimal representation.
pub fn canonical_decimal(value: &str) -> Result<String, CompileError> {
    let (negative, unsigned) = value
        .strip_prefix('-')
        .map_or((false, value), |v| (true, v));
    let (integer, fraction) = unsigned
        .split_once('.')
        .map_or((unsigned, None), |(i, f)| (i, Some(f)));
    if integer.is_empty()
        || !integer.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.is_some_and(|fraction| {
            fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return Err(CompileError::new(
            "invalid_measurements",
            "value must be a plain decimal string; exponents and rounding are unsupported",
        ));
    }
    let integer = integer.trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    let fraction = fraction.unwrap_or_default().trim_end_matches('0');
    let sign = if negative && (integer != "0" || !fraction.is_empty()) {
        "-"
    } else {
        ""
    };
    Ok(if fraction.is_empty() {
        format!("{sign}{integer}")
    } else {
        format!("{sign}{integer}.{fraction}")
    })
}
