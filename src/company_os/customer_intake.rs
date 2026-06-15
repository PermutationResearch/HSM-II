//! Customer profiles and customer-request intake.
//!
//! This is the first Plane-parity product slice: customer feedback/support/sales
//! requests become Company OS tasks, preserving the agent execution spine.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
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
use super::{bad_request, db_err, next_task_display_number_tx, no_db, not_found, verify_company};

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
    #[serde(default)]
    created_by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PromoteRequestBody {
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    created_by: Option<String>,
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
    Json(body): Json<CreateCustomerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(bad_request("name is required"));
    }
    let status = normalize_customer_status(body.status)?;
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
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("create_customer", e))?;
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
    Json(body): Json<CreateCustomerRequestBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(bad_request("title is required"));
    }
    let request_type = normalize_request_type(body.request_type)?;
    let source = trim_optional(body.source).unwrap_or_else(|| "manual".to_string());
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
    .bind(source)
    .bind(trim_optional(body.source_ref))
    .bind(title)
    .bind(trim_optional(body.body))
    .bind(request_type)
    .bind(body.priority.unwrap_or(0))
    .bind(SqlxJson(body.evidence.unwrap_or_else(|| json!({}))))
    .bind(SqlxJson(body.intake_meta.unwrap_or_else(|| json!({}))))
    .bind(trim_optional(body.created_by))
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("create_customer_request", e))?;
    Ok(Json(json!({ "customer_request": row.0 })))
}

async fn promote_customer_request_to_task(
    State(st): State<ConsoleState>,
    Path((company_id, request_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<PromoteRequestBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("promote_customer_request_to_task.begin", e))?;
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
           FOR UPDATE"#,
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

    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload)
           VALUES ($1,$2,'customer_request_promoted','customer_request',$3,$4)"#,
    )
    .bind(company_id)
    .bind(trim_optional(body.created_by).unwrap_or_else(|| "operator".to_string()))
    .bind(request_id.to_string())
    .bind(SqlxJson(json!({ "task_id": task_id, "priority": priority, "flat_intake": flat_intake.clone() })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("promote_customer_request_to_task.governance", e))?;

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
}
