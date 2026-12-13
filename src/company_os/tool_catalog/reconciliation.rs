//! Read-only provider reconciliation for uncertain catalog-backed effects.
//!
//! The caller supplies no outcome. Company OS reconstructs the query from the
//! immutable execution and active catalog descriptor, observes provider state,
//! then conditionally settles the still-uncertain execution under the normal
//! tenant/principal/tools authority lock. This module never invokes the
//! original mutation operation.

use std::net::IpAddr;
use std::time::Duration;

use futures_util::StreamExt;

use super::super::openapi_connector;
use super::*;

const MAX_OBSERVATION_BYTES: usize = 256 * 1024;
const LOOKUP_MODE: &str = "operation_lookup_v1";

#[derive(Clone, Debug)]
struct ReconciliationDescriptor {
    public: bool,
    base_url: String,
    path: String,
    operation_id_arg: String,
    state_pointer: String,
    accepted_values: Vec<String>,
    failed_values: Vec<String>,
    absent_is_definitive: bool,
}

#[derive(sqlx::FromRow)]
struct ReconciliationRow {
    tool_key: String,
    status: String,
    args: SqlxJson<Value>,
    flow: SqlxJson<Value>,
    schema: SqlxJson<Value>,
    meta: SqlxJson<Value>,
}

struct ProviderObservation {
    disposition: &'static str,
    provider_state: String,
    body: Value,
    digest: String,
    http_status: u16,
}

fn invalid_descriptor(message: &str) -> String {
    format!("reconciliation descriptor {message}")
}

pub(in crate::company_os) fn validate_lookup(value: &Value, origin: &str) -> Result<(), String> {
    validate_reconciliation_descriptor(value, Some(origin)).map(|_| ())
}

fn validate_reconciliation_descriptor(
    value: &Value,
    public_base: Option<&str>,
) -> Result<ReconciliationDescriptor, String> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid_descriptor("must be an object"))?;
    if object.get("mode").and_then(Value::as_str) != Some(LOOKUP_MODE) {
        return Err(invalid_descriptor("has an unsupported mode"));
    }
    if object.get("method").and_then(Value::as_str) != Some("GET") {
        return Err(invalid_descriptor("must use GET"));
    }
    let base_url = public_base
        .or_else(|| object.get("base_url").and_then(Value::as_str))
        .ok_or_else(|| invalid_descriptor("requires base_url"))?;
    let parsed =
        reqwest::Url::parse(base_url).map_err(|_| invalid_descriptor("base_url is invalid"))?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(invalid_descriptor("base_url must be credential-free"));
    }
    if public_base.is_some() {
        if object.contains_key("base_url")
            || object.get("absent_is_definitive") == Some(&Value::Bool(true))
        {
            return Err(invalid_descriptor(
                "cannot override the connector origin or settle on absence",
            ));
        }
        openapi_connector::is_safe_url(base_url)
            .map_err(|_| invalid_descriptor("requires a public connector origin"))?;
        if !openapi_connector::secure_connector_url(base_url) {
            return Err(invalid_descriptor("requires HTTPS"));
        }
    } else {
        if parsed.scheme() != "http" {
            return Err(invalid_descriptor("requires loopback HTTP"));
        }
        parsed
            .host_str()
            .and_then(|host| host.parse::<IpAddr>().ok())
            .filter(IpAddr::is_loopback)
            .ok_or_else(|| invalid_descriptor("requires a numeric loopback base_url"))?;
        if parsed.path() != "/" && !parsed.path().is_empty() {
            return Err(invalid_descriptor("base_url must not contain a path"));
        }
    }
    let path = object
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_descriptor("requires path"))?;
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('\\')
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || path.matches("{operation_id}").count() != 1
        || path.contains('?')
        || path.contains('#')
    {
        return Err(invalid_descriptor(
            "path must contain one {operation_id} placeholder",
        ));
    }
    let operation_id_arg = object
        .get("operation_id_arg")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid_descriptor("requires operation_id_arg"))?;
    let state_pointer = object
        .get("state_pointer")
        .and_then(Value::as_str)
        .filter(|value| value.starts_with('/'))
        .ok_or_else(|| invalid_descriptor("requires a JSON state_pointer"))?;
    let string_array = |key: &str| -> Result<Vec<String>, String> {
        let values = object
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_descriptor(&format!("requires {key}")))?;
        let values = values
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()
            .filter(|items| !items.is_empty())
            .ok_or_else(|| invalid_descriptor(&format!("requires non-empty string {key}")))?;
        if values.iter().any(|value| value.is_empty()) {
            return Err(invalid_descriptor(&format!("contains empty {key}")));
        }
        Ok(values.into_iter().map(str::to_owned).collect())
    };
    let accepted_values = string_array("accepted_values")?;
    let failed_values = string_array("failed_values")?;
    if accepted_values
        .iter()
        .any(|accepted| failed_values.contains(accepted))
    {
        return Err(invalid_descriptor(
            "accepted_values and failed_values overlap",
        ));
    }
    Ok(ReconciliationDescriptor {
        public: public_base.is_some(),
        base_url: base_url.to_string(),
        path: path.to_string(),
        operation_id_arg: operation_id_arg.to_string(),
        state_pointer: state_pointer.to_string(),
        accepted_values,
        failed_values,
        absent_is_definitive: object.get("absent_is_definitive").and_then(Value::as_bool)
            == Some(true),
    })
}

fn catalog_digest(tool_key: &str, schema: &Value, meta: &Value) -> String {
    super::super::governed_effect::canonical_digest(&json!({
        "tool_key": tool_key,
        "schema": schema,
        "meta": meta,
    }))
}

fn validate_pending_row(
    row: &ReconciliationRow,
) -> Result<(ReconciliationDescriptor, String), (StatusCode, Json<Value>)> {
    let public_base = match row.meta.0.get("source_kind").and_then(Value::as_str) {
        Some("qualification_loopback_http") => None,
        Some("openapi" | "openapi_http")
            if row.meta.0["auth_scheme"]
                .as_str()
                .is_some_and(openapi_connector::lookup::supports) =>
        {
            Some(row.meta.0["base_url"].as_str().unwrap_or_default())
        }
        _ => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"tool does not support operation lookup"})),
            ))
        }
    };
    let state = row
        .flow
        .0
        .pointer("/governed_effect/state")
        .and_then(Value::as_str);
    if row.status != "error" || state != Some("reconcile_required") {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"execution is not awaiting reconciliation"})),
        ));
    }
    if row
        .flow
        .0
        .pointer("/governed_effect/effect_class")
        .and_then(Value::as_str)
        != Some("external_mutation")
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"only uncertain external mutations can be reconciled"})),
        ));
    }
    let stored_catalog_digest = row
        .flow
        .0
        .pointer("/governed_effect/catalog_digest")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({"error":"execution is missing its catalog digest"})),
            )
        })?;
    if catalog_digest(&row.tool_key, &row.schema.0, &row.meta.0) != stored_catalog_digest {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"catalog descriptor changed after dispatch"})),
        ));
    }
    let mut descriptor = row.meta.0.get("reconciliation").cloned().ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"tool has no reconciliation descriptor"})),
        )
    })?;
    if public_base.is_none() && descriptor.get("base_url").is_none() {
        if !descriptor.is_object() && !descriptor.is_null() {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"reconciliation descriptor is malformed"})),
            ));
        }
        descriptor["base_url"] = row.meta.0.get("base_url").cloned().unwrap_or(Value::Null);
    }
    let descriptor = validate_reconciliation_descriptor(&descriptor, public_base)
        .map_err(|error| (StatusCode::CONFLICT, Json(json!({"error":error}))))?;
    let operation_id = row
        .args
        .0
        .get(&descriptor.operation_id_arg)
        .and_then(Value::as_str)
        .filter(|value| {
            !value.is_empty()
                && !matches!(*value, "." | "..")
                && value.len() <= 160
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
        })
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({"error":"execution has no safe provider operation identity"})),
            )
        })?;
    Ok((descriptor, operation_id.to_string()))
}

async fn observe_provider(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    execution_id: Uuid,
    meta: &Value,
    descriptor: &ReconciliationDescriptor,
    operation_id: &str,
) -> Result<ProviderObservation, (StatusCode, Json<Value>)> {
    let url = format!(
        "{}{}",
        descriptor.base_url.trim_end_matches('/'),
        descriptor.path.replace("{operation_id}", operation_id)
    );
    let request = if descriptor.public {
        if openapi_connector::canonical_origin(&url)
            != openapi_connector::canonical_origin(&descriptor.base_url)
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error":"provider lookup origin changed"})),
            ));
        }
        openapi_connector::lookup::authenticated_get(pool, company_id, execution_id, meta, &url)
            .await?
    } else {
        let profile = crate::tools::security::OutboundTrustProfile::TrustedInfrastructure;
        let vetted = crate::tools::security::vet_endpoint(&url, &profile)
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"error":format!("reconciliation endpoint unavailable: {error}")})),
                )
            })?;
        if vetted
            .addresses
            .iter()
            .any(|address| !address.ip().is_loopback())
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error":"reconciliation resolved outside loopback"})),
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&vetted.hostname, &vetted.addresses)
            .build()
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"error":format!("reconciliation client unavailable: {error}")})),
                )
            })?;
        client.get(vetted.url)
    };
    let response = request.send().await.map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error":"provider reconciliation query failed; execution remains uncertain"})),
        )
    })?;
    let http_status = response.status().as_u16();
    if http_status == 404 && descriptor.absent_is_definitive {
        let body = json!({"state":"absent"});
        return Ok(ProviderObservation {
            disposition: "failed",
            provider_state: "absent".to_string(),
            digest: super::super::governed_effect::canonical_digest(&body),
            body,
            http_status,
        });
    }
    if !response.status().is_success() || http_status == 202 {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(
                json!({"error":"provider reconciliation was not definitive; execution remains uncertain"}),
            ),
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"provider reconciliation response was incomplete"})),
            )
        })?;
        if bytes.len().saturating_add(chunk.len()) > MAX_OBSERVATION_BYTES {
            return Err((
                StatusCode::BAD_GATEWAY,
                Json(
                    json!({"error":"provider reconciliation response exceeded its evidence bound"}),
                ),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error":"provider reconciliation response was not JSON"})),
        )
    })?;
    let provider_state = body
        .pointer(&descriptor.state_pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"provider reconciliation response had no definitive state"})),
            )
        })?
        .to_string();
    let disposition = if descriptor.accepted_values.contains(&provider_state)
        && (!descriptor.public
            || super::super::integration_executor::lookup_can_confirm(&body, &provider_state))
    {
        "committed"
    } else if descriptor.failed_values.contains(&provider_state) {
        "failed"
    } else {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({"error":"provider state is not definitive; execution remains uncertain"})),
        ));
    };
    // Authenticated providers may echo headers in arbitrary fields. Persist
    // only the catalog-approved state, never their free-form response.
    let body = if descriptor.public && meta["auth_scheme"] != "none" {
        json!({"state":provider_state,"operation_id":operation_id})
    } else {
        body
    };
    Ok(ProviderObservation {
        disposition,
        provider_state,
        digest: super::super::governed_effect::canonical_digest(&body),
        body,
        http_status,
    })
}

pub(super) async fn reconcile_execution(
    State(st): State<ConsoleState>,
    Path((company_id, execution_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;

    let mut before = pool
        .begin()
        .await
        .map_err(|error| db_err("tool reconciliation admission", error))?;
    super::super::http_api::lock_mutation_authority_tx(
        &mut before,
        company_id,
        super::super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    super::super::http_api::revalidate_mutation_admission_tx(
        &mut before,
        &headers,
        &admission,
        super::super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let row = load_reconciliation_row(&mut before, execution_id, company_id, false).await?;
    let (descriptor, operation_id) = validate_pending_row(&row)?;
    before
        .commit()
        .await
        .map_err(|error| db_err("tool reconciliation admission commit", error))?;

    let observation = observe_provider(
        pool,
        company_id,
        execution_id,
        &row.meta.0,
        &descriptor,
        &operation_id,
    )
    .await?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("tool reconciliation settlement", error))?;
    super::super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let current = load_reconciliation_row(&mut tx, execution_id, company_id, true).await?;
    let (current_descriptor, current_operation_id) = validate_pending_row(&current)?;
    if current_operation_id != operation_id
        || catalog_digest(&current.tool_key, &current.schema.0, &current.meta.0)
            != catalog_digest(&row.tool_key, &row.schema.0, &row.meta.0)
        || current_descriptor.base_url != descriptor.base_url
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"reconciliation descriptor changed while provider was queried"})),
        ));
    }
    let terminal_status = if observation.disposition == "committed" {
        "success"
    } else {
        "error"
    };
    let receipt_evidence = json!({
        "schema":"hsm.company_os.tool_reconciliation_receipt.v1",
        "lineage":super::super::governed_effect::receipt_lineage(execution_id,&current.flow.0,&observation.digest),
        "tool_key":current.tool_key,
        "operation_id":operation_id,
        "provider_state":observation.provider_state,
        "observation_digest":observation.digest,
        "http_status":observation.http_status,
        "settlement_state":observation.disposition,
        "query_method":"GET",
        "mutation_redispatched":false,
    });
    let execution: Value = sqlx::query_scalar(
        r#"UPDATE company_tool_executions
              SET status=$3,result=$4,error=$5,
                  flow=jsonb_set(
                    jsonb_set(flow,'{governed_effect,state}',to_jsonb($6::text),true),
                    '{reconciliation}',$7::jsonb,true),
                  updated_at=NOW()
            WHERE id=$1 AND company_id=$2 AND status='error'
              AND flow#>>'{governed_effect,state}'='reconcile_required'
            RETURNING to_jsonb(company_tool_executions)"#,
    )
    .bind(execution_id)
    .bind(company_id)
    .bind(terminal_status)
    .bind(SqlxJson(
        super::super::work_package_governance::redact_value(&observation.body),
    ))
    .bind((terminal_status == "error").then_some("provider reconciliation observed failure"))
    .bind(observation.disposition)
    .bind(SqlxJson(receipt_evidence.clone()))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("tool reconciliation transition", error))?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"execution changed before reconciliation settlement"})),
        )
    })?;
    let receipt_id = record_governed_receipt_idempotent_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_tool_effect_reconciled",
        "tool_execution",
        &execution_id.to_string(),
        receipt_evidence,
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("tool reconciliation settlement commit", error))?;
    Ok(Json(json!({
        "execution":public_tool_execution_projection(execution),
        "reconciliation":{
            "receipt_id":receipt_id,
            "observation_digest":observation.digest,
            "provider_state":observation.provider_state,
            "settlement_state":observation.disposition,
            "mutation_redispatched":false,
        }
    })))
}

async fn load_reconciliation_row(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    execution_id: Uuid,
    company_id: Uuid,
    for_update: bool,
) -> Result<ReconciliationRow, (StatusCode, Json<Value>)> {
    let lock = if for_update {
        "FOR UPDATE OF execution"
    } else {
        "FOR SHARE OF execution,catalog"
    };
    let query = format!(
        r#"SELECT execution.tool_key,execution.status,execution.args,execution.flow,
                  catalog.schema,catalog.meta
             FROM company_tool_executions execution
             JOIN company_tool_catalog catalog
               ON catalog.company_id=execution.company_id
              AND catalog.tool_key=execution.tool_key AND catalog.active=TRUE
            WHERE execution.id=$1 AND execution.company_id=$2
            {lock}"#
    );
    sqlx::query_as::<_, ReconciliationRow>(&query)
        .bind(execution_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| db_err("tool reconciliation lookup", error))?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"execution or active tool not found"})),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::http::Method;

    use super::*;

    async fn owner_headers(pool: &sqlx::PgPool, company_id: Uuid) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) \
             VALUES($1,'qualification-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw = format!("hsmp_{}_qualification", Uuid::new_v4());
        sqlx::query(
            "INSERT INTO company_principal_tokens \
             (company_id,principal,token_hash,created_by,principal_kind,principal_id) \
             VALUES($1,'qualification-owner',$2,'qualification-owner','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::super::work_package_governance::hash_principal_token(&raw))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw.parse().unwrap(),
        );
        headers
    }

    async fn seed_uncertain_execution(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        base_url: &str,
        operation_id: &str,
    ) -> Uuid {
        let tool_key = "qualification.assign_contractor";
        let schema = json!({
            "type":"object",
            "required":["operation_id"],
            "properties":{"operation_id":{"type":"string"}}
        });
        let meta = json!({
            "source_kind":"qualification_loopback_http",
            "base_url":base_url,
            "reconciliation":{
                "mode":"operation_lookup_v1",
                "method":"GET",
                "path":"/assignments/{operation_id}",
                "operation_id_arg":"operation_id",
                "state_pointer":"/state",
                "accepted_values":["accepted"],
                "failed_values":["rejected","failed"],
                "absent_is_definitive":true
            }
        });
        let digest = catalog_digest(tool_key, &schema, &meta);
        sqlx::query(
            "INSERT INTO company_tool_catalog \
             (company_id,tool_key,display_name,schema,meta) VALUES($1,$2,$3,$4,$5)",
        )
        .bind(company_id)
        .bind(tool_key)
        .bind("Qualification contractor assignment")
        .bind(SqlxJson(schema))
        .bind(SqlxJson(meta))
        .execute(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO company_tool_executions \
             (company_id,tool_key,status,args,flow,error,idempotency_key) \
             VALUES($1,$2,'error',$3,$4,'provider response lost',$5) RETURNING id",
        )
        .bind(company_id)
        .bind(tool_key)
        .bind(SqlxJson(json!({"operation_id":operation_id})))
        .bind(SqlxJson(json!({
            "governed_effect":{
                "state":"reconcile_required",
                "effect_class":"external_mutation",
                "catalog_digest":digest
            }
        })))
        .bind(format!("qualification:{operation_id}"))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[test]
    fn qualification_reconciliation_descriptor_is_loopback_only() {
        let mut descriptor = json!({
            "mode":"operation_lookup_v1",
            "base_url":"http://contractor.example.com",
            "path":"/assignments/{operation_id}",
            "method":"GET",
            "operation_id_arg":"operation_id",
            "state_pointer":"/state",
            "accepted_values":["accepted"],
            "failed_values":["rejected","failed"]
        });

        let refusal = validate_reconciliation_descriptor(&descriptor, None)
            .expect_err("non-loopback reconciliation must be refused");

        assert!(refusal.contains("numeric loopback"));
        descriptor["base_url"] = json!("https://127.0.0.1");
        assert!(validate_reconciliation_descriptor(&descriptor, None).is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn uncertain_assignment_is_reconciled_by_get_without_redispatch(pool: sqlx::PgPool) {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_test_writer()
            .try_init();
        let requests = Arc::new(Mutex::new(Vec::<(Method, String)>::new()));
        let served_requests = Arc::clone(&requests);
        let app = Router::new().route(
            "/assignments/:operation_id",
            axum::routing::any(move |method: Method, Path(operation_id): Path<String>| {
                let requests = Arc::clone(&served_requests);
                async move {
                    requests
                        .lock()
                        .unwrap()
                        .push((method, operation_id.clone()));
                    Json(json!({"operation_id":operation_id,"state":"accepted"}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) \
             VALUES('qualification-reconcile-get','Qualification reconcile GET') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let operation_id = "contractor-assignment-001";
        let execution_id =
            seed_uncertain_execution(&pool, company_id, &base_url, operation_id).await;
        let headers = owner_headers(&pool, company_id).await;
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

        let Json(response) = reconcile_execution(
            State(state.clone()),
            Path((company_id, execution_id)),
            headers.clone(),
            Extension(super::super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "qualification-owner".to_string(),
                platform_authority: false,
            }),
        )
        .await
        .expect("accepted provider observation should settle the uncertain execution");
        server.abort();
        let _ = server.await;

        let replay = reconcile_execution(
            State(state),
            Path((company_id, execution_id)),
            headers,
            Extension(super::super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "qualification-owner".to_string(),
                platform_authority: false,
            }),
        )
        .await
        .expect_err("an already-settled execution must refuse reconciliation replay");

        assert_eq!(response["execution"]["status"], "success");
        assert_eq!(
            response["execution"]
                .pointer("/flow/governed_effect/state")
                .and_then(Value::as_str),
            Some("committed")
        );
        assert_eq!(response["reconciliation"]["mutation_redispatched"], false);
        assert_eq!(replay.0, StatusCode::CONFLICT);
        assert_eq!(
            requests.lock().unwrap().as_slice(),
            &[(Method::GET, operation_id.to_string())],
            "reconciliation must issue exactly one lookup GET and no mutation request"
        );

        let (status, flow): (String, SqlxJson<Value>) = sqlx::query_as(
            "SELECT status,flow FROM company_tool_executions WHERE id=$1 AND company_id=$2",
        )
        .bind(execution_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "success");
        assert_eq!(
            flow.0
                .pointer("/governed_effect/state")
                .and_then(Value::as_str),
            Some("committed")
        );

        let receipt: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events \
             WHERE company_id=$1 AND action='authored_tool_effect_reconciled' \
               AND subject_type='tool_execution' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(execution_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("reconciliation settlement must append its durable receipt");
        assert_eq!(receipt.0["query_method"], "GET");
        assert_eq!(receipt.0["mutation_redispatched"], false);
        assert_eq!(receipt.0["settlement_state"], "committed");
        assert!(receipt.0["observation_digest"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:")));
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events \
             WHERE company_id=$1 AND action='authored_tool_effect_reconciled' \
               AND subject_type='tool_execution' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(execution_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            receipt_count, 1,
            "settled replay must not duplicate evidence"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn receipt_failure_rolls_back_settlement_and_allows_a_retry(pool: sqlx::PgPool) {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_test_writer()
            .try_init();
        let requests = Arc::new(Mutex::new(Vec::<(Method, String)>::new()));
        let served_requests = Arc::clone(&requests);
        let app = Router::new().route(
            "/assignments/:operation_id",
            axum::routing::any(move |method: Method, Path(operation_id): Path<String>| {
                let requests = Arc::clone(&served_requests);
                async move {
                    requests
                        .lock()
                        .unwrap()
                        .push((method, operation_id.clone()));
                    Json(json!({"operation_id":operation_id,"state":"accepted"}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) \
             VALUES('qualification-reconcile-rollback','Qualification reconcile GET') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let operation_id = "contractor-assignment-001";
        let execution_id =
            seed_uncertain_execution(&pool, company_id, &base_url, operation_id).await;
        let headers = owner_headers(&pool, company_id).await;
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

        let before: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(execution) FROM company_tool_executions execution WHERE id=$1",
        )
        .bind(execution_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let events_before: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_tool_execution_events WHERE execution_id=$1",
        )
        .bind(execution_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(r#"CREATE FUNCTION reject_reconciliation_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                IF NEW.action='authored_tool_effect_reconciled' THEN
                    RAISE EXCEPTION 'forced reconciliation receipt failure';
                END IF;
                RETURN NEW;
            END $$"#).execute(&pool).await.unwrap();
        sqlx::query("CREATE TRIGGER reject_reconciliation_receipt BEFORE INSERT ON governance_events_stored FOR EACH ROW EXECUTE FUNCTION reject_reconciliation_receipt()")
            .execute(&pool).await.unwrap();
        let admission = super::super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "qualification-owner".into(),
            platform_authority: false,
        };
        let refusal = reconcile_execution(
            State(state.clone()),
            Path((company_id, execution_id)),
            headers.clone(),
            Extension(admission.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(refusal.0, StatusCode::INTERNAL_SERVER_ERROR);
        let after: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(execution) FROM company_tool_executions execution WHERE id=$1",
        )
        .bind(execution_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            after.0, before.0,
            "receipt failure must roll back the entire execution projection"
        );
        let events_after: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_tool_execution_events WHERE execution_id=$1",
        )
        .bind(execution_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            events_after, events_before,
            "receipt failure must roll back the transition event"
        );
        let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_tool_effect_reconciled' AND subject_id=$2")
            .bind(company_id).bind(execution_id.to_string()).fetch_one(&pool).await.unwrap();
        assert_eq!(receipts, 0);
        assert_eq!(
            requests.lock().unwrap().as_slice(),
            &[(Method::GET, operation_id.to_string())]
        );
        sqlx::query("DROP TRIGGER reject_reconciliation_receipt ON governance_events_stored")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DROP FUNCTION reject_reconciliation_receipt()")
            .execute(&pool)
            .await
            .unwrap();
        let Json(retried) = reconcile_execution(
            State(state),
            Path((company_id, execution_id)),
            headers,
            Extension(admission),
        )
        .await
        .expect("the same uncertain execution can settle after receipt persistence recovers");
        assert_eq!(retried["execution"]["status"], "success");
        assert_eq!(
            requests.lock().unwrap().as_slice(),
            &[
                (Method::GET, operation_id.to_string()),
                (Method::GET, operation_id.to_string()),
            ],
            "both attempts only observe the provider and never redispatch a mutation"
        );
        server.abort();
        let _ = server.await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn cross_tenant_reconciliation_is_refused_before_provider_io(pool: sqlx::PgPool) {
        let owner_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) \
             VALUES('qualification-reconcile-owner','Qualification reconcile owner') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) \
             VALUES('qualification-reconcile-other','Qualification reconcile other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let execution_id = seed_uncertain_execution(
            &pool,
            owner_company,
            "http://127.0.0.1:9",
            "tenant-isolation-001",
        )
        .await;
        let headers = owner_headers(&pool, owner_company).await;
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

        let refusal = reconcile_execution(
            State(state),
            Path((other_company, execution_id)),
            headers,
            Extension(super::super::super::http_api::VerifiedMutationAdmission {
                company_id: owner_company,
                actor: "qualification-owner".to_string(),
                platform_authority: false,
            }),
        )
        .await
        .expect_err("one tenant must not reconcile another tenant's execution");

        assert_eq!(refusal.0, StatusCode::FORBIDDEN);
        let (status, effect_state): (String, Option<String>) = sqlx::query_as(
            "SELECT status,flow#>>'{governed_effect,state}' \
             FROM company_tool_executions WHERE id=$1 AND company_id=$2",
        )
        .bind(execution_id)
        .bind(owner_company)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "error");
        assert_eq!(effect_state.as_deref(), Some("reconcile_required"));
    }
}
