//! Company-scoped operational friction: durable papercut aggregates and occurrences.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::FromRow;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::VerifiedMutationAdmission;
use super::work_package_governance::{redact_text, redact_value, SCOPE_TASKS};
use super::{db_err, no_db};

const PAPERCUT_CATEGORIES: &[&str] = &[
    "dead-end",
    "broken-tool",
    "flaky-command",
    "friction",
    "other",
];
const PAPERCUT_SEVERITIES: &[&str] = &["info", "low", "medium", "high", "critical"];

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/papercuts",
            get(list_papercuts).post(post_papercut),
        )
        .route(
            "/api/company/companies/:company_id/papercuts/:papercut_id/resolve",
            post(post_resolve_papercut),
        )
        .route(
            "/api/company/companies/:company_id/papercuts/:papercut_id/occurrences",
            get(list_papercut_occurrences),
        )
        .route(
            "/api/company/companies/:company_id/papercuts/:papercut_id/promote-task",
            post(post_promote_papercut),
        )
}

#[derive(Debug, FromRow, Serialize)]
struct PapercutRow {
    id: Uuid,
    company_id: Uuid,
    fingerprint: String,
    summary: String,
    latest_context: Option<String>,
    category: String,
    severity: String,
    status: String,
    occurrence_count: i32,
    latest_run_id: Option<Uuid>,
    latest_task_id: Option<Uuid>,
    latest_step_index: Option<i32>,
    latest_step_external_id: Option<String>,
    latest_tool_call_id: Option<String>,
    latest_tool_name: Option<String>,
    opened_by: String,
    last_observed_by: String,
    promoted_task_id: Option<Uuid>,
    promoted_at: Option<String>,
    promoted_by: Option<String>,
    resolved_at: Option<String>,
    resolved_by: Option<String>,
    resolution_note: Option<String>,
    first_seen_at: String,
    last_seen_at: String,
}

#[derive(Debug, FromRow, Serialize)]
struct PapercutOccurrenceRow {
    id: Uuid,
    company_id: Uuid,
    papercut_id: Uuid,
    run_id: Option<Uuid>,
    task_id: Option<Uuid>,
    step_index: Option<i32>,
    step_external_id: Option<String>,
    tool_call_id: Option<String>,
    tool_name: Option<String>,
    authenticated_actor: String,
    summary: String,
    context: Option<String>,
    category: String,
    severity: String,
    occurred_at: String,
}

const PAPERCUT_SELECT: &str = r#"SELECT id,company_id,fingerprint,summary,latest_context,category,severity,status,
    occurrence_count,latest_run_id,latest_task_id,latest_step_index,latest_step_external_id,
    latest_tool_call_id,latest_tool_name,opened_by,last_observed_by,promoted_task_id,
    promoted_at::text,promoted_by,resolved_at::text,resolved_by,resolution_note,
    first_seen_at::text,last_seen_at::text
FROM company_papercuts"#;

#[derive(Deserialize)]
struct ListPapercutsQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    recurring: Option<bool>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

#[derive(Deserialize)]
struct ListPapercutOccurrencesQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

#[derive(Deserialize)]
struct CapturePapercutBody {
    summary: String,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    run_id: Option<Uuid>,
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    step_index: Option<i32>,
    #[serde(default)]
    step_external_id: Option<String>,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    tool_name: Option<String>,
}

#[derive(Deserialize)]
struct ResolvePapercutBody {
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
struct PromotePapercutBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    specification: Option<String>,
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
}

fn normalize_required(value: &str, limit: usize, label: &str) -> Result<String, &'static str> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return Err(match label {
            "summary" => "summary required",
            "title" => "title required",
            _ => "value required",
        });
    }
    if normalized.chars().count() > limit {
        return Err(match label {
            "summary" => "summary must contain at most 500 characters",
            "title" => "title must contain at most 500 characters",
            _ => "value is too long",
        });
    }
    Ok(normalized)
}

fn normalize_optional(value: Option<String>, limit: usize) -> Result<Option<String>, &'static str> {
    let Some(value) = value else { return Ok(None) };
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return Ok(None);
    }
    if normalized.chars().count() > limit {
        return Err("optional papercut evidence field is too long");
    }
    Ok(Some(normalized))
}

fn normalize_choice(
    value: Option<&str>,
    default: &'static str,
    accepted: &[&str],
    error: &'static str,
) -> Result<String, &'static str> {
    let normalized = value.unwrap_or(default).trim().to_ascii_lowercase();
    accepted
        .contains(&normalized.as_str())
        .then_some(normalized)
        .ok_or(error)
}

fn fingerprint(category: &str, summary: &str, tool_name: Option<&str>) -> String {
    let canonical = format!(
        "{}\0{}\0{}",
        category,
        summary.to_ascii_lowercase(),
        tool_name.unwrap_or("").trim().to_ascii_lowercase()
    );
    format!("{:x}", Sha256::digest(canonical.as_bytes()))
}

/// Append one occurrence of the papercut for a failed agent run, in its own
/// tenant transaction. The same lane, status and failure code always yield the
/// same summary, so `company_record_papercut` aggregates repeats into one
/// recurring papercut. `actor` is who settled the run: its host, or a
/// reconciler.
pub(crate) async fn record_run_failure_papercut(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    draft: &company_os_core::run_failure::PapercutDraft,
    actor: &str,
) -> Result<Uuid, sqlx::Error> {
    let summary = redact_text(&draft.summary);
    let context = draft.context.as_deref().map(redact_text);
    let fingerprint = fingerprint(draft.category, &summary, None);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let papercut_id: Uuid = sqlx::query_scalar(
        "SELECT company_record_papercut($1,$2,$3,$4,$5,$6,$7,$8,NULL,NULL,NULL,NULL,$9)",
    )
    .bind(company_id)
    .bind(&fingerprint)
    .bind(&summary)
    .bind(&context)
    .bind(draft.category)
    .bind(draft.severity)
    .bind(run_id)
    .bind(task_id)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(papercut_id)
}

fn bad_request(message: &'static str) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({"error": message})))
}

async fn list_papercuts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListPapercutsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let status = normalize_choice(
        query.status.as_deref(),
        "",
        &["", "open", "promoted", "resolved"],
        "invalid papercut status",
    )
    .map_err(bad_request)?;
    let category = normalize_choice(
        query.category.as_deref(),
        "",
        &[
            "",
            "dead-end",
            "broken-tool",
            "flaky-command",
            "friction",
            "other",
        ],
        "invalid papercut category",
    )
    .map_err(bad_request)?;
    let severity = normalize_choice(
        query.severity.as_deref(),
        "",
        &["", "info", "low", "medium", "high", "critical"],
        "invalid papercut severity",
    )
    .map_err(bad_request)?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let offset = query.offset.unwrap_or(0).max(0);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("list papercuts begin", error))?;
    let sql = format!(
        "{PAPERCUT_SELECT} WHERE company_id=$1 AND ($2='' OR status=$2) AND ($3='' OR category=$3) AND ($4='' OR severity=$4) AND (NOT $5 OR occurrence_count>1) ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'promoted' THEN 1 ELSE 2 END, occurrence_count DESC,last_seen_at DESC LIMIT $6 OFFSET $7"
    );
    let papercuts: Vec<PapercutRow> = sqlx::query_as(&sql)
        .bind(company_id)
        .bind(&status)
        .bind(&category)
        .bind(&severity)
        .bind(query.recurring.unwrap_or(false))
        .bind(limit)
        .bind(offset)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| db_err("list papercuts", error))?;
    let stats: (i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT count(*) FILTER(WHERE status='open'),
                  count(*) FILTER(WHERE occurrence_count>1),
                  count(*) FILTER(WHERE status='open' AND severity IN ('high','critical')),
                  count(*) FILTER(WHERE status='promoted'),
                  COALESCE(sum(occurrence_count),0)
             FROM company_papercuts WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("papercut stats", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("list papercuts commit", error))?;
    Ok(Json(json!({
        "papercuts": papercuts,
        "stats": {"open":stats.0,"recurring":stats.1,"high_priority_open":stats.2,"promoted":stats.3,"occurrences":stats.4}
    })))
}

async fn list_papercut_occurrences(
    State(st): State<ConsoleState>,
    Path((company_id, papercut_id)): Path<(Uuid, Uuid)>,
    Query(query): Query<ListPapercutOccurrencesQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let offset = query.offset.unwrap_or(0).max(0);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("list papercut occurrences begin", error))?;
    let total: Option<i64> = sqlx::query_scalar(
        r#"SELECT occurrence_count::bigint
             FROM company_papercuts
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(papercut_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("read papercut occurrence total", error))?;
    let Some(total) = total else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"papercut not found"})),
        ));
    };
    let occurrences: Vec<PapercutOccurrenceRow> = sqlx::query_as(
        r#"SELECT id,company_id,papercut_id,run_id,task_id,step_index,step_external_id,
                  tool_call_id,tool_name,authenticated_actor,
                  evidence->>'summary' AS summary,
                  evidence->>'context' AS context,
                  evidence->>'category' AS category,
                  evidence->>'severity' AS severity,
                  occurred_at::text
             FROM company_papercut_occurrences
            WHERE company_id=$1 AND papercut_id=$2
            ORDER BY occurred_at DESC,id DESC
            LIMIT $3 OFFSET $4"#,
    )
    .bind(company_id)
    .bind(papercut_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("list papercut occurrences", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("list papercut occurrences commit", error))?;
    Ok(Json(json!({"occurrences":occurrences,"total":total})))
}

async fn begin_papercut_mutation<'a>(
    st: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
) -> Result<(sqlx::Transaction<'a, sqlx::Postgres>, String, Value), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("papercut mutation begin", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) =
        super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE_TASKS)
            .await?;
    Ok((tx, actor, governance))
}

async fn post_papercut(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CapturePapercutBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let summary =
        redact_text(&normalize_required(&body.summary, 500, "summary").map_err(bad_request)?);
    let context = normalize_optional(body.context, 2_000)
        .map_err(bad_request)?
        .map(|value| redact_text(&value));
    let category = normalize_choice(
        body.category.as_deref(),
        "friction",
        PAPERCUT_CATEGORIES,
        "invalid papercut category",
    )
    .map_err(bad_request)?;
    let severity = normalize_choice(
        body.severity.as_deref(),
        "medium",
        PAPERCUT_SEVERITIES,
        "invalid papercut severity",
    )
    .map_err(bad_request)?;
    let step_external_id = normalize_optional(body.step_external_id, 500).map_err(bad_request)?;
    let tool_call_id = normalize_optional(body.tool_call_id, 500).map_err(bad_request)?;
    let tool_name = normalize_optional(body.tool_name, 250)
        .map_err(bad_request)?
        .map(|value| redact_text(&value));
    if (body.step_index.is_some() || step_external_id.is_some()) && body.run_id.is_none() {
        return Err(bad_request("papercut step link requires run_id"));
    }
    let fingerprint = fingerprint(&category, &summary, tool_name.as_deref());
    let (mut tx, actor, governance) =
        begin_papercut_mutation(&st, company_id, &headers, &admission).await?;
    let papercut_id: Uuid = sqlx::query_scalar(
        "SELECT company_record_papercut($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
    )
    .bind(company_id)
    .bind(&fingerprint)
    .bind(&summary)
    .bind(&context)
    .bind(&category)
    .bind(&severity)
    .bind(body.run_id)
    .bind(body.task_id)
    .bind(body.step_index)
    .bind(&step_external_id)
    .bind(&tool_call_id)
    .bind(&tool_name)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("record papercut", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_papercut_recorded",
        "company_papercut",
        &papercut_id.to_string(),
        redact_value(&json!({
            "schema":"company_os.papercut_recorded.v1","fingerprint":fingerprint,
            "category":category,"severity":severity,"run_id":body.run_id,"task_id":body.task_id,
            "step_index":body.step_index,"tool_call_id":tool_call_id,"tool_name":tool_name
        })),
        &governance,
    )
    .await?;
    let sql = format!("{PAPERCUT_SELECT} WHERE company_id=$1 AND id=$2");
    let papercut: PapercutRow = sqlx::query_as(&sql)
        .bind(company_id)
        .bind(papercut_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("read recorded papercut", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("record papercut commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"papercut":papercut}))))
}

async fn post_resolve_papercut(
    State(st): State<ConsoleState>,
    Path((company_id, papercut_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ResolvePapercutBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let note = normalize_optional(body.note, 2_000)
        .map_err(bad_request)?
        .map(|value| redact_text(&value));
    let (mut tx, actor, governance) =
        begin_papercut_mutation(&st, company_id, &headers, &admission).await?;
    let transition: String = sqlx::query_scalar("SELECT company_resolve_papercut($1,$2,$3,$4)")
        .bind(company_id)
        .bind(papercut_id)
        .bind(&note)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("resolve papercut", error))?;
    match transition.as_str() {
        "already_resolved" => {
            tx.commit()
                .await
                .map_err(|error| db_err("resolve papercut idempotent commit", error))?;
            return Ok(Json(json!({
                "papercut_id":papercut_id,"status":"resolved","already_resolved":true
            })));
        }
        "missing" => {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({"error":"papercut not found"})),
            ));
        }
        "conflict" => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"only open papercuts can be resolved"})),
            ));
        }
        "changed" => {}
        _ => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"invalid papercut lifecycle transition"})),
            ));
        }
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_papercut_resolved",
        "company_papercut",
        &papercut_id.to_string(),
        redact_value(&json!({"schema":"company_os.papercut_resolved.v1","note":note})),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("resolve papercut commit", error))?;
    Ok(Json(json!({
        "papercut_id":papercut_id,"status":"resolved","already_resolved":false
    })))
}

async fn post_promote_papercut(
    State(st): State<ConsoleState>,
    Path((company_id, papercut_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PromotePapercutBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let (mut tx, actor, governance) =
        begin_papercut_mutation(&st, company_id, &headers, &admission).await?;
    let papercut: Option<(String, String, Option<String>, String, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT fingerprint,summary,latest_context,category,severity,status,promoted_task_id FROM company_papercuts WHERE company_id=$1 AND id=$2 FOR UPDATE",
    ).bind(company_id).bind(papercut_id).fetch_optional(&mut *tx).await
        .map_err(|error| db_err("read papercut for promotion", error))?;
    let Some((
        papercut_fingerprint,
        summary,
        context,
        category,
        severity,
        status,
        existing_task_id,
    )) = papercut
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"papercut not found"})),
        ));
    };
    if let Some(task_id) = existing_task_id {
        tx.commit()
            .await
            .map_err(|error| db_err("papercut existing promotion commit", error))?;
        return Ok((
            StatusCode::OK,
            Json(json!({"task_id":task_id,"already_promoted":true})),
        ));
    }
    if status != "open" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"only open papercuts can be promoted"})),
        ));
    }
    let title = match body.title {
        Some(title) => redact_text(&normalize_required(&title, 500, "title").map_err(bad_request)?),
        None => format!("Fix recurring friction: {summary}"),
    };
    let specification = body
        .specification
        .and_then(|value| {
            let trimmed = value.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .map(|value| redact_text(&value))
        .or_else(|| context.clone())
        .unwrap_or_else(|| format!("Resolve Company OS papercut {papercut_id}."));
    let priority = body
        .priority
        .unwrap_or(match severity.as_str() {
            "critical" => 100,
            "high" => 80,
            "medium" => 50,
            "low" => 25,
            _ => 10,
        })
        .clamp(0, 100);
    let display_number = super::http_tasks::next_task_display_number_tx(&mut tx, company_id)
        .await
        .map_err(|error| db_err("papercut task display number", error))?;
    let capability_refs = json!([{"kind":"papercut","ref":papercut_id,"role":"operational_friction","category":category,"fingerprint":papercut_fingerprint}]);
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,specification,capability_refs,state,owner_persona,priority,display_number)
           VALUES($1,$2,$3,$4,'open',$5,$6,$7) RETURNING id"#,
    ).bind(company_id).bind(&title).bind(&specification).bind(SqlxJson(capability_refs))
        .bind(body.owner_persona.as_deref().map(str::trim).filter(|value| !value.is_empty()))
        .bind(priority).bind(display_number).fetch_one(&mut *tx).await
        .map_err(|error| db_err("promote papercut task", error))?;
    let bound: bool = sqlx::query_scalar("SELECT company_bind_papercut_promoted_task($1,$2,$3,$4)")
        .bind(company_id)
        .bind(papercut_id)
        .bind(task_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("bind papercut promotion", error))?;
    if !bound {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"papercut promotion lost a concurrent lifecycle transition"})),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_created",
        "task",
        &task_id.to_string(),
        redact_value(&json!({
            "schema":"company_os.papercut_task_created.v1",
            "source":"company_papercut_promotion",
            "papercut_id":papercut_id,
            "papercut_fingerprint":papercut_fingerprint,
            "category":category,
            "priority":priority,
        })),
        &governance,
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,company_id,&actor,"company_papercut_promoted","company_papercut",
        &papercut_id.to_string(),redact_value(&json!({"schema":"company_os.papercut_promoted.v1","task_id":task_id,"priority":priority})),&governance,
    ).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("promote papercut commit", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"task_id":task_id,"already_promoted":false})),
    ))
}

#[cfg(test)]
mod tests {
    use sqlx::types::Json as SqlxJson;
    use uuid::Uuid;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn duplicate_capture_preserves_occurrences_and_increments_one_aggregate(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('papercut-dedupe','Papercut dedupe') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");

        let mut tx = pool.begin().await.expect("begin tenant transaction");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .expect("bind tenant");

        let first_id: Uuid = sqlx::query_scalar(
            "SELECT company_record_papercut($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
        )
        .bind(company_id)
        .bind("a".repeat(64))
        .bind("Build runner intermittently hangs")
        .bind("Observed while linking the root test target")
        .bind("flaky-command")
        .bind("medium")
        .bind(Option::<Uuid>::None)
        .bind(Option::<Uuid>::None)
        .bind(Option::<i32>::None)
        .bind(Option::<String>::None)
        .bind(Option::<String>::None)
        .bind("cargo test")
        .bind("agent:test")
        .fetch_one(&mut *tx)
        .await
        .expect("record first papercut");

        let second_id: Uuid = sqlx::query_scalar(
            "SELECT company_record_papercut($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
        )
        .bind(company_id)
        .bind("a".repeat(64))
        .bind("Build runner intermittently hangs")
        .bind("Observed again while linking")
        .bind("flaky-command")
        .bind("medium")
        .bind(Option::<Uuid>::None)
        .bind(Option::<Uuid>::None)
        .bind(Option::<i32>::None)
        .bind(Option::<String>::None)
        .bind(Option::<String>::None)
        .bind("cargo test")
        .bind("agent:test")
        .fetch_one(&mut *tx)
        .await
        .expect("record duplicate papercut");

        assert_eq!(first_id, second_id, "duplicates must share one aggregate");
        let (occurrence_count, occurrence_rows): (i32, i64) = sqlx::query_as(
            r#"SELECT papercut.occurrence_count,
                      (SELECT count(*) FROM company_papercut_occurrences occurrence
                        WHERE occurrence.papercut_id = papercut.id)
                 FROM company_papercuts papercut
                WHERE papercut.company_id = $1 AND papercut.id = $2"#,
        )
        .bind(company_id)
        .bind(first_id)
        .fetch_one(&mut *tx)
        .await
        .expect("read aggregate and occurrences");
        assert_eq!(occurrence_count, 2);
        assert_eq!(occurrence_rows, 2, "dedupe must not discard evidence");

        let contexts: Vec<SqlxJson<serde_json::Value>> = sqlx::query_scalar(
            "SELECT evidence FROM company_papercut_occurrences WHERE papercut_id=$1 ORDER BY occurred_at,id",
        )
        .bind(first_id)
        .fetch_all(&mut *tx)
        .await
        .expect("read occurrence evidence");
        assert_eq!(contexts.len(), 2);
        assert_eq!(
            contexts[0].0["context"],
            "Observed while linking the root test target"
        );
        assert_eq!(contexts[1].0["context"], "Observed again while linking");
    }
}
