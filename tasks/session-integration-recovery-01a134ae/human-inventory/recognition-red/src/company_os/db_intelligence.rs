//! Database-to-CXO intelligence preview.
//!
//! This module is intentionally read-only. It inspects a caller-provided
//! PostgreSQL database, redacts small samples, and returns reviewable business
//! entity/KPI/dashboard/check candidates. It does not persist credentials,
//! schedule workflows, or create tasks.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{postgres::PgPoolOptions, Row};
use url::Url;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::verify_company;

const DEFAULT_MAX_TABLES: usize = 12;
const DEFAULT_SAMPLE_ROWS: i64 = 3;
const MAX_TABLES_LIMIT: usize = 30;
const MAX_SAMPLE_ROWS: i64 = 10;
const MAX_TEXT_CHARS: usize = 160;

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/intelligence/db-preview",
        post(post_db_intelligence_preview),
    )
}

#[derive(Debug, Deserialize)]
struct DbPreviewBody {
    database_url: String,
    #[serde(default)]
    include_schemas: Option<Vec<String>>,
    #[serde(default)]
    max_tables: Option<usize>,
    #[serde(default)]
    sample_rows: Option<i64>,
}

#[derive(Debug, Serialize, Clone)]
struct ColumnBrief {
    name: String,
    data_type: String,
    nullable: bool,
}

#[derive(Debug, Serialize)]
struct TableBrief {
    schema: String,
    name: String,
    columns: Vec<ColumnBrief>,
    sample_rows: Vec<Value>,
    inferred_entity: String,
    kpi_candidates: Vec<Value>,
    dashboard_cards: Vec<Value>,
    recurring_checks: Vec<Value>,
}

#[derive(Debug, sqlx::FromRow)]
struct ColumnRow {
    table_schema: String,
    table_name: String,
    column_name: String,
    data_type: String,
    is_nullable: String,
}

async fn post_db_intelligence_preview(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<DbPreviewBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref company_pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(company_pool, company_id).await?;

    let database_url = body.database_url.trim();
    validate_postgres_url(database_url)?;
    enforce_db_preview_access(database_url)?;
    let max_tables = body
        .max_tables
        .unwrap_or(DEFAULT_MAX_TABLES)
        .clamp(1, MAX_TABLES_LIMIT);
    let requested_sample_rows = body
        .sample_rows
        .unwrap_or(DEFAULT_SAMPLE_ROWS)
        .clamp(0, MAX_SAMPLE_ROWS);
    let sample_rows = if db_preview_sample_rows_enabled() {
        requested_sample_rows
    } else {
        0
    };
    let include_schemas = body
        .include_schemas
        .unwrap_or_else(|| vec!["public".to_string()])
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if include_schemas.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "include_schemas must include at least one schema"})),
        ));
    }

    let inspected_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(database_url)
        .await
        .map_err(|e| {
            tracing::warn!(target: "hsm.db_intelligence", error = %e, "database preview connect failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": "could not connect to preview database"})),
            )
        })?;

    let columns = load_columns(&inspected_pool, &include_schemas, max_tables).await?;
    let mut tables = group_tables(columns);
    tables.truncate(max_tables);

    for table in &mut tables {
        table.sample_rows = if sample_rows > 0 {
            sample_table_rows(&inspected_pool, table, sample_rows).await?
        } else {
            Vec::new()
        };
        table.inferred_entity = infer_entity_name(&table.name);
        table.kpi_candidates = infer_kpis(table);
        table.dashboard_cards = infer_dashboard_cards(table);
        table.recurring_checks = infer_recurring_checks(table);
    }

    let business_model = infer_business_model(&tables);
    let cxo_briefings = infer_cxo_briefings(&business_model, &tables);
    let semantic_onboarding = infer_semantic_onboarding(&business_model, &tables);
    let executive_dashboard = infer_executive_dashboard(&business_model, &tables);
    let role_briefings = infer_role_briefings(&business_model, &tables);
    let scheduled_insight_workflows = infer_scheduled_insight_workflows(&tables);

    Ok(Json(json!({
        "status": "preview",
        "review_only": true,
        "product_surface": "executive_dashboard_first",
        "bi_value_prop": infer_bi_value_prop(&business_model, &tables),
        "safety": {
            "sample_rows_per_table": sample_rows,
            "redaction": "likely secrets and long text are redacted/truncated",
            "persistence": "none; database_url is not stored",
            "side_effects": "none"
        },
        "semantic_onboarding": semantic_onboarding,
        "business_model": business_model,
        "executive_dashboard": executive_dashboard,
        "tables": tables,
        "entities": tables.iter().map(|t| json!({
            "table": format!("{}.{}", t.schema, t.name),
            "entity": t.inferred_entity,
            "confidence": entity_confidence(t),
        })).collect::<Vec<_>>(),
        "cxo_briefings": cxo_briefings,
        "role_briefings": role_briefings,
        "scheduled_insight_workflows": scheduled_insight_workflows,
        "next_actions": [
            "Use executive_dashboard as the default first product surface.",
            "Show role_briefings immediately for CEO/CFO/COO/CX.",
            "Promote approved KPI/check candidates into RuntimePolicyDelta or workflow proposals.",
            "Only after approval, create recurring checks and route anomalies into tasks/governance."
        ]
    })))
}

async fn load_columns(
    pool: &sqlx::PgPool,
    schemas: &[String],
    max_tables: usize,
) -> Result<Vec<ColumnRow>, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, ColumnRow>(
        r#"WITH picked_tables AS (
               SELECT table_schema, table_name
               FROM information_schema.tables
               WHERE table_type = 'BASE TABLE'
                 AND table_schema = ANY($1)
               ORDER BY table_schema, table_name
               LIMIT $2
           )
           SELECT c.table_schema, c.table_name, c.column_name, c.data_type,
                  c.is_nullable
           FROM information_schema.columns c
           JOIN picked_tables p
             ON p.table_schema = c.table_schema
            AND p.table_name = c.table_name
           ORDER BY c.table_schema, c.table_name, c.ordinal_position"#,
    )
    .bind(schemas)
    .bind(max_tables as i64)
    .fetch_all(pool)
    .await
    .map_err(db_preview_err)
}

fn group_tables(columns: Vec<ColumnRow>) -> Vec<TableBrief> {
    let mut out: Vec<TableBrief> = Vec::new();
    for col in columns {
        let needs_new = out
            .last()
            .map(|t| t.schema != col.table_schema || t.name != col.table_name)
            .unwrap_or(true);
        if needs_new {
            out.push(TableBrief {
                schema: col.table_schema.clone(),
                name: col.table_name.clone(),
                columns: Vec::new(),
                sample_rows: Vec::new(),
                inferred_entity: String::new(),
                kpi_candidates: Vec::new(),
                dashboard_cards: Vec::new(),
                recurring_checks: Vec::new(),
            });
        }
        if let Some(t) = out.last_mut() {
            t.columns.push(ColumnBrief {
                name: col.column_name,
                data_type: col.data_type,
                nullable: col.is_nullable.eq_ignore_ascii_case("yes"),
            });
        }
    }
    out
}

async fn sample_table_rows(
    pool: &sqlx::PgPool,
    table: &TableBrief,
    limit: i64,
) -> Result<Vec<Value>, (StatusCode, Json<Value>)> {
    let cols = table
        .columns
        .iter()
        .take(20)
        .map(|c| quote_ident(&c.name))
        .collect::<Vec<_>>()
        .join(", ");
    if cols.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {cols} FROM {}.{} LIMIT $1",
        quote_ident(&table.schema),
        quote_ident(&table.name)
    );
    let rows = sqlx::query(&sql)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(db_preview_err)?;

    let mut out = Vec::new();
    for row in rows {
        let mut obj = Map::new();
        for col in table.columns.iter().take(20) {
            obj.insert(
                col.name.clone(),
                sample_value(&row, &col.name, &col.data_type),
            );
        }
        out.push(Value::Object(obj));
    }
    Ok(out)
}

fn sample_value(row: &sqlx::postgres::PgRow, column: &str, data_type: &str) -> Value {
    if likely_secret_column(column) {
        return json!("[redacted]");
    }
    let dt = data_type.to_ascii_lowercase();
    if dt.contains("int") {
        return row
            .try_get::<Option<i64>, _>(column)
            .ok()
            .flatten()
            .map(Value::from)
            .unwrap_or(Value::Null);
    }
    if dt.contains("double")
        || dt.contains("real")
        || dt.contains("numeric")
        || dt.contains("decimal")
    {
        return row
            .try_get::<Option<f64>, _>(column)
            .ok()
            .flatten()
            .map(Value::from)
            .unwrap_or(Value::Null);
    }
    if dt.contains("bool") {
        return row
            .try_get::<Option<bool>, _>(column)
            .ok()
            .flatten()
            .map(Value::from)
            .unwrap_or(Value::Null);
    }
    if dt.contains("date") || dt.contains("time") {
        return row
            .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>(column)
            .ok()
            .flatten()
            .map(|v| Value::from(v.to_rfc3339()))
            .or_else(|| {
                row.try_get::<Option<String>, _>(column)
                    .ok()
                    .flatten()
                    .map(Value::from)
            })
            .unwrap_or(Value::Null);
    }
    row.try_get::<Option<String>, _>(column)
        .ok()
        .flatten()
        .map(|s| Value::from(redact_text(column, &s)))
        .unwrap_or(Value::Null)
}

fn infer_business_model(tables: &[TableBrief]) -> Value {
    let names = tables
        .iter()
        .map(|t| t.name.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let model =
        if names.contains("subscription") || names.contains("invoice") || names.contains("payment")
        {
            "subscription_or_payments_business"
        } else if names.contains("order") || names.contains("product") || names.contains("cart") {
            "commerce_or_marketplace"
        } else if names.contains("ticket") || names.contains("issue") || names.contains("support") {
            "support_or_operations"
        } else if names.contains("lead") || names.contains("deal") || names.contains("pipeline") {
            "sales_led_business"
        } else if names.contains("user") || names.contains("account") || names.contains("event") {
            "product_usage_business"
        } else {
            "unknown_operating_database"
        };
    json!({
        "label": model,
        "confidence": if model == "unknown_operating_database" { 0.35 } else { 0.65 },
        "evidence_tables": tables.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
    })
}

fn infer_entity_name(table_name: &str) -> String {
    let trimmed = table_name.trim_end_matches('s').replace('_', " ");
    if trimmed.is_empty() {
        "unknown entity".to_string()
    } else {
        trimmed
    }
}

fn infer_kpis(table: &TableBrief) -> Vec<Value> {
    let mut out = Vec::new();
    let cols = lower_col_names(table);
    if cols.iter().any(|c| is_money_col(c)) {
        out.push(json!({
            "kpi_key": format!("{}_revenue_or_value", table.name),
            "label": format!("Total value in {}", table.name),
            "measure": "sum monetary columns",
            "confidence": 0.60,
        }));
    }
    if cols.iter().any(|c| c == "status" || c.ends_with("_status")) {
        out.push(json!({
            "kpi_key": format!("{}_status_breakdown", table.name),
            "label": format!("{} by status", infer_entity_name(&table.name)),
            "measure": "count grouped by status",
            "confidence": 0.70,
        }));
    }
    if cols.iter().any(|c| is_timestamp_col(c)) {
        out.push(json!({
            "kpi_key": format!("{}_trend", table.name),
            "label": format!("{} trend over time", infer_entity_name(&table.name)),
            "measure": "count by day/week",
            "confidence": 0.65,
        }));
    }
    if out.is_empty() {
        out.push(json!({
            "kpi_key": format!("{}_count", table.name),
            "label": format!("Total {}", infer_entity_name(&table.name)),
            "measure": "count rows",
            "confidence": 0.45,
        }));
    }
    out
}

fn infer_dashboard_cards(table: &TableBrief) -> Vec<Value> {
    infer_kpis(table)
        .into_iter()
        .take(3)
        .map(|kpi| {
            json!({
                "title": kpi.get("label").cloned().unwrap_or(Value::Null),
                "role": dashboard_role_for_table(&table.name),
                "source_table": format!("{}.{}", table.schema, table.name),
                "kpi_key": kpi.get("kpi_key").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

fn infer_recurring_checks(table: &TableBrief) -> Vec<Value> {
    let cols = lower_col_names(table);
    let mut checks = Vec::new();
    if cols.iter().any(|c| c == "status" || c.ends_with("_status")) {
        checks.push(json!({
            "check_key": format!("{}_stuck_status_check", table.name),
            "cadence": "daily",
            "condition": "status counts move outside reviewed baseline",
            "route_to": "governance_review"
        }));
    }
    if cols.iter().any(|c| is_money_col(c)) {
        checks.push(json!({
            "check_key": format!("{}_value_anomaly_check", table.name),
            "cadence": "daily",
            "condition": "monetary total changes more than reviewed threshold",
            "route_to": "finance_task"
        }));
    }
    checks
}

fn infer_cxo_briefings(business_model: &Value, tables: &[TableBrief]) -> Value {
    let top_tables = tables
        .iter()
        .take(5)
        .map(|t| format!("{}.{}", t.schema, t.name))
        .collect::<Vec<_>>();
    json!({
        "ceo": {
            "focus": "business model, growth constraints, operational risk",
            "first_questions": ["What moved this week?", "Which metric is off-plan?", "Which team owns the bottleneck?"],
            "evidence_tables": top_tables,
        },
        "cfo": {
            "focus": "revenue, cost, cash, billing, anomaly checks",
            "candidate_kpis": collect_role_kpis(tables, "cfo"),
        },
        "coo": {
            "focus": "throughput, queues, stuck work, SLA risk",
            "candidate_kpis": collect_role_kpis(tables, "coo"),
        },
        "cx": {
            "focus": "customers, support, churn/retention signals",
            "candidate_kpis": collect_role_kpis(tables, "cx"),
        },
        "business_model": business_model,
    })
}

fn infer_semantic_onboarding(business_model: &Value, tables: &[TableBrief]) -> Value {
    let primary_entities = tables
        .iter()
        .take(10)
        .map(|t| {
            json!({
                "entity": t.inferred_entity,
                "table": format!("{}.{}", t.schema, t.name),
                "role": dashboard_role_for_table(&t.name),
                "confidence": entity_confidence(t),
                "signals": entity_signals(t),
            })
        })
        .collect::<Vec<_>>();

    let operating_domains = infer_operating_domains(tables);
    json!({
        "status": "generated_from_schema_and_redacted_samples",
        "business_model_label": business_model.get("label").cloned().unwrap_or(Value::Null),
        "one_sentence": semantic_one_sentence(business_model, &operating_domains),
        "primary_entities": primary_entities,
        "operating_domains": operating_domains,
        "confidence": onboarding_confidence(tables),
    })
}

fn infer_executive_dashboard(business_model: &Value, tables: &[TableBrief]) -> Value {
    let cards = tables
        .iter()
        .flat_map(|t| t.dashboard_cards.clone())
        .take(12)
        .collect::<Vec<_>>();
    let sections = vec![
        json!({
            "section_key": "north_star",
            "title": "North star",
            "cards": cards.iter().filter(|c| card_role(c, "ceo")).take(4).cloned().collect::<Vec<_>>()
        }),
        json!({
            "section_key": "money",
            "title": "Money",
            "cards": cards.iter().filter(|c| card_role(c, "cfo")).take(4).cloned().collect::<Vec<_>>()
        }),
        json!({
            "section_key": "operations",
            "title": "Operations",
            "cards": cards.iter().filter(|c| card_role(c, "coo")).take(4).cloned().collect::<Vec<_>>()
        }),
        json!({
            "section_key": "customers",
            "title": "Customers",
            "cards": cards.iter().filter(|c| card_role(c, "cx")).take(4).cloned().collect::<Vec<_>>()
        }),
    ];
    json!({
        "surface": "cxo_dashboard",
        "headline": dashboard_headline(business_model),
        "layout": "default_first_screen",
        "cards": cards,
        "sections": sections,
        "empty_state": "Connect a production replica or approve more tables to strengthen the dashboard.",
    })
}

fn infer_role_briefings(business_model: &Value, tables: &[TableBrief]) -> Value {
    let domains = infer_operating_domains(tables);
    json!({
        "ceo": role_briefing("CEO", business_model, tables, &domains),
        "cfo": role_briefing("CFO", business_model, tables, &domains),
        "coo": role_briefing("COO", business_model, tables, &domains),
        "cx": role_briefing("CX", business_model, tables, &domains),
    })
}

fn infer_scheduled_insight_workflows(tables: &[TableBrief]) -> Vec<Value> {
    let mut out = Vec::new();
    for table in tables {
        for check in &table.recurring_checks {
            let check_key = check
                .get("check_key")
                .and_then(Value::as_str)
                .unwrap_or("database_insight_check");
            out.push(json!({
                "workflow_key": format!("scheduled_{check_key}"),
                "title": format!("Watch {}", infer_entity_name(&table.name)),
                "cadence": check.get("cadence").cloned().unwrap_or_else(|| json!("daily")),
                "source_table": format!("{}.{}", table.schema, table.name),
                "condition": check.get("condition").cloned().unwrap_or(Value::Null),
                "on_anomaly": {
                    "create_task": true,
                    "task_owner_role": check.get("route_to").cloned().unwrap_or_else(|| json!("operator")),
                    "write_governance_event": true,
                    "severity": "medium"
                },
                "promotion_required": true,
            }));
        }
    }
    if out.is_empty() {
        out.push(json!({
            "workflow_key": "scheduled_schema_growth_review",
            "title": "Review database growth and schema drift",
            "cadence": "weekly",
            "condition": "row counts or schema shape changes after approved baseline",
            "on_anomaly": {
                "create_task": true,
                "task_owner_role": "operator",
                "write_governance_event": true,
                "severity": "low"
            },
            "promotion_required": true,
        }));
    }
    out.into_iter().take(12).collect()
}

fn infer_bi_value_prop(business_model: &Value, tables: &[TableBrief]) -> Value {
    json!({
        "headline": "Connect a database; get an executive operating dashboard in minutes.",
        "positioning": "BI-style onboarding for Company OS: schema becomes business entities, entities become KPIs, KPIs become scheduled agent workflows.",
        "model": business_model.get("label").cloned().unwrap_or(Value::Null),
        "detected_tables": tables.len(),
        "first_screen": "executive_dashboard",
        "native_loop": "dashboard insight -> scheduled check -> anomaly -> task/governance"
    })
}

fn role_briefing(
    role: &str,
    business_model: &Value,
    tables: &[TableBrief],
    domains: &[String],
) -> Value {
    let role_key = role.to_ascii_lowercase();
    let kpis = collect_role_kpis(tables, &role_key);
    let tables_for_role = tables
        .iter()
        .filter(|t| dashboard_role_for_table(&t.name).eq_ignore_ascii_case(&role_key))
        .take(5)
        .map(|t| format!("{}.{}", t.schema, t.name))
        .collect::<Vec<_>>();
    json!({
        "role": role,
        "briefing": format!(
            "{} view generated from {} detected operating domains. Start with {}, then approve scheduled checks for anomalies.",
            role,
            domains.len(),
            dashboard_headline(business_model)
        ),
        "priority_questions": role_questions(&role_key),
        "candidate_kpis": kpis,
        "evidence_tables": tables_for_role,
        "recommended_cadence": if role_key == "ceo" { "weekly" } else { "daily" },
    })
}

fn role_questions(role: &str) -> Vec<&'static str> {
    match role {
        "cfo" => vec![
            "What changed in revenue, cash, billing, or payment risk?",
            "Which monetary anomaly needs review?",
            "Which customer/account segment is driving the change?",
        ],
        "coo" => vec![
            "Which queues are growing?",
            "Where are statuses stuck?",
            "Which process needs an owner today?",
        ],
        "cx" => vec![
            "Which customers or users show risk?",
            "Which support or lifecycle signal changed?",
            "Which account needs follow-up?",
        ],
        _ => vec![
            "What moved?",
            "What is off-plan?",
            "Which owner should act next?",
        ],
    }
}

fn infer_operating_domains(tables: &[TableBrief]) -> Vec<String> {
    let mut domains = Vec::new();
    for table in tables {
        let role = dashboard_role_for_table(&table.name);
        let label = match role {
            "cfo" => "finance",
            "coo" => "operations",
            "cx" => "customer",
            _ => "strategy",
        };
        if !domains.iter().any(|d| d == label) {
            domains.push(label.to_string());
        }
    }
    domains
}

fn entity_signals(table: &TableBrief) -> Vec<String> {
    let cols = lower_col_names(table);
    let mut signals = Vec::new();
    if cols.iter().any(|c| c == "status" || c.ends_with("_status")) {
        signals.push("status_lifecycle".to_string());
    }
    if cols.iter().any(|c| is_money_col(c)) {
        signals.push("monetary_value".to_string());
    }
    if cols.iter().any(|c| is_timestamp_col(c)) {
        signals.push("time_series".to_string());
    }
    if cols
        .iter()
        .any(|c| c.contains("user") || c.contains("customer"))
    {
        signals.push("customer_or_user".to_string());
    }
    if signals.is_empty() {
        signals.push("row_count".to_string());
    }
    signals
}

fn semantic_one_sentence(business_model: &Value, domains: &[String]) -> String {
    let label = business_model
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("unknown_operating_database")
        .replace('_', " ");
    if domains.is_empty() {
        format!(
            "This looks like a {label} with limited operational signal in the inspected tables."
        )
    } else {
        format!(
            "This looks like a {label} with visible {} signals.",
            domains.join(", ")
        )
    }
}

fn onboarding_confidence(tables: &[TableBrief]) -> f64 {
    if tables.is_empty() {
        return 0.0;
    }
    let avg = tables.iter().map(entity_confidence).sum::<f64>() / tables.len() as f64;
    (avg * 100.0).round() / 100.0
}

fn dashboard_headline(business_model: &Value) -> String {
    let label = business_model
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("operating_database")
        .replace('_', " ");
    format!("Executive view for {label}")
}

fn card_role(card: &Value, role: &str) -> bool {
    card.get("role")
        .and_then(Value::as_str)
        .map(|r| r == role)
        .unwrap_or(false)
}

fn collect_role_kpis(tables: &[TableBrief], role: &str) -> Vec<Value> {
    tables
        .iter()
        .flat_map(|t| t.kpi_candidates.clone())
        .filter(|k| {
            let s = k.to_string().to_ascii_lowercase();
            match role {
                "cfo" => s.contains("value") || s.contains("revenue") || s.contains("payment"),
                "coo" => s.contains("status") || s.contains("trend") || s.contains("count"),
                "cx" => s.contains("customer") || s.contains("user") || s.contains("support"),
                _ => true,
            }
        })
        .take(8)
        .collect()
}

fn dashboard_role_for_table(table_name: &str) -> &'static str {
    let t = table_name.to_ascii_lowercase();
    if t.contains("invoice") || t.contains("payment") || t.contains("subscription") {
        "cfo"
    } else if t.contains("ticket")
        || t.contains("support")
        || t.contains("user")
        || t.contains("customer")
    {
        "cx"
    } else if t.contains("task") || t.contains("order") || t.contains("shipment") {
        "coo"
    } else {
        "ceo"
    }
}

fn lower_col_names(table: &TableBrief) -> Vec<String> {
    table
        .columns
        .iter()
        .map(|c| c.name.to_ascii_lowercase())
        .collect()
}

fn entity_confidence(table: &TableBrief) -> f64 {
    let cols = lower_col_names(table);
    let has_id = cols.iter().any(|c| c == "id" || c.ends_with("_id"));
    let has_time = cols.iter().any(|c| is_timestamp_col(c));
    match (has_id, has_time) {
        (true, true) => 0.70,
        (true, false) | (false, true) => 0.55,
        _ => 0.40,
    }
}

fn is_money_col(col: &str) -> bool {
    [
        "amount", "price", "cost", "revenue", "total", "subtotal", "mrr", "arr",
    ]
    .iter()
    .any(|needle| col.contains(needle))
}

fn is_timestamp_col(col: &str) -> bool {
    col.ends_with("_at") || col.contains("date") || col.contains("time")
}

fn likely_secret_column(col: &str) -> bool {
    let c = col.to_ascii_lowercase();
    ["password", "secret", "token", "key", "credential", "hash"]
        .iter()
        .any(|needle| c.contains(needle))
}

fn redact_text(column: &str, value: &str) -> String {
    if likely_secret_column(column) {
        return "[redacted]".to_string();
    }
    let mut out = value.replace('\n', " ");
    if out.contains('@') {
        out = "[redacted-email]".to_string();
    }
    if out.len() > MAX_TEXT_CHARS {
        crate::text_boundary::truncate(&mut out, MAX_TEXT_CHARS);
        out.push('…');
    }
    out
}

fn quote_ident(raw: &str) -> String {
    format!("\"{}\"", raw.replace('"', "\"\""))
}

fn validate_postgres_url(url: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if url.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "database_url is required"})),
        ));
    }
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "database_url must be a PostgreSQL URL"})),
        ));
    }
    Ok(())
}

fn env_truthy(name: &str, default: bool) -> bool {
    std::env::var(name)
        .ok()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            matches!(v.as_str(), "1" | "true" | "yes" | "on")
        })
        .unwrap_or(default)
}

fn split_env_set(name: &str) -> std::collections::HashSet<String> {
    std::env::var(name)
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn db_preview_enabled() -> bool {
    env_truthy("HSM_DB_INTELLIGENCE_PREVIEW_ENABLED", false)
}

fn db_preview_allow_any_host() -> bool {
    env_truthy("HSM_DB_INTELLIGENCE_ALLOW_ANY_HOST", false)
}

fn db_preview_sample_rows_enabled() -> bool {
    env_truthy("HSM_DB_INTELLIGENCE_SAMPLE_ROWS_ENABLED", false)
}

fn enforce_db_preview_access(database_url: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if !db_preview_enabled() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "db intelligence preview is disabled",
                "enable_with": "HSM_DB_INTELLIGENCE_PREVIEW_ENABLED=1"
            })),
        ));
    }
    if db_preview_allow_any_host() {
        return Ok(());
    }
    let allowed = split_env_set("HSM_DB_INTELLIGENCE_ALLOWED_HOSTS");
    if allowed.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "db intelligence preview requires an allowlisted host",
                "configure": "HSM_DB_INTELLIGENCE_ALLOWED_HOSTS=host1,host2 or HSM_DB_INTELLIGENCE_ALLOW_ANY_HOST=1"
            })),
        ));
    }
    let parsed = Url::parse(database_url).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "database_url could not be parsed" })),
        )
    })?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() || !allowed.contains(&host) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "database host is not allowlisted",
                "host": host
            })),
        ));
    }
    Ok(())
}

fn db_preview_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    tracing::warn!(target: "hsm.db_intelligence", error = %e, "database preview failed");
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({ "error": "database preview query failed" })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
    }

    fn clear_preview_env() {
        std::env::remove_var("HSM_DB_INTELLIGENCE_PREVIEW_ENABLED");
        std::env::remove_var("HSM_DB_INTELLIGENCE_ALLOW_ANY_HOST");
        std::env::remove_var("HSM_DB_INTELLIGENCE_ALLOWED_HOSTS");
        std::env::remove_var("HSM_DB_INTELLIGENCE_SAMPLE_ROWS_ENABLED");
    }

    #[test]
    fn db_preview_access_is_default_deny() {
        let _g = env_lock();
        clear_preview_env();
        let err = enforce_db_preview_access("postgres://u:p@db.example.com:5432/app").unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        clear_preview_env();
    }

    #[test]
    fn db_preview_access_requires_allowlisted_host() {
        let _g = env_lock();
        clear_preview_env();
        std::env::set_var("HSM_DB_INTELLIGENCE_PREVIEW_ENABLED", "1");
        std::env::set_var("HSM_DB_INTELLIGENCE_ALLOWED_HOSTS", "db.example.com");
        enforce_db_preview_access("postgres://u:p@db.example.com:5432/app").unwrap();
        let err =
            enforce_db_preview_access("postgres://u:p@other.example.com:5432/app").unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
        clear_preview_env();
    }
}
