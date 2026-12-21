//! One complete operation lowers to the same semantic IR as a typed JSON request.

use super::{
    coerce::{self, InputType, Variables},
    limits,
};
use crate::{
    property::{
        bound::{BoundModel, BoundQuery},
        PropertyModel, PropertyQuery,
    },
    CompileError, Query,
};
use graphql_parser::query::{Definition, Field, OperationDefinition, Selection, SelectionSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Closed language discriminator for the compiler's GraphQL frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphqlLanguage {
    /// The restricted GraphQL query frontend.
    Graphql,
}

/// Strict transport envelope, with no caller-supplied authority or executable SQL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphqlQuery {
    /// Required literal language discriminator.
    pub language: GraphqlLanguage,
    /// One bounded query operation over exactly one supported root.
    pub document: String,
    /// Declared GraphQL variable values, with no additional supplied names.
    #[serde(default)]
    pub variables: Map<String, Value>,
    /// Exact name of the sole operation when explicitly selected.
    #[serde(default)]
    pub operation_name: Option<String>,
}

/// Existing semantic inputs; frontend syntax is deliberately absent from contracts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GovernedQuery {
    /// Existing recorded-order question without frontend provenance.
    Orders(Query),
    /// Existing property question with the compiler-owned fixed model.
    Property(PropertyQuery),
    /// Retained-byte property query with explicit snapshot intake freshness.
    BoundProperty(BoundQuery),
}

/// Parse a bounded, complete GraphQL question and lower it to governed semantic input.
///
/// # Errors
/// Returns `graphql_*` errors for syntax, operations, selection, variable/input coercion
/// or bounds. Existing domain validation, policy admission and certification happen later.
pub fn lower(input: &GraphqlQuery) -> Result<GovernedQuery, CompileError> {
    if input
        .operation_name
        .as_ref()
        .is_some_and(|name| name.len() > 160)
    {
        return Err(limits::error(
            "graphql_limit_exceeded",
            "operation name exceeds 160 bytes",
        ));
    }
    limits::document(&input.document)?;
    limits::variables(&input.variables)?;
    let document = graphql_parser::parse_query::<String>(&input.document).map_err(|e| {
        limits::error(
            "graphql_parse_error",
            format!("invalid GraphQL document: {e}"),
        )
    })?;
    let [Definition::Operation(operation)] = document.definitions.as_slice() else {
        return Err(limits::error(
            "graphql_operation_not_supported",
            "exactly one query operation and no fragments are supported",
        ));
    };
    let (name, definitions, selection) = match operation {
        OperationDefinition::SelectionSet(selection) => (None, &[][..], selection),
        OperationDefinition::Query(query) => {
            if !query.directives.is_empty() {
                return Err(selection_error());
            }
            (
                query.name.as_deref(),
                query.variable_definitions.as_slice(),
                &query.selection_set,
            )
        }
        _ => {
            return Err(limits::error(
                "graphql_operation_not_supported",
                "mutations and subscriptions are forbidden",
            ))
        }
    };
    if input
        .operation_name
        .as_deref()
        .is_some_and(|requested| Some(requested) != name)
    {
        return Err(limits::error(
            "graphql_operation_name_mismatch",
            "operation_name must exactly match the sole named query",
        ));
    }
    let root = one_field(selection)?;
    let (type_name, leaf_name) =
        match root.name.as_str() {
            "propertyEvidence" => ("PropertyEvidenceInput", "answer"),
            "boundPropertyEvidence" => ("BoundPropertyEvidenceInput", "answer"),
            "recordedOrders" => ("RecordedOrdersInput", "measurements"),
            _ => return Err(limits::error(
                "graphql_root_not_supported",
                "only propertyEvidence, boundPropertyEvidence and recordedOrders roots are supported; no introspection",
            )),
        };
    let leaf = one_field(&root.selection_set)?;
    if leaf.name != leaf_name || !leaf.arguments.is_empty() || !leaf.selection_set.items.is_empty()
    {
        return Err(selection_error());
    }
    let [(argument, value)] = root.arguments.as_slice() else {
        return Err(limits::error(
            "graphql_argument_error",
            "exactly one input argument is required",
        ));
    };
    if argument != "input" {
        return Err(limits::error(
            "graphql_argument_error",
            "only the input argument is supported",
        ));
    }
    let mut variables = Variables::prepare(definitions, &input.variables)?;
    let value = coerce::literal(
        value,
        &InputType::named(type_name).required(),
        &mut variables,
    )?
    .ok_or_else(|| {
        limits::error(
            "graphql_variable_error",
            "required input variable is undefined",
        )
    })?;
    variables.finish()?;
    let mut bounded = Map::new();
    bounded.insert("input".into(), value.clone());
    limits::variables(&bounded)?;
    if root.name == "recordedOrders" {
        return serde_json::from_value(value)
            .map(GovernedQuery::Orders)
            .map_err(|e| {
                limits::error(
                    "graphql_input_error",
                    format!("invalid recorded-orders input: {e}"),
                )
            });
    }
    let mut value = value
        .as_object()
        .cloned()
        .ok_or_else(|| limits::error("graphql_input_error", "property input must be an object"))?;
    if root.name == "boundPropertyEvidence" {
        value.insert(
            "model".into(),
            serde_json::to_value(BoundModel::V1).expect("closed bound model serializes"),
        );
        return serde_json::from_value(Value::Object(value))
            .map(GovernedQuery::BoundProperty)
            .map_err(|e| {
                limits::error(
                    "graphql_input_error",
                    format!("invalid bound property input: {e}"),
                )
            });
    }
    value.insert(
        "model".into(),
        serde_json::to_value(PropertyModel::V1).expect("closed model serializes"),
    );
    serde_json::from_value(Value::Object(value))
        .map(GovernedQuery::Property)
        .map_err(|e| {
            limits::error(
                "graphql_input_error",
                format!("invalid property input: {e}"),
            )
        })
}
fn selection_error() -> CompileError {
    limits::error("graphql_selection_not_supported", "select exactly one root and its complete answer/measurements leaf; aliases, directives, fragments and partial selections are forbidden")
}
fn one_field<'a, 'src>(
    selection: &'a SelectionSet<'src, String>,
) -> Result<&'a Field<'src, String>, CompileError> {
    let [Selection::Field(field)] = selection.items.as_slice() else {
        return Err(selection_error());
    };
    if field.alias.is_some() || !field.directives.is_empty() {
        return Err(selection_error());
    }
    Ok(field)
}
