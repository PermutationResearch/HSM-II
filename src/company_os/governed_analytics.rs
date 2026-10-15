//! Approved-query execution and canonical numerical-result receipts.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Row, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db};

const DEFAULT_QUERY_LIMIT: i64 = 100;
const MAX_QUERY_LIMIT: i64 = 500;
const QUERY_TIMEOUT_SECS: u64 = 30;

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/governed-analytics/query",
        post(execute_approved_query),
    )
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovedQueryBody {
    query_key: String,
    query_version: i32,
    #[serde(default = "empty_object")]
    parameters: Value,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    request_id: Option<Uuid>,
    #[serde(default)]
    trace_id: Option<Uuid>,
}

#[derive(Debug, FromRow)]
struct ApprovedQueryDefinition {
    definition_id: Uuid,
    version_id: Uuid,
    approval_event_id: Uuid,
    approval_sequence: i32,
    query_key: String,
    query_version: i32,
    sql_text: String,
    sql_digest: String,
    parameter_order: SqlxJson<Value>,
    parameter_schema: SqlxJson<Value>,
    result_schema: SqlxJson<Value>,
    units: SqlxJson<Value>,
    ontology_version: String,
    ontology_entities: SqlxJson<Value>,
    ontology_relationships: SqlxJson<Value>,
    definition_versions: SqlxJson<Value>,
    validation_policy: SqlxJson<Value>,
}

#[derive(Debug)]
struct ValidationOutcome {
    accepted: bool,
    validation_state: Value,
    quality_state: Value,
    warnings: Value,
}

fn digest_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn digest_json(value: &Value) -> String {
    digest_bytes(&super::event_signatures::canonical_json_bytes(value))
}

fn api_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.into() })))
}

async fn load_approved_query(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    query_key: &str,
    query_version: i32,
) -> Result<ApprovedQueryDefinition, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, ApprovedQueryDefinition>(
        r#"SELECT d.id AS definition_id,
                  v.id AS version_id,
                  approval.id AS approval_event_id,
                  approval.sequence AS approval_sequence,
                  d.query_key,
                  v.version AS query_version,
                  v.sql_text,
                  v.sql_digest,
                  v.parameter_order,
                  v.parameter_schema,
                  v.result_schema,
                  v.units,
                  v.ontology_version,
                  v.ontology_entities,
                  v.ontology_relationships,
                  v.definition_versions,
                  v.validation_policy
             FROM company_analytics_query_definitions d
             JOIN company_analytics_query_versions v
               ON v.company_id=d.company_id AND v.definition_id=d.id
             JOIN LATERAL (
                 SELECT id, sequence, status
                   FROM company_analytics_query_approval_events e
                  WHERE e.company_id=v.company_id AND e.version_id=v.id
                  ORDER BY e.sequence DESC
                  LIMIT 1
             ) approval ON approval.status='approved'
            WHERE d.company_id=$1 AND d.query_key=$2 AND v.version=$3"#,
    )
    .bind(company_id)
    .bind(query_key)
    .bind(query_version)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load approved analytics query", error))?
    .ok_or_else(|| {
        api_error(
            StatusCode::NOT_FOUND,
            "exact approved analytics query/version not found",
        )
    })
}

fn ontology_contract(
    definition: &ApprovedQueryDefinition,
) -> Result<company_os_core::governed_intelligence::OntologyContract, String> {
    let strings = |value: &Value, field: &str| -> Result<Vec<String>, String> {
        value
            .as_array()
            .ok_or_else(|| format!("{field} must be a JSON array"))?
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| format!("{field} entries must be non-empty strings"))
            })
            .collect()
    };
    let definitions = definition
        .definition_versions
        .0
        .as_object()
        .ok_or_else(|| "definition_versions must be an object".to_string())?
        .iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|version| (key.clone(), version.to_string()))
                .ok_or_else(|| "definition_versions values must be strings".to_string())
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let ontology = company_os_core::governed_intelligence::OntologyContract::new(
        &definition.ontology_version,
        strings(&definition.ontology_entities.0, "ontology_entities")?,
        strings(
            &definition.ontology_relationships.0,
            "ontology_relationships",
        )?,
        definitions,
    );
    ontology.validate().map_err(|error| error.to_string())?;
    Ok(ontology)
}

fn validate_definition_integrity(
    definition: &ApprovedQueryDefinition,
) -> Result<(), (StatusCode, Json<Value>)> {
    super::schema_catalog::validate_select_only_sql(&definition.sql_text)
        .map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    let actual_digest = digest_bytes(definition.sql_text.as_bytes());
    if actual_digest != definition.sql_digest {
        return Err(api_error(
            StatusCode::CONFLICT,
            "approved analytics SQL digest does not match immutable SQL",
        ));
    }
    ontology_contract(definition).map_err(|error| api_error(StatusCode::CONFLICT, error))?;
    Ok(())
}

fn validate_parameter_contract(
    definition: &ApprovedQueryDefinition,
    parameters: &Value,
) -> Result<Vec<String>, (StatusCode, Json<Value>)> {
    company_os_core::governed_analytics::validate_approved_parameter_contract(
        &definition.sql_text,
        &definition.parameter_order.0,
        &definition.parameter_schema.0,
        parameters,
    )
    .map_err(|error| match error {
        company_os_core::governed_analytics::ParameterContractError::Registry(message) => {
            api_error(StatusCode::CONFLICT, message)
        }
        company_os_core::governed_analytics::ParameterContractError::Request(message) => {
            api_error(StatusCode::BAD_REQUEST, message)
        }
    })
}

async fn run_typed_query(
    tx: &mut Transaction<'_, Postgres>,
    definition: &ApprovedQueryDefinition,
    parameters: &Value,
    parameter_names: &[String],
    limit: i64,
) -> Result<Vec<Value>, (StatusCode, Json<Value>)> {
    let sql = definition.sql_text.trim().trim_end_matches(';').trim();
    let wrapped = format!(
        "SELECT to_jsonb(__hsm_approved_row) AS row FROM ({sql}) AS __hsm_approved_row LIMIT {limit}"
    );
    let object = parameters
        .as_object()
        .expect("parameter contract established object");
    let mut query = sqlx::query_scalar::<_, SqlxJson<Value>>(&wrapped);
    for name in parameter_names {
        query = match &object[name] {
            Value::String(value) => query.bind(value),
            Value::Number(value) if value.as_i64().is_some() => {
                query.bind(value.as_i64().expect("guarded integer"))
            }
            Value::Number(value) => query.bind(value.as_f64().expect("JSON number")),
            Value::Bool(value) => query.bind(*value),
            Value::Object(_) | Value::Array(_) => query.bind(SqlxJson(object[name].clone())),
            Value::Null => unreachable!("null parameters were rejected"),
        };
    }
    let rows = tokio::time::timeout(
        std::time::Duration::from_secs(QUERY_TIMEOUT_SECS),
        query.fetch_all(&mut **tx),
    )
    .await
    .map_err(|_| {
        api_error(
            StatusCode::GATEWAY_TIMEOUT,
            "approved analytics query timeout",
        )
    })?
    .map_err(|error| api_error(StatusCode::BAD_REQUEST, error.to_string()))?;
    Ok(rows.into_iter().map(|row| row.0).collect())
}

fn required_result_columns(definition: &ApprovedQueryDefinition) -> Result<Vec<&str>, String> {
    definition
        .result_schema
        .0
        .get("required")
        .and_then(Value::as_array)
        .ok_or_else(|| "result_schema.required must name every required result column".to_string())?
        .iter()
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| "result_schema.required entries must be strings".to_string())
        })
        .collect()
}

fn allowed_result_columns(
    definition: &ApprovedQueryDefinition,
) -> Result<BTreeSet<String>, String> {
    let properties = definition
        .result_schema
        .0
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| "result_schema.properties must allowlist every result column".to_string())?;
    if properties.is_empty() {
        return Err("result_schema.properties must not be empty".to_string());
    }
    Ok(properties.keys().cloned().collect())
}

async fn validate_result(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition: &ApprovedQueryDefinition,
    rows: &[Value],
) -> ValidationOutcome {
    let mut failures = Vec::new();
    let mut warnings = Vec::new();
    let policy = &definition.validation_policy.0;
    let allowed_columns = match allowed_result_columns(definition) {
        Ok(columns) => Some(columns),
        Err(error) => {
            failures.push(error);
            None
        }
    };

    let min_rows = policy
        .pointer("/completeness/min_rows")
        .and_then(Value::as_u64);
    match min_rows {
        Some(minimum) if rows.len() < minimum as usize => failures.push(format!(
            "completeness failed: {} rows is below approved minimum {minimum}",
            rows.len()
        )),
        Some(_) => {}
        None => failures.push("validation policy lacks completeness.min_rows".to_string()),
    }
    if let Some(maximum) = policy
        .pointer("/completeness/max_rows")
        .and_then(Value::as_u64)
    {
        if rows.len() > maximum as usize {
            failures.push(format!(
                "completeness failed: {} rows exceeds approved maximum {maximum}",
                rows.len()
            ));
        }
    }

    match required_result_columns(definition) {
        Ok(required) => {
            for (index, row) in rows.iter().enumerate() {
                let Some(object) = row.as_object() else {
                    failures.push(format!("result row {index} is not an object"));
                    continue;
                };
                if let Some(allowed) = &allowed_columns {
                    if let Some(column) = object.keys().find(|column| !allowed.contains(*column)) {
                        failures.push(format!(
                            "result row {index} contains a column outside the approved result allowlist: {column:?}"
                        ));
                    }
                }
                for column in &required {
                    if !object.contains_key(*column) || object[*column].is_null() {
                        failures.push(format!(
                            "result row {index} lacks required non-null column {column:?}"
                        ));
                    }
                }
            }
        }
        Err(error) => failures.push(error),
    }

    let units = definition.units.0.as_object();
    for (index, row) in rows.iter().enumerate() {
        if let Some(object) = row.as_object() {
            for (column, value) in object {
                if value.is_number()
                    && units
                        .and_then(|units| units.get(column))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_none_or(str::is_empty)
                {
                    failures.push(format!(
                        "numeric result {column:?} in row {index} has no approved unit"
                    ));
                }
            }
        }
    }

    match (
        policy
            .pointer("/freshness/as_of_column")
            .and_then(Value::as_str),
        policy
            .pointer("/freshness/max_age_seconds")
            .and_then(Value::as_i64),
    ) {
        (Some(column), Some(max_age)) if max_age >= 0 => {
            for (index, row) in rows.iter().enumerate() {
                let timestamp = row
                    .get(column)
                    .and_then(Value::as_str)
                    .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                    .map(|value| value.with_timezone(&Utc));
                match timestamp {
                    Some(as_of)
                        if Utc::now().signed_duration_since(as_of).num_seconds() <= max_age => {}
                    Some(_) => failures.push(format!(
                        "row {index} is stale under the approved freshness policy"
                    )),
                    None => failures.push(format!(
                        "row {index} lacks parseable freshness column {column:?}"
                    )),
                }
            }
        }
        (Some(_), Some(max_age)) => failures.push(format!(
            "validation policy freshness.max_age_seconds is negative ({max_age}); it must be >= 0"
        )),
        _ => failures
            .push("validation policy lacks freshness.as_of_column/max_age_seconds".to_string()),
    }

    let requested_checks = policy
        .get("quality_checks")
        .and_then(Value::as_array)
        .cloned();
    let mut check_results = Vec::new();
    match requested_checks {
        Some(checks) if !checks.is_empty() => {
            for check in checks {
                let entity_kind = check.get("entity_kind").and_then(Value::as_str);
                let check_key = check.get("check_key").and_then(Value::as_str);
                let (Some(entity_kind), Some(check_key)) = (entity_kind, check_key) else {
                    failures.push(
                        "quality check references require entity_kind and check_key".to_string(),
                    );
                    continue;
                };
                match sqlx::query(
                    r#"SELECT status, severity, result, last_run_at
                         FROM company_data_quality_checks
                        WHERE company_id=$1 AND entity_kind=$2 AND check_key=$3"#,
                )
                .bind(company_id)
                .bind(entity_kind)
                .bind(check_key)
                .fetch_optional(&mut **tx)
                .await
                {
                    Ok(Some(row)) => {
                        let status: String = row.get("status");
                        let severity: String = row.get("severity");
                        let result: SqlxJson<Value> = row.get("result");
                        let last_run_at: Option<DateTime<Utc>> = row.get("last_run_at");
                        check_results.push(json!({
                            "entity_kind": entity_kind,
                            "check_key": check_key,
                            "status": status,
                            "severity": severity,
                            "result": result.0,
                            "last_run_at": last_run_at,
                        }));
                        if status != "pass" {
                            failures.push(format!(
                                "quality check {entity_kind}/{check_key} is {status}, not pass"
                            ));
                        }
                    }
                    Ok(None) => failures.push(format!(
                        "required quality check {entity_kind}/{check_key} does not exist"
                    )),
                    Err(error) => failures.push(format!("quality lookup failed: {error}")),
                }
            }
        }
        Some(_) => {
            if policy
                .get("no_quality_checks_reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .is_none_or(str::is_empty)
            {
                failures.push(
                    "empty quality_checks requires an approved no_quality_checks_reason"
                        .to_string(),
                );
            } else {
                warnings.push("approved policy declares no applicable quality checks".to_string());
            }
        }
        None => failures.push("validation policy lacks quality_checks".to_string()),
    }

    match policy.get("reconciliation") {
        Some(reconciliation) if reconciliation.get("required") == Some(&Value::Bool(true)) => {
            let key = reconciliation.get("check_key").and_then(Value::as_str);
            if key.is_none()
                || !check_results.iter().any(|result| {
                    result.get("check_key").and_then(Value::as_str) == key
                        && result.get("status").and_then(Value::as_str) == Some("pass")
                })
            {
                failures.push(
                    "required reconciliation does not reference a passing quality check"
                        .to_string(),
                );
            }
        }
        Some(reconciliation)
            if reconciliation.get("required") == Some(&Value::Bool(false))
                && reconciliation
                    .get("reason")
                    .and_then(Value::as_str)
                    .is_some_and(|reason| !reason.trim().is_empty()) =>
        {
            warnings.push("approved policy declares reconciliation not applicable".to_string());
        }
        _ => failures.push(
            "validation policy must require reconciliation or provide an approved reason"
                .to_string(),
        ),
    }

    let accepted = failures.is_empty();
    ValidationOutcome {
        accepted,
        validation_state: json!({
            "schema": "hsm.company_os.governed_analytics.validation.v1",
            "status": if accepted { "validated" } else { "refused" },
            "row_count": rows.len(),
            "ontology_version": definition.ontology_version,
            "ontology_entities": definition.ontology_entities.0,
            "ontology_relationships": definition.ontology_relationships.0,
            "definition_versions": definition.definition_versions.0,
            "units": definition.units.0,
            "failures": failures,
        }),
        quality_state: json!({
            "status": if accepted { "pass" } else { "fail" },
            "checks": check_results,
        }),
        warnings: Value::Array(warnings.into_iter().map(Value::String).collect()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn record_execution_receipt(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    principal: &str,
    permission_context: &Value,
    definition: &ApprovedQueryDefinition,
    request_id: Uuid,
    trace_id: Option<Uuid>,
    parameters: &Value,
    data_snapshot: &str,
    rows: &[Value],
    validation: &ValidationOutcome,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin analytics receipt transaction", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (current_principal, current_permissions) =
        super::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            headers,
            admission,
            super::work_package_governance::SCOPE_TOOLS,
        )
        .await?;
    if current_principal != principal
        || digest_json(&current_permissions) != digest_json(permission_context)
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "permissions changed during analytics execution; result was not published",
        ));
    }

    let result = Value::Array(rows.to_vec());
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_analytics_query_execution_receipts
               (company_id, request_id, principal, permission_context, permission_digest,
                query_definition_id, query_version_id, approval_event_id, approval_sequence,
                query_key, query_version, sql_digest,
                bound_parameters, parameters_digest, data_snapshot, data_snapshot_digest,
                result, result_digest, validation_state, quality_state, warnings, trace_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22)
           ON CONFLICT (company_id, request_id) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(request_id)
    .bind(principal)
    .bind(SqlxJson(permission_context.clone()))
    .bind(digest_json(permission_context))
    .bind(definition.definition_id)
    .bind(definition.version_id)
    .bind(definition.approval_event_id)
    .bind(definition.approval_sequence)
    .bind(&definition.query_key)
    .bind(definition.query_version)
    .bind(&definition.sql_digest)
    .bind(SqlxJson(parameters.clone()))
    .bind(digest_json(parameters))
    .bind(data_snapshot)
    .bind(digest_bytes(data_snapshot.as_bytes()))
    .bind(SqlxJson(result.clone()))
    .bind(digest_json(&result))
    .bind(SqlxJson(validation.validation_state.clone()))
    .bind(SqlxJson(validation.quality_state.clone()))
    .bind(SqlxJson(validation.warnings.clone()))
    .bind(trace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("insert analytics execution receipt", error))?
    .ok_or_else(|| {
        api_error(
            StatusCode::CONFLICT,
            "analytics request_id already has a canonical receipt",
        )
    })?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit analytics execution receipt", error))?;
    Ok(receipt_id)
}

async fn execute_approved_query(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ApprovedQueryBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let profile =
        company_os_core::deployment_profile::CompanyOsDeploymentProfile::from_environment()
            .map_err(|error| api_error(StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    if !profile.requires_approved_analytics_queries() {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "the approved analytics query surface is inactive",
        ));
    }
    let Some(ref read_only_pool) = st.company_db_read_only else {
        return Err(no_db());
    };
    if st.company_db.is_none() {
        return Err(no_db());
    }
    admission.require_company(company_id)?;
    let query_key = body.query_key.trim();
    if query_key.is_empty() || body.query_version <= 0 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "query_key and a positive exact query_version are required",
        ));
    }
    let limit = body
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);
    let request_id = body.request_id.unwrap_or_else(Uuid::new_v4);

    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(read_only_pool, company_id)
            .await
            .map_err(|error| db_err("begin read-only analytics transaction", error))?;
    let (principal, permission_context) =
        super::tool_catalog::require_governed_principal_read_only_tx(
            &mut tx,
            company_id,
            &headers,
            super::work_package_governance::SCOPE_TOOLS,
        )
        .await?;
    let definition =
        load_approved_query(&mut tx, company_id, query_key, body.query_version).await?;
    validate_definition_integrity(&definition)?;
    let names = validate_parameter_contract(&definition, &body.parameters)?;
    let data_snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("capture analytics data snapshot", error))?;
    let rows = run_typed_query(&mut tx, &definition, &body.parameters, &names, limit).await?;
    let validation = validate_result(&mut tx, company_id, &definition, &rows).await;
    tx.commit()
        .await
        .map_err(|error| db_err("commit read-only analytics transaction", error))?;

    let receipt_id = record_execution_receipt(
        &st,
        company_id,
        &headers,
        &admission,
        &principal,
        &permission_context,
        &definition,
        request_id,
        body.trace_id,
        &body.parameters,
        &data_snapshot,
        &rows,
        &validation,
    )
    .await?;

    if !validation.accepted {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "error": "validated numerical result could not be established",
                "disposition": "refused",
                "request_id": request_id,
                "execution_receipt_id": receipt_id,
                "validation": validation.validation_state,
                "quality": validation.quality_state,
                "warnings": validation.warnings,
            })),
        ));
    }

    Ok((
        StatusCode::OK,
        Json(json!({
            "schema": "hsm.company_os.governed_analytics.result.v1",
            "request_id": request_id,
            "execution_receipt_id": receipt_id,
            "query": {
                "key": definition.query_key,
                "version": definition.query_version,
                "sql_digest": definition.sql_digest,
                "approval_event_id": definition.approval_event_id,
                "approval_sequence": definition.approval_sequence,
            },
            "semantic_context": {
                "ontology_version": definition.ontology_version,
                "ontology_entities": definition.ontology_entities.0,
                "ontology_relationships": definition.ontology_relationships.0,
                "definition_versions": definition.definition_versions.0,
                "units": definition.units.0,
            },
            "data_snapshot": data_snapshot,
            "row_count": rows.len(),
            "rows": rows,
            "validation": validation.validation_state,
            "quality": validation.quality_state,
            "warnings": validation.warnings,
            "safeguards": {
                "approved_query_only": true,
                "ontology_bound": true,
                "model_role": "explanation_only",
                "read_only": "database_enforced_repeatable_read_transaction",
                "database_lane": "company_db_read_only",
                "max_rows": limit,
                "timeout_secs": QUERY_TIMEOUT_SECS,
            }
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approved_query_preserves_typed_postgres_values(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) \
             VALUES('governed-typed-query','Governed typed query') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("create company");

        sqlx::query(
            r#"CREATE TABLE analytics_typed_probe (
                   company_id uuid NOT NULL,
                   id uuid NOT NULL,
                   quantity integer NOT NULL,
                   amount numeric(12,2) NOT NULL,
                   is_active boolean NOT NULL,
                   created_at timestamptz NOT NULL,
                   tags text[] NOT NULL,
                   meta jsonb NOT NULL
               )"#,
        )
        .execute(&pool)
        .await
        .expect("create typed probe table");

        let row_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO analytics_typed_probe
                   (company_id,id,quantity,amount,is_active,created_at,tags,meta)
               VALUES($1,$2,7,12.50,true,'2026-01-02T03:04:05Z',
                      ARRAY['a','b'],'{"k":"v"}'::jsonb)"#,
        )
        .bind(company_id)
        .bind(row_id)
        .execute(&pool)
        .await
        .expect("insert typed probe row");

        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
                .await
                .expect("bootstrap analytics owner");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .expect("show-once owner token")
                .parse()
                .expect("principal token header"),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "owner".to_string(),
            platform_authority: false,
        };

        let sql_text = r#"SELECT id, quantity, amount, is_active, created_at, tags, meta
                           FROM analytics_typed_probe
                          WHERE company_id = app_current_company_id()"#;
        let definition_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_analytics_query_definitions
                   (company_id,query_key,created_by)
               VALUES($1,'typed-probe','owner') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("insert approved-query definition");
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_analytics_query_versions
                   (company_id,definition_id,version,sql_text,sql_digest,
                    parameter_order,parameter_schema,result_schema,units,
                    ontology_version,ontology_entities,ontology_relationships,
                    definition_versions,validation_policy,created_by)
               VALUES($1,$2,1,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'owner')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(sql_text)
        .bind(digest_bytes(sql_text.as_bytes()))
        .bind(SqlxJson(json!([])))
        .bind(SqlxJson(json!({
            "type": "object",
            "additionalProperties": false,
            "required": [],
            "properties": {},
        })))
        .bind(SqlxJson(json!({
            "type": "object",
            "additionalProperties": false,
            "required": [
                "id", "quantity", "amount", "is_active", "created_at", "tags", "meta"
            ],
            "properties": {
                "id": {"type": "string"},
                "quantity": {"type": "integer"},
                "amount": {"type": "number"},
                "is_active": {"type": "boolean"},
                "created_at": {"type": "string"},
                "tags": {"type": "array"},
                "meta": {"type": "object"},
            },
        })))
        .bind(SqlxJson(json!({
            "quantity": "count",
            "amount": "usd",
        })))
        .bind("typed-probe.v1")
        .bind(SqlxJson(json!(["analytics_typed_probe"])))
        .bind(SqlxJson(json!([])))
        .bind(SqlxJson(json!({"analytics_typed_probe": "v1"})))
        .bind(SqlxJson(json!({
            "completeness": {"min_rows": 1, "max_rows": 1},
            "freshness": {
                "as_of_column": "created_at",
                "max_age_seconds": 3_155_760_000_i64,
            },
            "quality_checks": [],
            "no_quality_checks_reason": "isolated deterministic fixture row",
            "reconciliation": {
                "required": false,
                "reason": "single deterministic fixture row",
            },
        })))
        .fetch_one(&pool)
        .await
        .expect("insert approved-query version");

        for (status, evidence) in [
            ("draft", json!({"source": "test fixture"})),
            (
                "approved",
                json!({
                    "review": "typed projection regression",
                    "approved_for": "test execution",
                }),
            ),
        ] {
            sqlx::query(
                r#"INSERT INTO company_analytics_query_approval_events
                       (company_id,definition_id,version_id,status,evidence,created_by)
                   VALUES($1,$2,$3,$4,$5,'owner')"#,
            )
            .bind(company_id)
            .bind(definition_id)
            .bind(version_id)
            .bind(status)
            .bind(SqlxJson(evidence))
            .execute(&pool)
            .await
            .expect("append query approval transition");
        }

        let request_id = Uuid::new_v4();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-governed-typed-query"),
            Some(pool.clone()),
        );
        let (status, Json(response)) = execute_approved_query(
            State(state),
            Path(company_id),
            headers,
            Extension(admission),
            Json(ApprovedQueryBody {
                query_key: "typed-probe".to_string(),
                query_version: 1,
                parameters: json!({}),
                limit: Some(1),
                request_id: Some(request_id),
                trace_id: None,
            }),
        )
        .await
        .expect("approved query should execute");

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            response["schema"],
            json!("hsm.company_os.governed_analytics.result.v1")
        );
        assert_eq!(response["request_id"], json!(request_id));
        assert_eq!(response["query"]["key"], json!("typed-probe"));
        assert_eq!(response["query"]["version"], json!(1));
        assert_eq!(response["row_count"], json!(1));
        assert_eq!(response["validation"]["status"], json!("validated"));

        let row = &response["rows"][0];
        assert_eq!(row["id"], json!(row_id.to_string()));
        assert_eq!(row["quantity"], json!(7));
        assert_eq!(row["amount"].as_f64(), Some(12.5));
        assert_eq!(row["is_active"], json!(true));
        assert_eq!(row["created_at"], json!("2026-01-02T03:04:05+00:00"));
        assert_eq!(row["tags"], json!(["a", "b"]));
        assert_eq!(row["meta"], json!({"k": "v"}));
        assert!(
            row.as_object()
                .expect("result row is an object")
                .values()
                .all(|value| !value.is_null()),
            "typed values must not collapse to JSON null: {row}"
        );

        let receipt: (String, SqlxJson<Value>) = sqlx::query_as(
            r#"SELECT principal,result
                 FROM company_analytics_query_execution_receipts
                WHERE company_id=$1 AND request_id=$2"#,
        )
        .bind(company_id)
        .bind(request_id)
        .fetch_one(&pool)
        .await
        .expect("canonical analytics execution receipt");
        assert_eq!(receipt.0, "owner");
        assert_eq!(receipt.1 .0, response["rows"]);
    }
}
