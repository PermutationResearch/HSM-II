//! GraphQL variable typing and input coercion for the compiler's closed schema.

use super::limits::{error, MAX_ITEMS, MAX_VARIABLES};
use crate::CompileError;
use graphql_parser::query::{Type, Value as AstValue, VariableDefinition};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InputType {
    Named(String),
    List(Box<Self>),
    NonNull(Box<Self>),
}
impl InputType {
    pub(super) fn named(name: &str) -> Self {
        Self::Named(name.into())
    }
    pub(super) fn required(self) -> Self {
        Self::NonNull(Box::new(self))
    }
    fn list(self) -> Self {
        Self::List(Box::new(self))
    }
    fn from_ast(value: &Type<'_, String>) -> Self {
        match value {
            Type::NamedType(name) => Self::Named(name.clone()),
            Type::ListType(inner) => Self::List(Box::new(Self::from_ast(inner))),
            Type::NonNullType(inner) => Self::NonNull(Box::new(Self::from_ast(inner))),
        }
    }
    fn known(&self) -> bool {
        match self {
            Self::Named(name) => {
                (name == "String" || name == "Int")
                    || fields(name).is_some()
                    || enums(name).is_some()
            }
            Self::List(inner) | Self::NonNull(inner) => inner.known(),
        }
    }
}
fn fields(name: &str) -> Option<Vec<(&'static str, InputType)>> {
    let string = InputType::named("String");
    let invoice = InputType::named("InvoiceIdentityInput");
    Some(match name {
        "RecordedOrdersInput" => vec![
            ("metric", InputType::named("Metric").required()),
            ("currency", string.clone().required()),
            ("recorded_from", string.clone().required()),
            ("recorded_to", string.clone().required()),
            (
                "dimensions",
                InputType::named("Dimension").required().list(),
            ),
            ("status", string),
        ],
        "PropertyEvidenceInput" => vec![
            ("snapshot_id", string.clone().required()),
            ("building_key", string.required()),
            (
                "question",
                InputType::named("PropertyQuestionInput").required(),
            ),
        ],
        "BoundPropertyEvidenceInput" => vec![
            ("snapshot_id", string.clone().required()),
            ("building_key", string.required()),
            (
                "question",
                InputType::named("PropertyQuestionInput").required(),
            ),
            (
                "freshness",
                InputType::named("SnapshotFreshnessInput").required(),
            ),
        ],
        "SnapshotFreshnessInput" => vec![
            ("mode", InputType::named("SnapshotFreshnessMode").required()),
            ("max_age_seconds", InputType::named("Int")),
        ],
        "InvoiceIdentityInput" => vec![
            ("supplier_key", string.clone().required()),
            ("invoice_number", string.required()),
        ],
        "PropertyQuestionInput" => vec![
            ("kind", InputType::named("PropertyQuestionKind").required()),
            ("invoices", invoice.clone().required().list()),
            ("invoice", invoice),
            ("annex_key", string.clone()),
            ("units", string.clone().required().list()),
            ("through_date", string),
        ],
        _ => return None,
    })
}
fn enums(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "SnapshotFreshnessMode" => Some(&["historical_snapshot", "recent_snapshot"]),
        "Metric" => Some(&[
            "order_count",
            "recorded_amount_total",
            "recorded_amount_average",
        ]),
        "Dimension" => Some(&["customer_segment", "order_status", "recorded_day"]),
        "PropertyQuestionKind" => Some(&[
            "selected_invoice_reconciliation",
            "invoice_payment_review",
            "heating_annex_coverage",
            "dated_intercom_observations",
            "incident_associations",
            "current_pending_count",
            "current_open_claim_count",
            "payment_action",
        ]),
        _ => None,
    }
}
fn invalid(message: impl Into<String>) -> CompileError {
    error("graphql_input_error", message)
}
fn variable(message: impl Into<String>) -> CompileError {
    error("graphql_variable_error", message)
}

#[derive(Debug)]
struct Variable {
    ty: InputType,
    value: Option<Value>,
    non_null_default: bool,
    used: bool,
}
#[derive(Debug, Default)]
pub(super) struct Variables(BTreeMap<String, Variable>);
impl Variables {
    pub(super) fn prepare(
        definitions: &[VariableDefinition<'_, String>],
        supplied: &Map<String, Value>,
    ) -> Result<Self, CompileError> {
        if definitions.len() > MAX_VARIABLES {
            return Err(error(
                "graphql_limit_exceeded",
                "too many declared variables",
            ));
        }
        let mut variables = Self::default();
        for definition in definitions {
            if variables.0.contains_key(&definition.name) {
                return Err(variable("duplicate variable declaration"));
            }
            let ty = InputType::from_ast(&definition.var_type);
            if !ty.known() {
                return Err(variable(format!(
                    "unsupported variable type for ${}",
                    definition.name
                )));
            }
            // Defaults are constant GraphQL values; an empty environment rejects references.
            let default = definition
                .default_value
                .as_ref()
                .map(|value| literal(value, &ty, &mut Self::default()))
                .transpose()
                .map_err(|e| variable(format!("invalid variable default: {e}")))?
                .flatten();
            let value = match supplied.get(&definition.name) {
                Some(value) => Some(
                    json_value(value, &ty)
                        .map_err(|e| variable(format!("invalid ${}: {e}", definition.name)))?,
                ),
                None => default.clone(),
            };
            if value.is_none() && matches!(ty, InputType::NonNull(_)) {
                return Err(variable(format!(
                    "required variable ${} is missing",
                    definition.name
                )));
            }
            variables.0.insert(
                definition.name.clone(),
                Variable {
                    ty,
                    value,
                    non_null_default: default.is_some_and(|v| !v.is_null()),
                    used: false,
                },
            );
        }
        if supplied.keys().any(|name| !variables.0.contains_key(name)) {
            return Err(variable("undeclared supplied variable"));
        }
        Ok(variables)
    }
    pub(super) fn finish(&self) -> Result<(), CompileError> {
        if self.0.values().any(|v| !v.used) {
            return Err(variable("unused variable declaration"));
        }
        Ok(())
    }
}
fn compatible(declared: &InputType, expected: &InputType, non_null_default: bool) -> bool {
    match (declared, expected) {
        (InputType::NonNull(left), InputType::NonNull(right)) => compatible(left, right, false),
        (left, InputType::NonNull(right)) if non_null_default => compatible(left, right, false),
        (_, InputType::NonNull(_)) => false,
        (InputType::NonNull(left), right) => compatible(left, right, false),
        (InputType::List(left), InputType::List(right)) => compatible(left, right, false),
        (InputType::Named(left), InputType::Named(right)) => left == right,
        _ => false,
    }
}

pub(super) fn literal(
    value: &AstValue<'_, String>,
    ty: &InputType,
    variables: &mut Variables,
) -> Result<Option<Value>, CompileError> {
    if let AstValue::Variable(name) = value {
        let definition = variables
            .0
            .get_mut(name)
            .ok_or_else(|| variable(format!("undeclared variable ${name}")))?;
        if !compatible(&definition.ty, ty, definition.non_null_default) {
            return Err(variable(format!(
                "variable ${name} has incompatible declared type"
            )));
        }
        definition.used = true;
        return definition
            .value
            .as_ref()
            .map(|value| json_value(value, ty))
            .transpose()
            .map_err(|e| variable(format!("invalid variable use: {e}")));
    }
    if let InputType::NonNull(inner) = ty {
        if matches!(value, AstValue::Null) {
            return Err(invalid("non-null input is null"));
        }
        return literal(value, inner, variables);
    }
    if matches!(value, AstValue::Null) {
        return Ok(Some(Value::Null));
    }
    let result = match ty {
        InputType::List(inner) => {
            let items: Vec<_> = match value {
                AstValue::List(items) => items.iter().collect(),
                other => vec![other],
            };
            if items.len() > MAX_ITEMS {
                return Err(error(
                    "graphql_limit_exceeded",
                    "input list exceeds 500 items",
                ));
            }
            Value::Array(
                items
                    .into_iter()
                    .map(|item| {
                        literal(item, inner, variables)?
                            .ok_or_else(|| invalid("undefined variables cannot be list elements"))
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        InputType::Named(name) if name == "Int" => match value {
            AstValue::Int(value) => {
                let integer = value
                    .as_i64()
                    .filter(|v| i32::try_from(*v).is_ok())
                    .ok_or_else(|| invalid("Int literal must fit a signed 32-bit integer"))?;
                Value::from(integer)
            }
            _ => {
                return Err(invalid(
                    "Int literal must be an integer, never a float or string",
                ))
            }
        },
        InputType::Named(name) if name == "String" => match value {
            AstValue::String(v) => Value::String(v.clone()),
            _ => return Err(invalid("String input requires a quoted GraphQL string")),
        },
        InputType::Named(name) if enums(name).is_some() => match value {
            AstValue::Enum(v) if enums(name).is_some_and(|items| items.contains(&v.as_str())) => {
                Value::String(v.clone())
            }
            _ => {
                return Err(invalid(format!(
                    "{name} requires a supported unquoted enum literal"
                )))
            }
        },
        InputType::Named(name) => {
            let expected = fields(name).ok_or_else(|| invalid("unknown input type"))?;
            let AstValue::Object(input) = value else {
                return Err(invalid(format!("{name} requires an input object")));
            };
            reject_unknown(input.keys().map(String::as_str), &expected)?;
            let mut output = Map::new();
            for (field, field_type) in expected {
                let coerced = input
                    .get(field)
                    .map(|v| literal(v, &field_type, variables))
                    .transpose()?
                    .flatten();
                insert_field(&mut output, field, &field_type, coerced)?;
            }
            Value::Object(output)
        }
        InputType::NonNull(_) => unreachable!("non-null handled before coercion"),
    };
    Ok(Some(result))
}
fn json_value(value: &Value, ty: &InputType) -> Result<Value, CompileError> {
    if let InputType::NonNull(inner) = ty {
        if value.is_null() {
            return Err(invalid("non-null input is null"));
        }
        return json_value(value, inner);
    }
    if value.is_null() {
        return Ok(Value::Null);
    }
    match ty {
        InputType::List(inner) => {
            let items: Vec<_> = match value {
                Value::Array(items) => items.iter().collect(),
                other => vec![other],
            };
            if items.len() > MAX_ITEMS {
                return Err(error(
                    "graphql_limit_exceeded",
                    "input list exceeds 500 items",
                ));
            }
            Ok(Value::Array(
                items
                    .into_iter()
                    .map(|v| json_value(v, inner))
                    .collect::<Result<_, _>>()?,
            ))
        }
        InputType::Named(name) if name == "Int" => {
            let integer=value.as_i64().filter(|v|i32::try_from(*v).is_ok()).ok_or_else(||invalid("Int variables require a signed 32-bit JSON integer, never a float or string"))?;
            Ok(Value::from(integer))
        }
        InputType::Named(name) if name == "String" => value
            .as_str()
            .map(|v| Value::String(v.into()))
            .ok_or_else(|| invalid("String variables require JSON strings")),
        InputType::Named(name) if enums(name).is_some() => {
            let text = value
                .as_str()
                .filter(|v| enums(name).is_some_and(|items| items.contains(v)))
                .ok_or_else(|| invalid(format!("unsupported {name} variable value")))?;
            Ok(Value::String(text.into()))
        }
        InputType::Named(name) => {
            let expected = fields(name).ok_or_else(|| invalid("unknown input type"))?;
            let input = value
                .as_object()
                .ok_or_else(|| invalid(format!("{name} requires a JSON object")))?;
            reject_unknown(input.keys().map(String::as_str), &expected)?;
            let mut output = Map::new();
            for (field, field_type) in expected {
                let coerced = input
                    .get(field)
                    .map(|v| json_value(v, &field_type))
                    .transpose()?;
                insert_field(&mut output, field, &field_type, coerced)?;
            }
            Ok(Value::Object(output))
        }
        InputType::NonNull(_) => unreachable!("non-null handled before coercion"),
    }
}
fn reject_unknown<'a>(
    input: impl Iterator<Item = &'a str>,
    fields: &[(&str, InputType)],
) -> Result<(), CompileError> {
    let known: BTreeSet<_> = fields.iter().map(|(name, _)| *name).collect();
    if input.into_iter().any(|name| !known.contains(name)) {
        return Err(invalid("unknown input object field"));
    }
    Ok(())
}
fn insert_field(
    output: &mut Map<String, Value>,
    field: &str,
    ty: &InputType,
    value: Option<Value>,
) -> Result<(), CompileError> {
    match value {
        Some(value) => {
            output.insert(field.into(), value);
        }
        None if matches!(ty, InputType::NonNull(_)) => {
            return Err(invalid(format!("required input field {field} is missing")))
        }
        None => {}
    }
    Ok(())
}
