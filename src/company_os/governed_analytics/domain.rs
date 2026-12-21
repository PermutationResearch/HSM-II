//! Runtime dispatch between closed compiler domains, without accepting SQL from callers.

use super::{evidence, policy};
use axum::{http::StatusCode, Json};
use company_os_governed_compiler::property::bound as bound_contract;
use company_os_governed_compiler::{
    self as orders, graphql, property, CompileContext, QueryDefinition,
};
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

type HttpError = (StatusCode, Json<Value>);

const PROPERTY_MODEL: &str = "company_os.property_evidence.v1";

#[derive(Debug, Clone)]
pub(super) enum DomainRequest {
    Orders(orders::CompileRequest),
    Property(property::PropertyCompileRequest),
    BoundProperty(bound_contract::BoundCompileRequest),
}

pub(super) struct DomainContract {
    pub request: DomainRequest,
    pub model_digest: String,
    pub semantic_manifest: Value,
    pub required_execution_limit: usize,
}

pub(super) struct DomainCandidate {
    pub serialized: Value,
    pub query_definition: QueryDefinition,
    pub parameters: Value,
    pub request_digest: String,
    pub compiler_version: String,
}

fn compile_error(error: orders::CompileError) -> HttpError {
    policy::refusal(error.code(), StatusCode::BAD_REQUEST, &error.to_string())
}

fn invalid_contract(error: impl std::fmt::Display) -> HttpError {
    policy::refusal(
        "compiled_contract_invalid",
        StatusCode::CONFLICT,
        &error.to_string(),
    )
}

pub(super) fn contract(validation_policy: &Value) -> Result<DomainContract, HttpError> {
    let model = validation_policy
        .get(orders::EXECUTION_CONTRACT_KEY)
        .and_then(|contract| contract.pointer("/request/query/model"));
    if model.and_then(Value::as_str) == Some(bound_contract::MODEL_VERSION) {
        let contract =
            bound_contract::compiled_contract(validation_policy).map_err(invalid_contract)?;
        Ok(DomainContract {
            request: DomainRequest::BoundProperty(contract.request),
            model_digest: contract.model_digest,
            semantic_manifest: json!(contract.semantic_manifest),
            required_execution_limit: contract.required_execution_limit,
        })
    } else if model.is_some() {
        let contract = property::compiled_contract(validation_policy).map_err(invalid_contract)?;
        Ok(DomainContract {
            request: DomainRequest::Property(contract.request),
            model_digest: contract.model_digest,
            semantic_manifest: json!(contract.semantic_manifest),
            required_execution_limit: contract.required_execution_limit,
        })
    } else {
        let contract = orders::compiled_contract(validation_policy).map_err(invalid_contract)?;
        Ok(DomainContract {
            request: DomainRequest::Orders(contract.request),
            model_digest: contract.model_digest,
            semantic_manifest: json!(contract.semantic_manifest),
            required_execution_limit: contract.required_execution_limit,
        })
    }
}

impl DomainRequest {
    pub(super) fn from_query(context: CompileContext, query: Value) -> Result<Self, HttpError> {
        if query.get("language").is_some() {
            let query: graphql::GraphqlQuery = serde_json::from_value(query).map_err(|error| {
                policy::refusal(
                    "invalid_graphql_request",
                    StatusCode::BAD_REQUEST,
                    &format!("invalid GraphQL envelope: {error}"),
                )
            })?;
            // Lower only the business question. Authority always comes from the
            // authenticated context, and equivalent frontends retain one identity.
            return match graphql::lower(&query).map_err(compile_error)? {
                graphql::GovernedQuery::Orders(query) => {
                    Ok(Self::Orders(orders::CompileRequest { context, query }))
                }
                graphql::GovernedQuery::Property(query) => {
                    Ok(Self::Property(property::PropertyCompileRequest {
                        context,
                        query,
                    }))
                }
                graphql::GovernedQuery::BoundProperty(query) => {
                    Ok(Self::BoundProperty(bound_contract::BoundCompileRequest {
                        context,
                        query,
                    }))
                }
            };
        }
        if query.get("model").and_then(Value::as_str) == Some(bound_contract::MODEL_VERSION) {
            let query = serde_json::from_value(query).map_err(|error| {
                policy::refusal(
                    "invalid_compile_request",
                    StatusCode::BAD_REQUEST,
                    &format!("invalid bound property question: {error}"),
                )
            })?;
            return Ok(Self::BoundProperty(bound_contract::BoundCompileRequest {
                context,
                query,
            }));
        }
        if query.get("model").is_some() {
            if query.get("model").and_then(Value::as_str) != Some(PROPERTY_MODEL) {
                return Err(policy::refusal(
                    "unsupported_model",
                    StatusCode::BAD_REQUEST,
                    "the requested semantic model is not supported",
                ));
            }
            let query = serde_json::from_value(query).map_err(|error| {
                policy::refusal(
                    "invalid_compile_request",
                    StatusCode::BAD_REQUEST,
                    &format!("invalid property question: {error}"),
                )
            })?;
            Ok(Self::Property(property::PropertyCompileRequest {
                context,
                query,
            }))
        } else {
            let query = serde_json::from_value(query).map_err(|error| {
                policy::refusal(
                    "invalid_compile_request",
                    StatusCode::BAD_REQUEST,
                    &format!("invalid recorded-orders question: {error}"),
                )
            })?;
            Ok(Self::Orders(orders::CompileRequest { context, query }))
        }
    }

    pub(super) fn context(&self) -> &CompileContext {
        match self {
            Self::Orders(request) => &request.context,
            Self::Property(request) => &request.context,
            Self::BoundProperty(request) => &request.context,
        }
    }

    pub(super) fn snapshot_id(&self) -> Option<Uuid> {
        match self {
            Self::Orders(_) => None,
            Self::Property(request) => Some(request.query.snapshot_id),
            Self::BoundProperty(request) => Some(request.query.snapshot_id),
        }
    }

    pub(super) fn policy_scopes(&self) -> Vec<&'static str> {
        match self {
            Self::Orders(request) => {
                let mut scopes = vec!["analysis", "metric", "order"];
                if request
                    .query
                    .dimensions
                    .contains(&orders::Dimension::CustomerSegment)
                {
                    scopes.push("customer");
                }
                scopes
            }
            Self::Property(request) => request.query.question.policy_scopes(),
            Self::BoundProperty(request) => request.query.question.policy_scopes(),
        }
    }

    pub(super) fn value_encoding(&self) -> &'static str {
        match self {
            Self::Orders(_) => "decimal_string",
            Self::Property(_) | Self::BoundProperty(_) => "structured_evidence",
        }
    }

    pub(super) fn canonicalize_rows(&self, rows: &mut [Value]) {
        match self {
            Self::Orders(_) => {
                for row in rows {
                    if let Some(Value::String(value)) = row.get_mut("value") {
                        if let Ok(canonical) = orders::canonical_decimal(value) {
                            *value = canonical;
                        }
                    }
                }
            }
            Self::Property(request) => {
                // Successful normalization preserves every documentary fact;
                // only the runtime freshness column is outside that typed row.
                // Leave malformed output intact so it reaches the failed receipt.
                if let Ok(canonical) = property::normalize_rows(request, rows) {
                    if canonical.len() == rows.len() {
                        for (row, mut canonical) in rows.iter_mut().zip(canonical) {
                            if let Some(as_of) = row.get("as_of") {
                                canonical["as_of"] = as_of.clone();
                            }
                            *row = canonical;
                        }
                    }
                }
            }
            Self::BoundProperty(request) => {
                if let Ok(canonical) = bound_contract::normalize_rows(request, rows) {
                    for (row, mut canonical) in rows.iter_mut().zip(canonical) {
                        if let Some(as_of) = row.get("as_of") {
                            canonical["as_of"] = as_of.clone();
                        }
                        *row = canonical;
                    }
                }
            }
        }
    }

    pub(super) fn normalize_rows(&self, rows: &[Value]) -> Result<Vec<Value>, HttpError> {
        match self {
            Self::Orders(request) => orders::normalize_measurements(request, rows)
                .map(|rows| rows.into_iter().map(|row| json!(row)).collect())
                .map_err(compile_error),
            Self::Property(request) => {
                property::normalize_rows(request, rows).map_err(compile_error)
            }
            Self::BoundProperty(request) => {
                bound_contract::normalize_rows(request, rows).map_err(compile_error)
            }
        }
    }

    async fn property_evidence_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<property::PropertyEvidence, HttpError> {
        let Self::Property(request) = self else {
            return Err(invalid_contract(
                "property evidence requested for another domain",
            ));
        };
        let snapshot = evidence::property_snapshot_tx(
            tx,
            request.context.company_id,
            request.context.source_id,
            request.query.snapshot_id,
        )
        .await?;
        let evidence = serde_json::from_value(snapshot.evidence).map_err(|error| {
            policy::refusal(
                "property_evidence_invalid",
                StatusCode::BAD_REQUEST,
                &format!("the property evidence manifest is invalid: {error}"),
            )
        })?;
        property::validate_snapshot_for_query(
            request,
            &evidence,
            &snapshot.captured_at.to_rfc3339(),
        )
        .map_err(compile_error)?;
        Ok(evidence)
    }

    pub(super) async fn compile_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<DomainCandidate, HttpError> {
        match self {
            Self::Orders(request) => {
                let candidate = orders::compile(request).map_err(compile_error)?;
                Ok(DomainCandidate {
                    serialized: json!(candidate),
                    query_definition: candidate.query_definition,
                    parameters: candidate.parameters,
                    request_digest: candidate.request_digest,
                    compiler_version: candidate.compiler_version.to_string(),
                })
            }
            Self::Property(request) => {
                let evidence = self.property_evidence_tx(tx).await?;
                let candidate = property::compile(request, &evidence).map_err(compile_error)?;
                Ok(DomainCandidate {
                    serialized: json!(candidate),
                    query_definition: candidate.query_definition,
                    parameters: candidate.parameters,
                    request_digest: candidate.request_digest,
                    compiler_version: candidate.compiler_version.to_string(),
                })
            }
            Self::BoundProperty(request) => {
                let source = super::bound::load_tx(tx, request).await?;
                let candidate =
                    bound_contract::compile(request, &source.evidence, &source.bindings)
                        .map_err(compile_error)?;
                Ok(DomainCandidate {
                    serialized: json!(candidate),
                    query_definition: candidate.query_definition,
                    parameters: candidate.parameters,
                    request_digest: candidate.request_digest,
                    compiler_version: candidate.compiler_version.to_string(),
                })
            }
        }
    }

    pub(super) async fn validate_measurement_set_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        value: Value,
    ) -> Result<Value, HttpError> {
        match self {
            Self::Orders(request) => {
                let mut set: orders::MeasurementSet =
                    serde_json::from_value(value).map_err(invalid_contract)?;
                set.rows =
                    orders::validate_measurement_set(request, &set).map_err(compile_error)?;
                Ok(json!(set))
            }
            Self::Property(request) => {
                let evidence = self.property_evidence_tx(tx).await?;
                let mut set: property::PropertyMeasurementSet =
                    serde_json::from_value(value).map_err(invalid_contract)?;
                set.rows = property::validate_measurement_set(request, &evidence, &set)
                    .map_err(compile_error)?;
                Ok(json!(set))
            }
            Self::BoundProperty(request) => {
                let source = super::bound::load_tx(tx, request).await?;
                let mut set: property::PropertyMeasurementSet =
                    serde_json::from_value(value).map_err(invalid_contract)?;
                set.rows = bound_contract::validate_measurement_set(
                    request,
                    &source.evidence,
                    &source.bindings,
                    &set,
                )
                .map_err(compile_error)?;
                Ok(json!(set))
            }
        }
    }

    pub(super) fn has_bound_freshness(&self) -> bool {
        matches!(self, Self::BoundProperty(_))
    }

    pub(super) async fn validate_bound_rows_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        rows: &[Value],
    ) -> Result<(), HttpError> {
        if let Self::BoundProperty(request) = self {
            super::bound::validate_rows_tx(tx, request, rows).await?;
        }
        Ok(())
    }

    pub(super) async fn integrity_context_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<Value, HttpError> {
        match self {
            Self::BoundProperty(request) => super::bound::integrity_context_tx(tx, request).await,
            _ => Ok(Value::Null),
        }
    }

    pub(super) fn bind_parameters(&mut self, parameters: &Value) -> Result<(), HttpError> {
        if let Self::Orders(request) = self {
            let string = |name: &str| {
                parameters
                    .get(name)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| {
                        policy::refusal(
                            "invalid_query_parameters",
                            StatusCode::BAD_REQUEST,
                            "compiled parameters must be strings",
                        )
                    })
            };
            request.query.recorded_from = string("recorded_from")?;
            request.query.recorded_to = string("recorded_to")?;
            if request.query.status.is_some() {
                request.query.status = Some(string("status")?);
            }
        }
        Ok(())
    }
}
