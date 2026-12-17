//! Customer profiles and customer-request intake.
//!
//! This is the first Plane-parity product slice: customer feedback/support/sales
//! requests become Company OS tasks, preserving the agent execution spine.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::flat_intake::{
    append_flat_bead_capability_refs, flat_intake_artifacts, TaskEnvelopeInput,
};
use super::tool_catalog::{record_governed_receipt_tx, require_governed_principal_tx};
use super::work_package_governance::{redact_value, SCOPE_CUSTOMERS, SCOPE_TASKS};
use super::{bad_request, db_err, next_task_display_number_tx, no_db, not_found, verify_company};

mod field_outcome;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/customers",
            get(list_customers).post(create_customer),
        )
        .route(
            "/api/company/companies/:company_id/customer-requests",
            get(list_customer_requests).post(create_customer_request),
        )
        .route(
            "/api/company/companies/:company_id/customer-requests/:request_id/promote-task",
            post(promote_customer_request_to_task),
        )
        .route(
            "/api/company/companies/:company_id/customer-requests/:request_id/field-outcome",
            post(field_outcome::attest_field_outcome),
        )
}

#[derive(Debug, Deserialize)]
struct ListCustomersQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CreateCustomerBody {
    #[serde(default)]
    external_ref: Option<String>,
    name: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    organization: Option<String>,
    #[serde(default)]
    segment: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    properties: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ListRequestsQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    customer_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CreateCustomerRequestBody {
    #[serde(default)]
    customer_id: Option<Uuid>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    source_ref: Option<String>,
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    request_type: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    evidence: Option<Value>,
    #[serde(default)]
    intake_meta: Option<Value>,
    #[serde(default, rename = "created_by")]
    _created_by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PromoteRequestBody {
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default, rename = "created_by")]
    _created_by: Option<String>,
}

fn trim_optional(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn normalize_customer_status(status: Option<String>) -> Result<String, (StatusCode, Json<Value>)> {
    let status = trim_optional(status).unwrap_or_else(|| "active".to_string());
    match status.as_str() {
        "active" | "prospect" | "churned" | "archived" => Ok(status),
        _ => Err(bad_request(
            "status must be active|prospect|churned|archived",
        )),
    }
}

fn normalize_request_type(kind: Option<String>) -> Result<String, (StatusCode, Json<Value>)> {
    let kind = trim_optional(kind).unwrap_or_else(|| "feedback".to_string());
    match kind.as_str() {
        "bug" | "feature" | "feedback" | "support" | "sales" | "risk" | "other" => Ok(kind),
        _ => Err(bad_request(
            "request_type must be bug|feature|feedback|support|sales|risk|other",
        )),
    }
}

pub(crate) fn customer_request_task_spec(
    request_title: &str,
    request_body: Option<&str>,
    request_type: &str,
    customer_name: Option<&str>,
    source: &str,
    evidence: &Value,
) -> String {
    let customer = customer_name.unwrap_or("unknown customer");
    let body = request_body.unwrap_or("(no request body)");
    format!(
        "Customer request intake\n\nCustomer: {customer}\nType: {request_type}\nSource: {source}\n\nRequest title: {request_title}\n\nRequest body:\n{body}\n\nEvidence:\n{}",
        serde_json::to_string_pretty(evidence).unwrap_or_else(|_| "{}".to_string())
    )
}

async fn list_customers(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListCustomersQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let query = trim_optional(q.q).unwrap_or_default();
    let pattern = format!("%{}%", query.to_ascii_lowercase());
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(c)::jsonb
           FROM company_customers c
           WHERE c.company_id = $1
             AND ($2 = '' OR lower(c.name) LIKE $3 OR lower(COALESCE(c.email, '')) LIKE $3 OR lower(COALESCE(c.organization, '')) LIKE $3)
           ORDER BY c.updated_at DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(&query)
    .bind(pattern)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_customers", e))?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();
    Ok(Json(json!({ "customers": rows })))
}

async fn create_customer(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CreateCustomerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let name = body.name.trim();
    if name.is_empty() {
        return Err(bad_request("name is required"));
    }
    let status = normalize_customer_status(body.status)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("create_customer.begin", e))?;
    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy):
    // canonical lock first, then the family's in-tx revalidation.
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CUSTOMERS).await?;
    let (actor, governance) =
        require_governed_principal_tx(&mut tx, company_id, &headers, SCOPE_CUSTOMERS).await?;
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"INSERT INTO company_customers
           (company_id, external_ref, name, email, organization, segment, status, properties)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
           ON CONFLICT (company_id, external_ref) WHERE external_ref IS NOT NULL DO UPDATE SET
             name = EXCLUDED.name,
             email = EXCLUDED.email,
             organization = EXCLUDED.organization,
             segment = EXCLUDED.segment,
             status = EXCLUDED.status,
             properties = EXCLUDED.properties,
             updated_at = now()
           RETURNING row_to_json(company_customers)::jsonb"#,
    )
    .bind(company_id)
    .bind(trim_optional(body.external_ref))
    .bind(name)
    .bind(trim_optional(body.email))
    .bind(trim_optional(body.organization))
    .bind(trim_optional(body.segment))
    .bind(status)
    .bind(SqlxJson(body.properties.unwrap_or_else(|| json!({}))))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("create_customer", e))?;
    let subject_id = row.0.get("id").and_then(Value::as_str).unwrap_or("unknown");
    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "customer_upserted",
        "customer",
        subject_id,
        redact_value(
            &json!({"status": row.0.get("status"), "external_ref": row.0.get("external_ref")}),
        ),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("create_customer.commit", e))?;
    Ok(Json(json!({ "customer": row.0 })))
}

async fn list_customer_requests(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListRequestsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let status = trim_optional(q.status);
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
             'request', row_to_json(r)::jsonb,
             'customer', CASE WHEN c.id IS NULL THEN NULL ELSE row_to_json(c)::jsonb END
           )
           FROM customer_requests r
           LEFT JOIN company_customers c ON c.id = r.customer_id
           WHERE r.company_id = $1
             AND ($2::text IS NULL OR r.status = $2)
             AND ($3::uuid IS NULL OR r.customer_id = $3)
           ORDER BY r.created_at DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(status)
    .bind(q.customer_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_customer_requests", e))?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();
    Ok(Json(json!({ "customer_requests": rows })))
}

async fn create_customer_request(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CreateCustomerRequestBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let title = body.title.trim();
    if title.is_empty() {
        return Err(bad_request("title is required"));
    }
    let request_type = normalize_request_type(body.request_type)?;
    let source = trim_optional(body.source).unwrap_or_else(|| "manual".to_string());
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("create_customer_request.begin", e))?;
    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy).
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CUSTOMERS).await?;
    let (actor, governance) =
        require_governed_principal_tx(&mut tx, company_id, &headers, SCOPE_CUSTOMERS).await?;
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"INSERT INTO customer_requests
           (company_id, customer_id, source, source_ref, title, body, request_type, priority, evidence, intake_meta, created_by)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
           ON CONFLICT (company_id, source, source_ref) WHERE source_ref IS NOT NULL DO UPDATE SET
             customer_id = EXCLUDED.customer_id,
             title = EXCLUDED.title,
             body = EXCLUDED.body,
             request_type = EXCLUDED.request_type,
             priority = EXCLUDED.priority,
             evidence = EXCLUDED.evidence,
             intake_meta = EXCLUDED.intake_meta,
             updated_at = now()
           RETURNING row_to_json(customer_requests)::jsonb"#,
    )
    .bind(company_id)
    .bind(body.customer_id)
    .bind(&source)
    .bind(trim_optional(body.source_ref))
    .bind(title)
    .bind(trim_optional(body.body))
    .bind(&request_type)
    .bind(body.priority.unwrap_or(0))
    .bind(SqlxJson(body.evidence.unwrap_or_else(|| json!({}))))
    .bind(SqlxJson(body.intake_meta.unwrap_or_else(|| json!({}))))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("create_customer_request", e))?;
    let subject_id = row.0.get("id").and_then(Value::as_str).unwrap_or("unknown");
    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "customer_request_upserted",
        "customer_request",
        subject_id,
        redact_value(&json!({"source": source, "request_type": request_type})),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("create_customer_request.commit", e))?;
    Ok(Json(json!({ "customer_request": row.0 })))
}

async fn promote_customer_request_to_task(
    State(st): State<ConsoleState>,
    Path((company_id, request_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<PromoteRequestBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("promote_customer_request_to_task.begin", e))?;
    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy).
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) =
        require_governed_principal_tx(&mut tx, company_id, &headers, SCOPE_TASKS).await?;
    let row = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<String>,
            String,
            String,
            Option<String>,
            i32,
            Value,
            Option<Uuid>,
            Option<String>,
        ),
    >(
        r#"SELECT r.id, r.title, r.body, r.request_type, r.source, r.source_ref, r.priority, r.evidence,
                  r.task_id, c.name
           FROM customer_requests r
           LEFT JOIN company_customers c ON c.id = r.customer_id
           WHERE r.company_id = $1 AND r.id = $2
           FOR UPDATE OF r"#,
    )
    .bind(company_id)
    .bind(request_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("promote_customer_request_to_task.fetch", e))?;
    let Some((
        _,
        title,
        req_body,
        request_type,
        source,
        source_ref,
        req_priority,
        evidence,
        existing_task_id,
        customer_name,
    )) = row
    else {
        return Err(not_found("customer request not found"));
    };
    if let Some(task_id) = existing_task_id {
        tx.commit()
            .await
            .map_err(|e| db_err("promote_customer_request_to_task.commit_existing", e))?;
        return Ok(Json(json!({
            "task_id": task_id,
            "already_linked": true
        })));
    }

    let priority = body.priority.unwrap_or(req_priority);
    let spec = customer_request_task_spec(
        &title,
        req_body.as_deref(),
        &request_type,
        customer_name.as_deref(),
        &source,
        &evidence,
    );
    let display_number = next_task_display_number_tx(&mut tx, company_id)
        .await
        .map_err(|e| db_err("promote_customer_request_to_task.display_number", e))?;
    let flat_intake = flat_intake_artifacts(
        TaskEnvelopeInput {
            source: Some(source.clone()),
            source_ref: source_ref.clone().or_else(|| Some(request_id.to_string())),
            intent: Some(request_type.clone()),
            priority: Some(priority),
            project_hint: Some("customer-requests".to_string()),
            customer_hint: customer_name.clone(),
            evidence_refs: evidence
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            dedupe_keys: vec![format!("customer-request:{request_id}")],
            tags: vec![
                "customer-request".to_string(),
                format!("request_type:{request_type}"),
            ],
        },
        &[],
    );
    let capability_refs = serde_json::to_value(append_flat_bead_capability_refs(
        Some(vec![json!({
            "kind": "ticket",
            "ref": request_id.to_string(),
            "role": "customer_request"
        })]),
        &flat_intake,
    ))
    .unwrap_or_else(|_| json!([]));
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks
           (company_id, title, specification, capability_refs, state, owner_persona, priority, display_number)
           VALUES ($1,$2,$3,$4,'open',$5,$6,$7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!("Customer request: {title}"))
    .bind(spec)
    .bind(SqlxJson(capability_refs))
    .bind(trim_optional(body.owner_persona))
    .bind(priority)
    .bind(display_number)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("promote_customer_request_to_task.insert_task", e))?;

    sqlx::query(
        r#"UPDATE customer_requests
           SET task_id = $1, status = 'linked', updated_at = now()
           WHERE company_id = $2 AND id = $3"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(request_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("promote_customer_request_to_task.update_request", e))?;

    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "customer_request_promoted",
        "customer_request",
        &request_id.to_string(),
        redact_value(&json!({ "task_id": task_id, "priority": priority, "flat_intake": flat_intake.clone() })),
        &governance,
    )
    .await?;

    tx.commit()
        .await
        .map_err(|e| db_err("promote_customer_request_to_task.commit", e))?;
    Ok(Json(
        json!({ "task_id": task_id, "already_linked": false, "flat_intake": flat_intake }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use sqlx::PgPool;
    use tower::ServiceExt;

    #[test]
    fn task_spec_preserves_customer_request_context() {
        let spec = customer_request_task_spec(
            "CSV export missing renewal date",
            Some("Please add renewal_date to the export before Friday."),
            "feature",
            Some("Acme Ops"),
            "support_portal",
            &json!({ "ticket": "SUP-42" }),
        );
        assert!(spec.contains("Customer: Acme Ops"));
        assert!(spec.contains("Type: feature"));
        assert!(spec.contains("Source: support_portal"));
        assert!(spec.contains("renewal_date"));
        assert!(spec.contains("SUP-42"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn customer_mutations_require_verified_principal(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('customer-auth-routes','customer-auth-routes',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let request_id: Uuid = sqlx::query_scalar(
            "INSERT INTO customer_requests(company_id,title,request_type) VALUES($1,'existing','support') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-customer-auth-routes"),
            Some(pool),
        );
        let cases = [
            (
                format!("/api/company/companies/{company_id}/customers"),
                json!({"name":"unauthorized customer"}),
            ),
            (
                format!("/api/company/companies/{company_id}/customer-requests"),
                json!({"title":"unauthorized request"}),
            ),
            (
                format!(
                    "/api/company/companies/{company_id}/customer-requests/{request_id}/promote-task"
                ),
                json!({"created_by":"forged-owner"}),
            ),
        ];
        for (uri, body) in cases {
            let response = router()
                .with_state(state.clone())
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri(&uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }

        let pool = state.company_db.as_ref().unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'customer-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = "hsmp_customer_route_scope_test_token";
        let token_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
               VALUES($1,'customer-worker',$2,'owner','company_agent',$3,now()+interval '1 hour')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(worker_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let delegation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','customer-worker','company_os:memory',now()+interval '1 hour',
                      'company_agent',$2,'company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .fetch_one(pool)
        .await
        .unwrap();

        async fn post(state: ConsoleState, uri: String, token: &str, body: Value) -> StatusCode {
            router()
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri(uri)
                        .header("content-type", "application/json")
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }

        let customer_uri = format!("/api/company/companies/{company_id}/customers");
        assert_eq!(
            post(
                state.clone(),
                customer_uri.clone(),
                token,
                json!({"name":"wrong scope"}),
            )
            .await,
            StatusCode::FORBIDDEN
        );
        sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
            .bind(delegation_id)
            .bind(SCOPE_CUSTOMERS)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            post(
                state.clone(),
                format!("/api/company/companies/{company_id}/customer-requests"),
                token,
                json!({"title":"scoped request","created_by":"forged-owner"}),
            )
            .await,
            StatusCode::OK
        );
        let stored_actor: String = sqlx::query_scalar(
            "SELECT created_by FROM customer_requests WHERE company_id=$1 AND title='scoped request'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(stored_actor, "customer-worker");

        sqlx::query(
            "UPDATE company_principal_tokens SET expires_at=now()-interval '1 second' WHERE id=$1",
        )
        .bind(token_id)
        .execute(pool)
        .await
        .unwrap();
        assert_eq!(
            post(
                state.clone(),
                customer_uri.clone(),
                token,
                json!({"name":"expired"})
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
        // Un-expire the primary token now that the expiry rejection is proven.
        // Everything below re-uses `token` to exercise *authorization* (scope
        // and impersonation) outcomes, and an expired token fails
        // authentication first: without this restore the later FORBIDDEN and
        // OK expectations both collapse to 401, and the UNAUTHORIZED
        // assertions in between pass for the wrong reason. This UPDATE is
        // legal because `company_principal_tokens_before_update` freezes
        // `expires_at` only once a token has left 'active' — expiry is a clock
        // fact, revocation is the terminal state.
        sqlx::query(
            "UPDATE company_principal_tokens SET expires_at=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(token_id)
        .execute(pool)
        .await
        .unwrap();
        // Revocation is final since 20260810179000: once a token leaves
        // 'active' no projection field may be rewritten, so the old
        // revoke-then-reactivate shape can no longer work. Prove the
        // revoked-token rejection on a disposable second token — via the legal
        // active -> revoked transition — and leave the primary token usable for
        // the scope assertions below.
        let revoked_token = "hsmp_customer_route_scope_revoked_token";
        let revoked_token_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
               VALUES($1,'customer-worker',$2,'owner','company_agent',$3,now()+interval '1 hour')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            revoked_token,
        ))
        .bind(worker_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_principal_tokens SET status='revoked' WHERE id=$1")
            .bind(revoked_token_id)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            post(
                state.clone(),
                customer_uri.clone(),
                revoked_token,
                json!({"name":"revoked"})
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
        let foreign_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('customer-auth-foreign','foreign') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            post(
                state.clone(),
                format!("/api/company/companies/{foreign_company_id}/customers"),
                token,
                json!({"name":"foreign"}),
            )
            .await,
            StatusCode::UNAUTHORIZED
        );

        assert_eq!(
            post(
                state.clone(),
                format!("/api/company/companies/{company_id}/customer-requests/{request_id}/promote-task"),
                token,
                json!({"created_by":"forged-owner"}),
            )
            .await,
            StatusCode::FORBIDDEN
        );
        sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
            .bind(delegation_id)
            .bind(SCOPE_TASKS)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            post(
                state.clone(),
                format!("/api/company/companies/{company_id}/customer-requests/{request_id}/promote-task"),
                token,
                json!({"created_by":"forged-owner"}),
            )
            .await,
            StatusCode::OK
        );
        let receipt_actor: String = sqlx::query_scalar(
            "SELECT actor FROM governance_events WHERE company_id=$1 AND action='customer_request_promoted' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(receipt_actor, "customer-worker");
    }
}
