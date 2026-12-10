//! Approved analytical-query execution and canonical result receipts.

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

mod bound;
mod certifications;
mod compiled;
mod domain;
mod evidence;
mod policy;
mod receipts;

const DEFAULT_QUERY_LIMIT: i64 = 100;
const MAX_QUERY_LIMIT: i64 = 500;
const QUERY_TIMEOUT_SECS: u64 = 30;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .merge(compiled::router())
        .merge(certifications::router())
        .route(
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
    #[serde(default)]
    certificate_id: Option<Uuid>,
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

async fn record_refusal(
    state: &ConsoleState,
    company_id: Uuid,
    actor: &str,
    subject: &str,
    result: &Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)>,
) {
    if let Err((status, Json(body))) = result {
        if status.is_client_error() || *status == StatusCode::GATEWAY_TIMEOUT {
            super::http_worker::record_governance_refusal(
                state,
                company_id,
                actor,
                "tool_admission_refused",
                "analytics_query",
                subject.to_string(),
                *status,
                body,
            )
            .await;
        }
    }
}

/// The outer middleware records analytics refusals that occur before a handler
/// can authenticate or extract its body. No supplied actor header is trusted.
pub(super) async fn record_admission_refusal(
    state: &ConsoleState,
    path: &str,
    status: StatusCode,
    body: &Value,
) {
    let segments: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let analytics_route = segments.len() >= 6 && segments[4] == "governed-analytics";
    let snapshot_intake =
        segments.len() == 7 && segments[4..] == ["intelligence", "enterprise-context", "snapshots"];
    if segments.len() < 6
        || segments[..3] != ["api", "company", "companies"]
        || !(analytics_route || snapshot_intake)
        || !status.is_client_error()
    {
        return;
    }
    let Ok(company_id) = segments[3].parse::<Uuid>() else {
        return;
    };
    super::http_worker::record_governance_refusal(
        state,
        company_id,
        "unauthenticated",
        "company_mutation_refused",
        "http_route",
        path.to_string(),
        status,
        body,
    )
    .await;
}

async fn load_approved_query(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    query_key: &str,
    query_version: i32,
) -> Result<ApprovedQueryDefinition, (StatusCode, Json<Value>)> {
    load_query_version(tx, company_id, query_key, query_version, true).await
}

async fn load_query_version(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    query_key: &str,
    query_version: i32,
    approved_only: bool,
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
             ) approval ON (NOT $4 OR approval.status='approved')
            WHERE d.company_id=$1 AND d.query_key=$2 AND v.version=$3"#,
    )
    .bind(company_id)
    .bind(query_key)
    .bind(query_version)
    .bind(approved_only)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load approved analytics query", error))?
    .ok_or_else(|| {
        policy::refusal(
            "approved_query_not_found",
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

/// Begin the read-only analytics transaction with its database deadline
/// already installed.
///
/// The read-only role keeps `statement_timeout` disabled for long analytical
/// reads (see `company_os_core::database`), and a cancelled client future alone
/// need not stop PostgreSQL work. Installing the deadline before the first
/// admission read bounds every statement in the transaction — the registry,
/// policy and certification reads as well as the approved query — so none can
/// wait on a lock indefinitely while holding a pooled connection and snapshot.
/// `set_config(..., true)` is transaction-local: it leaves the pool's session
/// defaults alone and never takes caller-controlled settings.
async fn begin_bounded_read_only_transaction(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Transaction<'_, Postgres>, sqlx::Error> {
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(format!("{QUERY_TIMEOUT_SECS}s"))
        .execute(&mut *tx)
        .await?;
    Ok(tx)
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
        std::time::Duration::from_secs(QUERY_TIMEOUT_SECS + 1),
        query.fetch_all(&mut **tx),
    )
    .await
    .map_err(|_| {
        policy::refusal(
            "analytics_query_timeout",
            StatusCode::GATEWAY_TIMEOUT,
            "approved analytics query timeout",
        )
    })?
    .map_err(|error| {
        if error
            .as_database_error()
            .is_some_and(|database| database.code().as_deref() == Some("57014"))
        {
            policy::refusal(
                "analytics_query_cancelled",
                StatusCode::GATEWAY_TIMEOUT,
                "approved analytics query was cancelled by the database",
            )
        } else {
            // Database error text names tables, columns and values, sometimes ones the
            // caller may not read. It goes to the server log; the caller gets a fixed message.
            tracing::warn!(
                definition_id = %definition.definition_id,
                %error,
                "approved analytics query failed in the database"
            );
            policy::refusal(
                "analytics_query_failed",
                StatusCode::BAD_REQUEST,
                "approved analytics query failed in the database",
            )
        }
    })?;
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
    compiled_request: Option<&domain::DomainRequest>,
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
                    let Some(value) = object.get(*column) else {
                        failures.push(format!(
                            "result row {index} lacks required column {column:?}"
                        ));
                        continue;
                    };
                    let nullable = definition
                        .result_schema
                        .0
                        .get("properties")
                        .and_then(|properties| properties.get(*column))
                        .and_then(|schema| schema.get("type"))
                        .is_some_and(|kind| {
                            kind.as_str() == Some("null")
                                || kind.as_array().is_some_and(|types| {
                                    types.iter().any(|kind| kind.as_str() == Some("null"))
                                })
                        });
                    if value.is_null() && !nullable {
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

    if let Some(request) = compiled_request.filter(|request| request.has_bound_freshness()) {
        if let Err((_, Json(reason))) = request.validate_bound_rows_tx(tx, rows).await {
            failures.push(format!("bound source freshness failed: {}", reason["code"]));
        }
    } else {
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
            if compiled_request.is_none() {
                warnings.push("approved policy declares reconciliation not applicable".to_string());
            }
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

async fn execute_approved_query(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    body: Result<Json<ApprovedQueryBody>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let result = match body {
        Ok(Json(body)) => {
            execute_approved_query_inner(&st, company_id, &headers, &admission, body).await
        }
        Err(error) => Err(policy::refusal(
            "invalid_query_request",
            StatusCode::BAD_REQUEST,
            &error.body_text(),
        )),
    };
    record_refusal(&st, company_id, &admission.actor, "query", &result).await;
    result
}

async fn execute_approved_query_inner(
    st: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    body: ApprovedQueryBody,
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
    let request_id = body.request_id.unwrap_or_else(Uuid::new_v4);

    let mut tx = begin_bounded_read_only_transaction(read_only_pool, company_id)
        .await
        .map_err(|error| db_err("begin read-only analytics transaction", error))?;
    let (principal, mut permission_context) =
        super::tool_catalog::require_governed_principal_read_only_tx(
            &mut tx,
            company_id,
            headers,
            super::work_package_governance::SCOPE_TOOLS,
        )
        .await?;
    let definition =
        load_approved_query(&mut tx, company_id, query_key, body.query_version).await?;
    validate_definition_integrity(&definition)?;
    let names = validate_parameter_contract(&definition, &body.parameters)?;
    let compiled_request =
        compiled::execution_request(&mut tx, &definition, &body.parameters, company_id).await?;
    if compiled_request.is_none()
        && profile
            == company_os_core::deployment_profile::CompanyOsDeploymentProfile::GovernedAnalytics
    {
        return Err(policy::refusal(
            "certified_compiled_query_required",
            StatusCode::FORBIDDEN,
            "the governed analytics profile requires a certified compiled semantic query",
        ));
    }
    let (limit, certification) = if let Some(request) = &compiled_request {
        let limit = company_os_governed_compiler::enforced_execution_limit(body.limit).map_err(
            |error| policy::refusal(error.code(), StatusCode::BAD_REQUEST, &error.to_string()),
        )?;
        let certification = certifications::admit_tx(
            &mut tx,
            company_id,
            &definition,
            &body.parameters,
            body.certificate_id,
            request,
        )
        .await?;
        certification.bind_permissions(&mut permission_context);
        (limit, Some(certification))
    } else {
        if body.certificate_id.is_some() {
            return Err(policy::refusal(
                "certificate_requires_compiled_query",
                StatusCode::BAD_REQUEST,
                "query-instance certificates bind compiled semantic queries only",
            ));
        }
        (
            body.limit
                .unwrap_or(DEFAULT_QUERY_LIMIT)
                .clamp(1, MAX_QUERY_LIMIT),
            None,
        )
    };
    let data_snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("capture analytics data snapshot", error))?;
    let mut rows = run_typed_query(&mut tx, &definition, &body.parameters, &names, limit).await?;
    if let Some(request) = &compiled_request {
        request.canonicalize_rows(&mut rows);
    }
    let mut validation = validate_result(
        &mut tx,
        company_id,
        &definition,
        &rows,
        compiled_request.as_ref(),
    )
    .await;
    let mut comparison_refusal = None;
    if let (Some(request), Some(certification)) = (&compiled_request, &certification) {
        validation.validation_state["schema"] =
            json!("hsm.company_os.governed_analytics.validation.v2");
        validation.validation_state["query_instance_certification"] =
            certification.permission_context["query_instance_certification"].clone();
        validation.quality_state["query_instance_certification"] =
            certification.permission_context["query_instance_certification"].clone();
        match certifications::compare_rows(certification, request, &rows) {
            Ok(()) => {
                validation.validation_state["measurement_comparison"] = json!({"status":"pass"});
            }
            Err((_, Json(reason))) => {
                validation.accepted = false;
                validation.validation_state["status"] = json!("refused");
                validation.validation_state["measurement_comparison"] =
                    json!({"status":"refused","code":reason["code"]});
                if let Some(failures) = validation.validation_state["failures"].as_array_mut() {
                    failures.push(reason["code"].clone());
                }
                validation.quality_state["status"] = json!("fail");
                comparison_refusal = Some(reason);
            }
        }
        validation.quality_state["measurement_comparison"] =
            validation.validation_state["measurement_comparison"].clone();
    }
    tx.commit()
        .await
        .map_err(|error| db_err("commit read-only analytics transaction", error))?;

    let receipt_id = receipts::record_execution_receipt(
        st,
        company_id,
        headers,
        admission,
        &principal,
        &permission_context,
        &definition,
        request_id,
        body.trace_id,
        certification
            .as_ref()
            .map(|certificate| certificate.certificate_id),
        &body.parameters,
        &data_snapshot,
        &rows,
        &validation,
    )
    .await?;

    if !validation.accepted {
        let code = comparison_refusal
            .as_ref()
            .and_then(|reason| reason.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("analytics_result_validation_failed");
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "error": "validated analytical result could not be established",
                "code": code,
                "reason_code": code,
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
            "schema": if compiled_request.is_some() { "hsm.company_os.governed_analytics.result.v2" } else { "hsm.company_os.governed_analytics.result.v1" },
            "request_id": request_id,
            "execution_receipt_id": receipt_id,
            "certificate_id": certification.as_ref().map(|certificate| certificate.certificate_id),
            "value_encoding": compiled_request.as_ref().map_or("postgres_json", domain::DomainRequest::value_encoding),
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
                "statement_timeout_enforced": true,
                "compiled_execution_limit_enforced": compiled_request.is_some(),
            }
        })),
    ))
}

#[cfg(test)]
mod tests;
