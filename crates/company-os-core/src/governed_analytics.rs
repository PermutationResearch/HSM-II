//! Governed Analytics request contracts shared by HTTP, tools, and future runtime surfaces.

use crate::deployment_profile::CompanyOsDeploymentProfile;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalyticsQueryRequest<'a> {
    pub raw_sql: Option<&'a str>,
    pub query_key: Option<&'a str>,
    pub query_version: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryAuthority<'a> {
    OperationalRawSql(&'a str),
    Approved {
        query_key: &'a str,
        query_version: i32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryAuthorityError {
    ApprovedQueryRequired,
    AmbiguousAuthority,
    IncompleteApprovedQuery,
    InvalidQueryVersion,
}

impl<'a> AnalyticsQueryRequest<'a> {
    pub fn resolve(
        self,
        profile: CompanyOsDeploymentProfile,
    ) -> Result<QueryAuthority<'a>, QueryAuthorityError> {
        let raw_sql = self
            .raw_sql
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let query_key = self
            .query_key
            .map(str::trim)
            .filter(|value| !value.is_empty());

        if raw_sql.is_some() && (query_key.is_some() || self.query_version.is_some()) {
            return Err(QueryAuthorityError::AmbiguousAuthority);
        }

        if query_key.is_some() || self.query_version.is_some() {
            let (Some(query_key), Some(query_version)) = (query_key, self.query_version) else {
                return Err(QueryAuthorityError::IncompleteApprovedQuery);
            };
            if query_version <= 0 {
                return Err(QueryAuthorityError::InvalidQueryVersion);
            }
            return Ok(QueryAuthority::Approved {
                query_key,
                query_version,
            });
        }

        match (profile, raw_sql) {
            (CompanyOsDeploymentProfile::Operational, Some(sql)) => {
                Ok(QueryAuthority::OperationalRawSql(sql))
            }
            _ => Err(QueryAuthorityError::ApprovedQueryRequired),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterContractError {
    Registry(String),
    Request(String),
}

fn registry_parameter_error(message: impl Into<String>) -> ParameterContractError {
    ParameterContractError::Registry(message.into())
}

fn request_parameter_error(message: impl Into<String>) -> ParameterContractError {
    ParameterContractError::Request(message.into())
}

fn ordered_parameter_names(order: &Value) -> Result<Vec<String>, ParameterContractError> {
    let values = order
        .as_array()
        .ok_or_else(|| registry_parameter_error("parameter_order must be an array"))?;
    let mut names = Vec::with_capacity(values.len());
    let mut unique = BTreeSet::new();
    for value in values {
        let name = value
            .as_str()
            .map(str::trim)
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 128
                    && name.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
                    })
            })
            .ok_or_else(|| {
                registry_parameter_error(
                    "parameter_order entries must be bounded ASCII parameter names",
                )
            })?;
        if !unique.insert(name.to_string()) {
            return Err(registry_parameter_error(
                "parameter_order cannot contain duplicate names",
            ));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

#[allow(clippy::excessive_nesting, reason = "SQL lexical state machine")]
fn positional_placeholders(sql: &str) -> Result<BTreeSet<usize>, ParameterContractError> {
    let bytes = sql.as_bytes();
    let mut found = BTreeSet::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == quote {
                        if index + 1 < bytes.len() && bytes[index + 1] == quote {
                            index += 2;
                        } else {
                            index += 1;
                            break;
                        }
                    } else {
                        index += 1;
                    }
                }
            }
            b'-' if index + 1 < bytes.len() && bytes[index + 1] == b'-' => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                index += 2;
                let mut depth = 1usize;
                while index < bytes.len() && depth > 0 {
                    if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'*' {
                        depth += 1;
                        index += 2;
                    } else if index + 1 < bytes.len()
                        && bytes[index] == b'*'
                        && bytes[index + 1] == b'/'
                    {
                        depth -= 1;
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
            }
            b'$' => {
                let after_dollar = index + 1;
                let mut cursor = after_dollar;
                while cursor < bytes.len()
                    && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
                {
                    cursor += 1;
                }
                if cursor < bytes.len() && bytes[cursor] == b'$' {
                    let delimiter = &bytes[index..=cursor];
                    index = cursor + 1;
                    while index + delimiter.len() <= bytes.len()
                        && &bytes[index..index + delimiter.len()] != delimiter
                    {
                        index += 1;
                    }
                    index = (index + delimiter.len()).min(bytes.len());
                } else if after_dollar < bytes.len() && bytes[after_dollar].is_ascii_digit() {
                    let mut end = after_dollar;
                    while end < bytes.len() && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                    let number = sql[after_dollar..end].parse::<usize>().map_err(|_| {
                        registry_parameter_error("SQL contains an invalid positional placeholder")
                    })?;
                    if number == 0 {
                        return Err(registry_parameter_error(
                            "PostgreSQL positional placeholders start at $1",
                        ));
                    }
                    found.insert(number);
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    Ok(found)
}

fn validate_parameter_value(
    name: &str,
    schema: &Value,
    value: &Value,
) -> Result<(), ParameterContractError> {
    let schema = schema.as_object().ok_or_else(|| {
        registry_parameter_error(format!("schema for parameter {name:?} must be an object"))
    })?;
    const SUPPORTED: [&str; 6] = [
        "type",
        "enum",
        "minLength",
        "maxLength",
        "minimum",
        "maximum",
    ];
    if let Some(keyword) = schema.keys().find(|key| !SUPPORTED.contains(&key.as_str())) {
        return Err(registry_parameter_error(format!(
            "schema for parameter {name:?} uses unsupported keyword {keyword:?}"
        )));
    }
    let expected_type = schema.get("type").and_then(Value::as_str).ok_or_else(|| {
        registry_parameter_error(format!("schema for parameter {name:?} requires one type"))
    })?;
    let matches_type = match expected_type {
        "string" => value.is_string(),
        "integer" => value.as_i64().is_some(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        _ => {
            return Err(registry_parameter_error(format!(
                "schema for parameter {name:?} has unsupported type {expected_type:?}"
            )))
        }
    };
    if value.is_null() || !matches_type {
        return Err(request_parameter_error(format!(
            "parameter {name:?} does not match approved type {expected_type:?}"
        )));
    }
    if let Some(allowed) = schema.get("enum") {
        let allowed = allowed
            .as_array()
            .filter(|values| !values.is_empty())
            .ok_or_else(|| {
                registry_parameter_error(format!("enum for parameter {name:?} must be non-empty"))
            })?;
        if !allowed.contains(value) {
            return Err(request_parameter_error(format!(
                "parameter {name:?} is outside its approved enum"
            )));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if let Some(minimum) = schema.get("minLength") {
            let minimum = minimum.as_u64().ok_or_else(|| {
                registry_parameter_error(format!("minLength for {name:?} must be non-negative"))
            })?;
            if length < minimum {
                return Err(request_parameter_error(format!(
                    "parameter {name:?} is shorter than its approved minimum"
                )));
            }
        }
        if let Some(maximum) = schema.get("maxLength") {
            let maximum = maximum.as_u64().ok_or_else(|| {
                registry_parameter_error(format!("maxLength for {name:?} must be non-negative"))
            })?;
            if length > maximum {
                return Err(request_parameter_error(format!(
                    "parameter {name:?} exceeds its approved maximum length"
                )));
            }
        }
    } else if schema.contains_key("minLength") || schema.contains_key("maxLength") {
        return Err(registry_parameter_error(format!(
            "length constraints require string parameter {name:?}"
        )));
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum") {
            let minimum = minimum.as_f64().ok_or_else(|| {
                registry_parameter_error(format!("minimum for {name:?} must be numeric"))
            })?;
            if number < minimum {
                return Err(request_parameter_error(format!(
                    "parameter {name:?} is below its approved minimum"
                )));
            }
        }
        if let Some(maximum) = schema.get("maximum") {
            let maximum = maximum.as_f64().ok_or_else(|| {
                registry_parameter_error(format!("maximum for {name:?} must be numeric"))
            })?;
            if number > maximum {
                return Err(request_parameter_error(format!(
                    "parameter {name:?} exceeds its approved maximum"
                )));
            }
        }
    } else if schema.contains_key("minimum") || schema.contains_key("maximum") {
        return Err(registry_parameter_error(format!(
            "numeric constraints require numeric parameter {name:?}"
        )));
    }
    Ok(())
}

pub fn validate_approved_parameter_contract(
    sql: &str,
    parameter_order: &Value,
    parameter_schema: &Value,
    parameters: &Value,
) -> Result<Vec<String>, ParameterContractError> {
    let names = ordered_parameter_names(parameter_order)?;
    let expected_positions: BTreeSet<_> = (1..=names.len()).collect();
    if positional_placeholders(sql)? != expected_positions {
        return Err(registry_parameter_error(
            "SQL placeholders must exactly cover the approved parameter order as $1 through $N",
        ));
    }

    let root = parameter_schema
        .as_object()
        .ok_or_else(|| registry_parameter_error("parameter_schema must be a JSON Schema object"))?;
    const ROOT_KEYS: [&str; 4] = ["type", "additionalProperties", "required", "properties"];
    if let Some(keyword) = root.keys().find(|key| !ROOT_KEYS.contains(&key.as_str())) {
        return Err(registry_parameter_error(format!(
            "parameter_schema uses unsupported keyword {keyword:?}"
        )));
    }
    if root.get("type").and_then(Value::as_str) != Some("object")
        || root.get("additionalProperties").and_then(Value::as_bool) != Some(false)
    {
        return Err(registry_parameter_error(
            "parameter_schema must be a closed object schema",
        ));
    }
    let properties = root
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| registry_parameter_error("parameter_schema.properties must be an object"))?;
    let required = root
        .get("required")
        .and_then(Value::as_array)
        .ok_or_else(|| registry_parameter_error("parameter_schema.required must be an array"))?;
    let required: BTreeSet<_> = required
        .iter()
        .map(|value| {
            value.as_str().map(str::to_string).ok_or_else(|| {
                registry_parameter_error("parameter_schema.required entries must be names")
            })
        })
        .collect::<Result<_, _>>()?;
    let expected: BTreeSet<_> = names.iter().cloned().collect();
    let property_names: BTreeSet<_> = properties.keys().cloned().collect();
    if required != expected || property_names != expected {
        return Err(registry_parameter_error(
            "parameter_order, required, and properties must name the same parameters",
        ));
    }
    let object = parameters.as_object().ok_or_else(|| {
        request_parameter_error("analytics query parameters must be a JSON object")
    })?;
    let received: BTreeSet<_> = object.keys().cloned().collect();
    if received != expected {
        return Err(request_parameter_error(
            "parameters must exactly match the approved parameter names",
        ));
    }
    for name in &names {
        validate_parameter_value(name, &properties[name], &object[name])?;
    }
    Ok(names)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovedModelSelection<'a> {
    pub provider: &'a str,
    pub model_id: &'a str,
    pub model_version: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSelectionError {
    MissingPinnedProvider,
    MissingPinnedModelId,
    MissingPinnedModelVersion,
    RequestedModelMismatch { expected: String, requested: String },
    ProviderModelMismatch { expected: String, reported: String },
}

impl<'a> ApprovedModelSelection<'a> {
    pub fn validate(self) -> Result<Self, ModelSelectionError> {
        if self.provider.trim().is_empty() {
            return Err(ModelSelectionError::MissingPinnedProvider);
        }
        if self.model_id.trim().is_empty() {
            return Err(ModelSelectionError::MissingPinnedModelId);
        }
        if self.model_version.trim().is_empty() {
            return Err(ModelSelectionError::MissingPinnedModelVersion);
        }
        Ok(self)
    }

    pub fn permits_provider(self, provider: &str) -> bool {
        self.provider.trim() == provider.trim()
    }

    pub fn validate_request_model(self, requested: &str) -> Result<(), ModelSelectionError> {
        if self.model_id.trim() == requested.trim() {
            Ok(())
        } else {
            Err(ModelSelectionError::RequestedModelMismatch {
                expected: self.model_id.trim().to_string(),
                requested: requested.trim().to_string(),
            })
        }
    }

    pub fn validate_reported_model(self, reported: &str) -> Result<(), ModelSelectionError> {
        if self.model_id.trim() == reported.trim() {
            Ok(())
        } else {
            Err(ModelSelectionError::ProviderModelMismatch {
                expected: self.model_id.trim().to_string(),
                reported: reported.trim().to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnalyticsQueryRequest, ApprovedModelSelection, ModelSelectionError, QueryAuthority,
        QueryAuthorityError,
    };
    use crate::deployment_profile::CompanyOsDeploymentProfile;

    fn raw(sql: &str) -> AnalyticsQueryRequest<'_> {
        AnalyticsQueryRequest {
            raw_sql: Some(sql),
            query_key: None,
            query_version: None,
        }
    }

    fn approved(key: &str, version: i32) -> AnalyticsQueryRequest<'_> {
        AnalyticsQueryRequest {
            raw_sql: None,
            query_key: Some(key),
            query_version: Some(version),
        }
    }

    #[test]
    fn operational_mode_preserves_the_existing_raw_sql_path() {
        assert_eq!(
            raw("SELECT 1").resolve(CompanyOsDeploymentProfile::Operational),
            Ok(QueryAuthority::OperationalRawSql("SELECT 1"))
        );
    }

    #[test]
    fn governed_analytics_requires_an_approved_exact_query_version() {
        assert_eq!(
            approved("finance.monthly-revenue", 7)
                .resolve(CompanyOsDeploymentProfile::GovernedAnalytics),
            Ok(QueryAuthority::Approved {
                query_key: "finance.monthly-revenue",
                query_version: 7,
            })
        );
        assert_eq!(
            raw("SELECT 1").resolve(CompanyOsDeploymentProfile::GovernedAnalytics),
            Err(QueryAuthorityError::ApprovedQueryRequired)
        );
    }

    #[test]
    fn ambiguous_or_incomplete_query_authority_fails_closed() {
        let both = AnalyticsQueryRequest {
            raw_sql: Some("SELECT 1"),
            query_key: Some("finance.monthly-revenue"),
            query_version: Some(7),
        };
        assert_eq!(
            both.resolve(CompanyOsDeploymentProfile::Operational),
            Err(QueryAuthorityError::AmbiguousAuthority)
        );
        assert_eq!(
            AnalyticsQueryRequest {
                raw_sql: None,
                query_key: Some("finance.monthly-revenue"),
                query_version: None,
            }
            .resolve(CompanyOsDeploymentProfile::GovernedAnalytics),
            Err(QueryAuthorityError::IncompleteApprovedQuery)
        );
        assert_eq!(
            approved("finance.monthly-revenue", 0)
                .resolve(CompanyOsDeploymentProfile::GovernedAnalytics),
            Err(QueryAuthorityError::InvalidQueryVersion)
        );
    }

    #[test]
    fn exact_model_selection_refuses_provider_or_model_substitution() {
        let selected = ApprovedModelSelection {
            provider: "openrouter",
            model_id: "openai/gpt-5.2-2026-07-01",
            model_version: "2026-07-01",
        }
        .validate()
        .expect("complete model pin");

        assert!(selected.permits_provider("openrouter"));
        assert!(!selected.permits_provider("ollama"));
        assert!(selected
            .validate_request_model("openai/gpt-5.2-2026-07-01")
            .is_ok());
        assert_eq!(
            selected.validate_reported_model("openai/gpt-5.2"),
            Err(ModelSelectionError::ProviderModelMismatch {
                expected: "openai/gpt-5.2-2026-07-01".to_string(),
                reported: "openai/gpt-5.2".to_string(),
            })
        );
    }

    #[test]
    fn exact_model_selection_requires_provider_model_and_version() {
        assert_eq!(
            ApprovedModelSelection {
                provider: "",
                model_id: "model",
                model_version: "v1",
            }
            .validate(),
            Err(ModelSelectionError::MissingPinnedProvider)
        );
        assert_eq!(
            ApprovedModelSelection {
                provider: "openrouter",
                model_id: "model",
                model_version: "",
            }
            .validate(),
            Err(ModelSelectionError::MissingPinnedModelVersion)
        );
    }

    #[test]
    fn approved_parameter_contract_binds_closed_schema_in_positional_order() {
        let order = serde_json::json!(["region", "minimum"]);
        let schema = serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["region", "minimum"],
            "properties": {
                "region": {"type": "string", "minLength": 2, "maxLength": 8},
                "minimum": {"type": "integer", "minimum": 0, "maximum": 1000}
            }
        });
        let parameters = serde_json::json!({"region": "NA", "minimum": 25});

        assert_eq!(
            super::validate_approved_parameter_contract(
                "SELECT * FROM revenue WHERE region=$1 AND amount >= $2",
                &order,
                &schema,
                &parameters,
            ),
            Ok(vec!["region".to_string(), "minimum".to_string()])
        );
    }

    #[test]
    fn approved_parameter_contract_rejects_placeholder_or_schema_drift() {
        let order = serde_json::json!(["region", "minimum"]);
        let schema = serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["region", "minimum"],
            "properties": {
                "region": {"type": "string"},
                "minimum": {"type": "integer"}
            }
        });
        let parameters = serde_json::json!({"region": "NA", "minimum": 25});

        assert!(matches!(
            super::validate_approved_parameter_contract(
                "SELECT '$99' AS literal -- $88\n WHERE region=$1 AND amount >= $3",
                &order,
                &schema,
                &parameters,
            ),
            Err(super::ParameterContractError::Registry(_))
        ));
        assert!(matches!(
            super::validate_approved_parameter_contract(
                "SELECT * FROM revenue WHERE region=$1 AND amount >= $2",
                &serde_json::json!(["region", "region"]),
                &schema,
                &parameters,
            ),
            Err(super::ParameterContractError::Registry(_))
        ));
        assert!(matches!(
            super::validate_approved_parameter_contract(
                "SELECT * FROM revenue WHERE region=$1 AND amount >= $2",
                &order,
                &serde_json::json!({
                    "type": "object",
                    "additionalProperties": true,
                    "required": ["region", "minimum"],
                    "properties": {
                        "region": {"type": "string"},
                        "minimum": {"type": "integer"}
                    }
                }),
                &parameters,
            ),
            Err(super::ParameterContractError::Registry(_))
        ));
    }

    #[test]
    fn approved_parameter_contract_enforces_value_constraints() {
        let order = serde_json::json!(["region", "minimum"]);
        let schema = serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["region", "minimum"],
            "properties": {
                "region": {"type": "string", "enum": ["NA", "EU"]},
                "minimum": {"type": "integer", "minimum": 0, "maximum": 1000}
            }
        });

        assert!(matches!(
            super::validate_approved_parameter_contract(
                "SELECT * FROM revenue WHERE region=$1 AND amount >= $2",
                &order,
                &schema,
                &serde_json::json!({"region": "APAC", "minimum": -1}),
            ),
            Err(super::ParameterContractError::Request(_))
        ));
    }
}

#[cfg(test)]
mod registry_database_tests {
    use sqlx::{PgPool, Row};
    use uuid::Uuid;

    const REGISTRY_MIGRATION: &str =
        include_str!("../../../migrations/20260812050000__governed_analytics_query_registry.sql");

    async fn install_prerequisites(pool: &PgPool) {
        sqlx::raw_sql(
            r#"CREATE TABLE companies(id UUID PRIMARY KEY DEFAULT gen_random_uuid());
               CREATE FUNCTION app_current_company_id() RETURNS uuid
               LANGUAGE sql STABLE AS $$
                   SELECT nullif(current_setting('app.current_company_id', true), '')::uuid
               $$;"#,
        )
        .execute(pool)
        .await
        .expect("install registry prerequisites");
    }

    #[sqlx::test]
    async fn approved_query_versions_and_execution_receipts_are_append_only(pool: PgPool) {
        install_prerequisites(&pool).await;
        sqlx::raw_sql(REGISTRY_MIGRATION)
            .execute(&pool)
            .await
            .expect("install governed analytics registry");

        let company_id: Uuid =
            sqlx::query_scalar("INSERT INTO companies DEFAULT VALUES RETURNING id")
                .fetch_one(&pool)
                .await
                .expect("seed company");
        let definition_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_analytics_query_definitions
                   (company_id, query_key, created_by)
               VALUES ($1, 'finance.monthly-revenue', 'owner')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("insert query identity");
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_analytics_query_versions
                   (company_id, definition_id, version, sql_text, sql_digest,
                    parameter_order, parameter_schema, result_schema, units,
                    ontology_version, definition_versions, validation_policy, created_by)
               VALUES ($1, $2, 1, 'SELECT 1::bigint AS revenue', $3,
                       '[]', '{"type":"object","additionalProperties":false}',
                       '{"type":"array"}', '{"revenue":"USD"}', 'finance-ontology-v3',
                       '{"revenue":"metric-revenue-v5"}',
                       '{"completeness":"required","freshness_seconds":86400,"reconciliation":"required"}',
                       'owner')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .fetch_one(&pool)
        .await
        .expect("insert immutable query version");

        let first = sqlx::query(
            r#"INSERT INTO company_analytics_query_approval_events
                   (company_id, definition_id, version_id, status, evidence, created_by)
               VALUES ($1, $2, $3, 'draft', '{}', 'owner')
               RETURNING sequence, status"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .fetch_one(&pool)
        .await
        .expect("record draft event");
        assert_eq!(first.get::<i32, _>("sequence"), 1);
        assert_eq!(first.get::<String, _>("status"), "draft");
        let approved_sequence: i32 = sqlx::query_scalar(
            r#"INSERT INTO company_analytics_query_approval_events
                   (company_id, definition_id, version_id, status, evidence, created_by)
               VALUES ($1, $2, $3, 'approved', '{"review":"four-eyes"}', 'approver')
               RETURNING sequence"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .fetch_one(&pool)
        .await
        .expect("approve query version");
        assert_eq!(approved_sequence, 2);

        let direct_approval = sqlx::query(
            r#"INSERT INTO company_analytics_query_approval_events
                   (company_id, definition_id, version_id, status, evidence, created_by)
               VALUES ($1, $2, gen_random_uuid(), 'approved', '{}', 'attacker')"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .execute(&pool)
        .await;
        assert!(
            direct_approval.is_err(),
            "approval cannot bypass its version/event history"
        );

        assert!(
            sqlx::query(
                "UPDATE company_analytics_query_versions SET sql_text='SELECT 2' WHERE id=$1"
            )
            .bind(version_id)
            .execute(&pool)
            .await
            .is_err(),
            "approved SQL versions must be immutable"
        );

        let approval_event_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_analytics_query_approval_events WHERE version_id=$1 AND sequence=2",
        )
        .bind(version_id)
        .fetch_one(&pool)
        .await
        .expect("load approval event");
        let execution_receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_analytics_query_execution_receipts
                   (company_id, request_id, principal, permission_context, permission_digest,
                    query_definition_id, query_version_id, approval_event_id, approval_sequence,
                    query_key, query_version, sql_digest,
                    bound_parameters, parameters_digest, data_snapshot, data_snapshot_digest,
                    result, result_digest, validation_state, quality_state, warnings)
               VALUES ($1, gen_random_uuid(), 'owner', '{}', $5,
                       $2, $3, $4, 2, 'finance.monthly-revenue', 1, $5,
                       '{}', $5, 'snapshot-1', $5, '[{"revenue":1}]', $5,
                       '{"status":"validated"}', '{"status":"pass"}', '[]')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .bind(approval_event_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .fetch_one(&pool)
        .await
        .expect("insert execution receipt while approval is current");
        assert!(
            sqlx::query("DELETE FROM company_analytics_query_execution_receipts WHERE id=$1")
                .bind(execution_receipt_id)
                .execute(&pool)
                .await
                .is_err(),
            "execution receipts must be append-only"
        );

        sqlx::query(
            r#"INSERT INTO company_analytics_query_approval_events
                   (company_id, definition_id, version_id, status, evidence, created_by)
               VALUES ($1, $2, $3, 'retired', '{"reason":"superseded"}', 'approver')"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .execute(&pool)
        .await
        .expect("retire approved query version");

        let retired_execution = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_analytics_query_execution_receipts
                   (company_id, request_id, principal, permission_context, permission_digest,
                    query_definition_id, query_version_id, approval_event_id, approval_sequence,
                    query_key, query_version, sql_digest,
                    bound_parameters, parameters_digest, data_snapshot, data_snapshot_digest,
                    result, result_digest, validation_state, quality_state, warnings)
               VALUES ($1, gen_random_uuid(), 'owner', '{}', $5,
                       $2, $3, $4, 2, 'finance.monthly-revenue', 1, $5,
                       '{}', $5, 'snapshot-1', $5, '[{"revenue":1}]', $5,
                       '{"status":"validated"}', '{"status":"pass"}', '[]')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .bind(approval_event_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .fetch_one(&pool)
        .await;
        assert!(
            retired_execution.is_err(),
            "a retired approval event must not authorize a new execution receipt"
        );
    }
}
