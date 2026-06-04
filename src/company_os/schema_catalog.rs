//! Schema catalog for agents: tables/columns/types, semantic metadata, search, safe SQL, evolution.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{postgres::PgPoolOptions, Column, PgPool, Row};
use std::path::PathBuf;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::verify_company;

const DEFAULT_MAX_TABLES: usize = 200;
const DEFAULT_QUERY_LIMIT: i64 = 100;
const MAX_QUERY_LIMIT: i64 = 500;
const QUERY_TIMEOUT_SECS: u64 = 30;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/schema-catalog/sources",
            get(list_sources).post(sync_catalog),
        )
        .route(
            "/api/company/companies/:company_id/schema-catalog/search",
            get(search_catalog),
        )
        .route(
            "/api/company/companies/:company_id/schema-catalog/describe",
            get(describe_table),
        )
        .route(
            "/api/company/companies/:company_id/schema-catalog/query",
            post(safe_sql_query),
        )
        .route(
            "/api/company/companies/:company_id/schema-catalog/evolution",
            get(schema_evolution),
        )
}

#[derive(Debug, sqlx::FromRow)]
struct ColumnRow {
    table_schema: String,
    table_name: String,
    column_name: String,
    data_type: String,
    is_nullable: String,
    ordinal_position: i32,
}

#[derive(Debug, Clone)]
struct ColBrief {
    name: String,
    data_type: String,
    nullable: bool,
    ordinal: i32,
}

#[derive(Debug, Clone)]
struct TableBrief {
    schema: String,
    name: String,
    columns: Vec<ColBrief>,
}

fn infer_entity_name(table_name: &str) -> String {
    let t = table_name.trim().trim_end_matches('s');
    t.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn infer_domain_role(table_name: &str) -> &'static str {
    let t = table_name.to_ascii_lowercase();
    if t.contains("invoice") || t.contains("payment") || t.contains("subscription") {
        "finance"
    } else if t.contains("ticket") || t.contains("support") || t.contains("customer") {
        "customer"
    } else if t.contains("task") || t.contains("order") || t.contains("agent_run") {
        "operations"
    } else if t.contains("goal") || t.contains("policy") || t.contains("governance") {
        "strategy"
    } else {
        "general"
    }
}

fn infer_column_semantics(col: &str, data_type: &str) -> (String, bool, Vec<String>) {
    let c = col.to_ascii_lowercase();
    let mut tags = Vec::new();
    let mut pii = false;
    if ["password", "secret", "token", "credential", "api_key"]
        .iter()
        .any(|n| c.contains(n))
    {
        pii = true;
        tags.push("pii".into());
    }
    if c.ends_with("_id") || c == "id" {
        tags.push("identifier".into());
    }
    if c.ends_with("_at") || c.contains("date") || data_type.contains("timestamp") {
        tags.push("timestamp".into());
    }
    if ["amount", "price", "cost", "revenue", "mrr"]
        .iter()
        .any(|n| c.contains(n))
    {
        tags.push("metric".into());
    }
    let desc = if pii {
        "Likely sensitive — do not expose in samples.".into()
    } else if tags.contains(&"identifier".to_string()) {
        "Identifier / foreign key candidate.".into()
    } else if tags.contains(&"timestamp".to_string()) {
        "Temporal field for filtering and trends.".into()
    } else {
        String::new()
    };
    (desc, pii, tags)
}

async fn introspect_pool(
    pool: &PgPool,
    schemas: &[String],
    max_tables: usize,
) -> Result<Vec<TableBrief>, sqlx::Error> {
    let rows: Vec<ColumnRow> = sqlx::query_as(
        r#"WITH picked AS (
               SELECT table_schema, table_name
               FROM information_schema.tables
               WHERE table_type = 'BASE TABLE'
                 AND table_schema = ANY($1)
               ORDER BY table_schema, table_name
               LIMIT $2
           )
           SELECT c.table_schema, c.table_name, c.column_name, c.data_type,
                  c.is_nullable, c.ordinal_position
           FROM information_schema.columns c
           JOIN picked p ON p.table_schema = c.table_schema AND p.table_name = c.table_name
           ORDER BY c.table_schema, c.table_name, c.ordinal_position"#,
    )
    .bind(schemas)
    .bind(max_tables as i64)
    .fetch_all(pool)
    .await?;

    let mut tables: Vec<TableBrief> = Vec::new();
    for col in rows {
        let needs_new = tables
            .last()
            .map(|t| t.schema != col.table_schema || t.name != col.table_name)
            .unwrap_or(true);
        if needs_new {
            tables.push(TableBrief {
                schema: col.table_schema.clone(),
                name: col.table_name.clone(),
                columns: Vec::new(),
            });
        }
        if let Some(t) = tables.last_mut() {
            t.columns.push(ColBrief {
                name: col.column_name,
                data_type: col.data_type,
                nullable: col.is_nullable.eq_ignore_ascii_case("yes"),
                ordinal: col.ordinal_position,
            });
        }
    }
    Ok(tables)
}

fn fingerprint_tables(tables: &[TableBrief]) -> String {
    let mut lines: Vec<String> = tables
        .iter()
        .flat_map(|t| {
            t.columns
                .iter()
                .map(move |c| format!("{}.{}.{}:{}", t.schema, t.name, c.name, c.data_type))
        })
        .collect();
    lines.sort();
    let mut hasher = Sha256::new();
    hasher.update(lines.join("\n").as_bytes());
    format!("{:x}", hasher.finalize())
}

pub async fn ensure_company_os_source(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM schema_catalog_sources
           WHERE company_id = $1 AND kind = 'company_os' LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    sqlx::query_scalar(
        r#"INSERT INTO schema_catalog_sources (company_id, name, kind, description, connection_hint)
           VALUES ($1, 'company_os', 'company_os', 'Canonical Company OS operational graph (Postgres).', 'HSM_COMPANY_OS_DATABASE_URL')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
}

pub async fn sync_source(
    pool: &PgPool,
    company_id: Uuid,
    source_id: Uuid,
    target: &PgPool,
    schemas: &[String],
) -> Result<Value, sqlx::Error> {
    let tables = introspect_pool(target, schemas, DEFAULT_MAX_TABLES).await?;
    let fp = fingerprint_tables(&tables);
    let col_count: i32 = tables.iter().map(|t| t.columns.len() as i32).sum();

    for table in &tables {
        let business = infer_entity_name(&table.name);
        let role = infer_domain_role(&table.name);
        let desc = format!(
            "{} table in schema {} ({} columns). Domain: {}.",
            business,
            table.schema,
            table.columns.len(),
            role
        );
        let table_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO schema_catalog_tables
               (company_id, source_id, table_schema, table_name, business_name, description, domain_role, synced_at)
               VALUES ($1,$2,$3,$4,$5,$6,$7,now())
               ON CONFLICT (source_id, table_schema, table_name) DO UPDATE SET
                 business_name = EXCLUDED.business_name,
                 description = EXCLUDED.description,
                 domain_role = EXCLUDED.domain_role,
                 synced_at = now()
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(&table.schema)
        .bind(&table.name)
        .bind(&business)
        .bind(&desc)
        .bind(role)
        .fetch_one(pool)
        .await?;

        sqlx::query("DELETE FROM schema_catalog_columns WHERE table_id = $1")
            .bind(table_id)
            .execute(pool)
            .await?;

        for col in &table.columns {
            let (biz, pii, tags) = infer_column_semantics(&col.name, &col.data_type);
            sqlx::query(
                r#"INSERT INTO schema_catalog_columns
                   (table_id, column_name, data_type, is_nullable, ordinal_position, business_description, semantic_tags, is_likely_pii)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"#,
            )
            .bind(table_id)
            .bind(&col.name)
            .bind(&col.data_type)
            .bind(col.nullable)
            .bind(col.ordinal)
            .bind(&biz)
            .bind(SqlxJson(json!(tags)))
            .bind(pii)
            .execute(pool)
            .await?;
        }
    }

    let prev_fp: Option<String> = sqlx::query_scalar(
        r#"SELECT fingerprint FROM schema_catalog_snapshots
           WHERE source_id = $1 ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(source_id)
    .fetch_optional(pool)
    .await?;

    let change_summary = match prev_fp.as_deref() {
        None => "Initial catalog snapshot.".to_string(),
        Some(p) if p == &fp => "No structural change since last snapshot.".to_string(),
        Some(p) => format!("Schema fingerprint changed (was {p:.12}…)."),
    };

    if prev_fp.as_deref() != Some(fp.as_str()) {
        sqlx::query(
            r#"INSERT INTO schema_catalog_snapshots
               (company_id, source_id, fingerprint, table_count, column_count, change_summary)
               VALUES ($1,$2,$3,$4,$5,$6)"#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(&fp)
        .bind(tables.len() as i32)
        .bind(col_count)
        .bind(&change_summary)
        .execute(pool)
        .await?;
    }

    sqlx::query(
        "UPDATE schema_catalog_sources SET last_synced_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(source_id)
    .execute(pool)
    .await?;

    Ok(json!({
        "source_id": source_id,
        "tables_synced": tables.len(),
        "columns_synced": col_count,
        "fingerprint": fp,
        "change_summary": change_summary,
    }))
}

pub async fn ingest_migration_changelog(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<i32, sqlx::Error> {
    let home = std::env::var("HSMII_HOME")
        .or_else(|_| std::env::var("CARGO_MANIFEST_DIR"))
        .unwrap_or_else(|_| ".".into());
    let mig_dir = PathBuf::from(home).join("migrations");
    let mut count = 0i32;
    if !mig_dir.is_dir() {
        return Ok(0);
    }
    let mut files: Vec<_> = std::fs::read_dir(&mig_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "sql").unwrap_or(false))
        .collect();
    files.sort();
    for path in files {
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if fname.is_empty() {
            continue;
        }
        let version = fname.split("__").next().unwrap_or(&fname).to_string();
        let title = fname
            .split("__")
            .nth(1)
            .unwrap_or(&fname)
            .trim_end_matches(".sql")
            .replace('_', " ");
        let summary = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("--") && !l.starts_with("--!"))
                    .map(|l| l.trim_start_matches('-').trim().to_string())
            })
            .unwrap_or_else(|| title.clone());
        let n = sqlx::query(
            r#"INSERT INTO schema_migration_changelog
               (company_id, version, title, summary, migration_file)
               VALUES ($1,$2,$3,$4,$5)
               ON CONFLICT (company_id, version) DO UPDATE SET
                 title = EXCLUDED.title,
                 summary = EXCLUDED.summary,
                 migration_file = EXCLUDED.migration_file"#,
        )
        .bind(company_id)
        .bind(&version)
        .bind(&title)
        .bind(&summary)
        .bind(&fname)
        .execute(pool)
        .await?;
        if n.rows_affected() > 0 {
            count += 1;
        }
    }
    Ok(count)
}

pub fn validate_readonly_sql(sql: &str) -> Result<(), String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("SQL is empty".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains(';') {
        let parts: Vec<_> = lower.split(';').filter(|s| !s.trim().is_empty()).collect();
        if parts.len() > 1 {
            return Err("only one SQL statement allowed".into());
        }
    }
    let head: Vec<_> = lower.split_whitespace().collect();
    let first = head.first().map(|s| *s).unwrap_or("");
    if !matches!(first, "select" | "with" | "explain") {
        return Err("only SELECT, WITH … SELECT, or EXPLAIN are allowed".into());
    }
    for word in [
        "insert", "update", "delete", "drop", "alter", "create", "truncate", "grant", "revoke",
        "copy", "call", "execute",
    ] {
        if lower
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|tok| tok == word)
        {
            return Err(format!("forbidden keyword: {word}"));
        }
    }
    Ok(())
}

fn ensure_limit(sql: &str, limit: i64) -> String {
    let lower = sql.to_ascii_lowercase();
    if lower.contains(" limit ") {
        sql.to_string()
    } else {
        format!("{sql} LIMIT {limit}")
    }
}

#[derive(Debug, Deserialize)]
struct SyncBody {
    #[serde(default)]
    database_url: Option<String>,
    #[serde(default)]
    source_name: Option<String>,
    #[serde(default)]
    include_schemas: Option<Vec<String>>,
}

async fn sync_catalog(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<SyncBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let schemas = body
        .include_schemas
        .unwrap_or_else(|| vec!["public".to_string()]);

    let mut results = Vec::new();

    let os_source = ensure_company_os_source(pool, company_id)
        .await
        .map_err(db_err)?;
    let os_sync = sync_source(pool, company_id, os_source, pool, &schemas)
        .await
        .map_err(db_err)?;
    results.push(json!({ "source": "company_os", "sync": os_sync }));

    if let Some(url) = body
        .database_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let name = body
            .source_name
            .as_deref()
            .unwrap_or("external")
            .to_string();
        let ext_pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(url)
            .await
            .map_err(|_| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": "could not connect to external database" })),
                )
            })?;
        let source_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO schema_catalog_sources (company_id, name, kind, description, connection_hint)
               VALUES ($1, $2, 'external', 'Operator-provided Postgres (read-only agent queries).', 'ephemeral')
               ON CONFLICT (company_id, name) DO UPDATE SET updated_at = now()
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&name)
        .fetch_one(pool)
        .await
        .map_err(db_err)?;
        let ext_sync = sync_source(pool, company_id, source_id, &ext_pool, &schemas)
            .await
            .map_err(db_err)?;
        results.push(json!({ "source": name, "sync": ext_sync }));
    }

    let migrations = ingest_migration_changelog(pool, company_id)
        .await
        .map_err(db_err)?;

    Ok(Json(json!({
        "ok": true,
        "synced": results,
        "migration_entries": migrations,
    })))
}

async fn fetch_sources(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<
    Vec<(
        Uuid,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        i64,
    )>,
    sqlx::Error,
> {
    sqlx::query_as(
        r#"SELECT s.id, s.name, s.kind, s.last_synced_at,
                  (SELECT COUNT(*) FROM schema_catalog_tables t WHERE t.source_id = s.id) AS table_count
           FROM schema_catalog_sources s
           WHERE s.company_id = $1
           ORDER BY s.kind, s.name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
}

async fn list_sources(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let os_id = ensure_company_os_source(pool, company_id)
        .await
        .map_err(db_err)?;
    let mut rows = fetch_sources(pool, company_id).await.map_err(db_err)?;
    let table_count_total: i64 = rows.iter().map(|r| r.4).sum();
    if table_count_total == 0 {
        let _ = sync_source(pool, company_id, os_id, pool, &["public".to_string()])
            .await
            .map_err(db_err)?;
        let _ = ingest_migration_changelog(pool, company_id)
            .await
            .map_err(db_err)?;
        rows = fetch_sources(pool, company_id).await.map_err(db_err)?;
    }

    Ok(Json(json!({
        "sources": rows.iter().map(|(id, name, kind, synced, tc)| json!({
            "id": id, "name": name, "kind": kind,
            "last_synced_at": synced, "table_count": tc,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    q: String,
    #[serde(default)]
    limit: Option<i32>,
    #[serde(default)]
    source_id: Option<Uuid>,
}

async fn search_catalog(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let _ = ensure_company_os_source(pool, company_id)
        .await
        .map_err(db_err)?;

    let term = format!("%{}%", q.q.trim());
    let lim = q.limit.unwrap_or(25).clamp(1, 100);

    let mut sql = String::from(
        r#"SELECT t.id, t.table_schema, t.table_name, t.business_name, t.description, t.domain_role,
                  s.name AS source_name,
                  (SELECT COUNT(*) FROM schema_catalog_columns c WHERE c.table_id = t.id) AS column_count
           FROM schema_catalog_tables t
           JOIN schema_catalog_sources s ON s.id = t.source_id
           WHERE t.company_id = $1
             AND (t.table_name ILIKE $2 OR t.business_name ILIKE $2 OR t.description ILIKE $2
                  OR EXISTS (
                    SELECT 1 FROM schema_catalog_columns c
                    WHERE c.table_id = t.id AND c.column_name ILIKE $2
                  ))"#,
    );
    if q.source_id.is_some() {
        sql.push_str(" AND t.source_id = $4");
    }
    sql.push_str(" ORDER BY t.table_schema, t.table_name LIMIT $3");

    let rows = if let Some(sid) = q.source_id {
        sqlx::query(&sql)
            .bind(company_id)
            .bind(&term)
            .bind(lim)
            .bind(sid)
            .fetch_all(pool)
            .await
    } else {
        sqlx::query(&sql)
            .bind(company_id)
            .bind(&term)
            .bind(lim)
            .fetch_all(pool)
            .await
    }
    .map_err(db_err)?;

    let hits: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "table_id": r.get::<Uuid, _>("id"),
                "qualified_name": format!("{}.{}", r.get::<String, _>("table_schema"), r.get::<String, _>("table_name")),
                "business_name": r.get::<String, _>("business_name"),
                "description": r.get::<String, _>("description"),
                "domain_role": r.get::<String, _>("domain_role"),
                "source": r.get::<String, _>("source_name"),
                "column_count": r.get::<i64, _>("column_count"),
            })
        })
        .collect();

    Ok(Json(
        json!({ "query": q.q, "hits": hits, "count": hits.len() }),
    ))
}

#[derive(Debug, Deserialize)]
struct DescribeQuery {
    table_schema: String,
    table_name: String,
    #[serde(default)]
    source_id: Option<Uuid>,
}

async fn describe_table(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<DescribeQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let row: Option<(Uuid, String, String, String, String, String)> =
        if let Some(sid) = q.source_id {
            sqlx::query_as(
                r#"SELECT t.id, t.business_name, t.description, t.domain_role, s.name, s.kind
               FROM schema_catalog_tables t
               JOIN schema_catalog_sources s ON s.id = t.source_id
               WHERE t.company_id = $1 AND t.source_id = $2
                 AND t.table_schema = $3 AND t.table_name = $4"#,
            )
            .bind(company_id)
            .bind(sid)
            .bind(&q.table_schema)
            .bind(&q.table_name)
            .fetch_optional(pool)
            .await
        } else {
            sqlx::query_as(
                r#"SELECT t.id, t.business_name, t.description, t.domain_role, s.name, s.kind
               FROM schema_catalog_tables t
               JOIN schema_catalog_sources s ON s.id = t.source_id
               WHERE t.company_id = $1 AND t.table_schema = $2 AND t.table_name = $3
               ORDER BY CASE WHEN s.kind = 'company_os' THEN 0 ELSE 1 END
               LIMIT 1"#,
            )
            .bind(company_id)
            .bind(&q.table_schema)
            .bind(&q.table_name)
            .fetch_optional(pool)
            .await
        }
        .map_err(db_err)?;

    let Some((table_id, business_name, description, domain_role, source_name, source_kind)) = row
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "table not in catalog; POST …/schema-catalog/sources to sync" })),
        ));
    };

    let cols: Vec<(String, String, bool, i32, String, Value, bool)> = sqlx::query_as(
        r#"SELECT column_name, data_type, is_nullable, ordinal_position,
                  business_description, semantic_tags, is_likely_pii
           FROM schema_catalog_columns WHERE table_id = $1 ORDER BY ordinal_position"#,
    )
    .bind(table_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    Ok(Json(json!({
        "qualified_name": format!("{}.{}", q.table_schema, q.table_name),
        "business_name": business_name,
        "description": description,
        "domain_role": domain_role,
        "source": source_name,
        "source_kind": source_kind,
        "columns": cols.iter().map(|(n, dt, nullable, ord, biz, tags, pii)| json!({
            "name": n,
            "data_type": dt,
            "nullable": nullable,
            "ordinal_position": ord,
            "business_description": biz,
            "semantic_tags": tags,
            "is_likely_pii": pii,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
struct QueryBody {
    sql: String,
    #[serde(default)]
    source_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn safe_sql_query(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<QueryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    validate_readonly_sql(&body.sql)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;

    let limit = body
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);
    let sql = ensure_limit(body.sql.trim(), limit);

    let (target_pool, source_label) = if let Some(sid) = body.source_id {
        let kind: String = sqlx::query_scalar(
            "SELECT kind FROM schema_catalog_sources WHERE id = $1 AND company_id = $2",
        )
        .bind(sid)
        .bind(company_id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "source_id not found" })),
            )
        })?;
        if kind != "company_os" {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "external source SQL requires re-sync with database_url; only company_os queries supported inline"
                })),
            ));
        }
        (pool.clone(), "company_os".to_string())
    } else {
        (pool.clone(), "company_os".to_string())
    };

    let rows = tokio::time::timeout(
        std::time::Duration::from_secs(QUERY_TIMEOUT_SECS),
        sqlx::query(&sql).fetch_all(&target_pool),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({ "error": "query timeout" })),
        )
    })?
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let mut out_rows = Vec::new();
    for row in rows.iter().take(limit as usize) {
        let cols = row.columns();
        let mut obj = serde_json::Map::new();
        for (i, col) in cols.iter().enumerate() {
            let name = col.name();
            let val: Option<String> = row.try_get::<String, _>(i).ok();
            obj.insert(
                name.to_string(),
                val.map(Value::String).unwrap_or(Value::Null),
            );
        }
        out_rows.push(Value::Object(obj));
    }

    Ok(Json(json!({
        "source": source_label,
        "row_count": out_rows.len(),
        "limit": limit,
        "rows": out_rows,
        "safeguards": {
            "read_only": true,
            "max_rows": limit,
            "timeout_secs": QUERY_TIMEOUT_SECS,
        }
    })))
}

#[derive(Debug, Deserialize)]
struct EvolutionQuery {
    #[serde(default)]
    source_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i32>,
}

async fn schema_evolution(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<EvolutionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let _ = ingest_migration_changelog(pool, company_id)
        .await
        .map_err(db_err)?;

    let mig_lim = q.limit.unwrap_or(30).clamp(1, 100);
    let migrations: Vec<(String, String, String, String)> = sqlx::query_as(
        r#"SELECT version, title, summary, migration_file
           FROM schema_migration_changelog
           WHERE company_id = $1
           ORDER BY version DESC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(mig_lim)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let snap_sql = if q.source_id.is_some() {
        r#"SELECT fingerprint, table_count, column_count, change_summary, created_at
           FROM schema_catalog_snapshots
           WHERE company_id = $1 AND source_id = $2
           ORDER BY created_at DESC LIMIT 20"#
    } else {
        r#"SELECT fingerprint, table_count, column_count, change_summary, created_at
           FROM schema_catalog_snapshots
           WHERE company_id = $1
           ORDER BY created_at DESC LIMIT 20"#
    };

    let snapshots = if let Some(sid) = q.source_id {
        sqlx::query(snap_sql)
            .bind(company_id)
            .bind(sid)
            .fetch_all(pool)
            .await
    } else {
        sqlx::query(snap_sql).bind(company_id).fetch_all(pool).await
    }
    .map_err(db_err)?;

    let snaps: Vec<Value> = snapshots
        .iter()
        .map(|r| {
            json!({
                "fingerprint": r.get::<String, _>("fingerprint"),
                "table_count": r.get::<i32, _>("table_count"),
                "column_count": r.get::<i32, _>("column_count"),
                "change_summary": r.get::<String, _>("change_summary"),
                "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            })
        })
        .collect();

    Ok(Json(json!({
        "migration_changelog": migrations.iter().map(|(v, t, s, f)| json!({
            "version": v, "title": t, "summary": s, "file": f,
        })).collect::<Vec<_>>(),
        "catalog_snapshots": snaps,
        "guidance": "Use migration_changelog for product/schema contract evolution; catalog_snapshots for observed DB drift.",
    })))
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_write_sql() {
        assert!(validate_readonly_sql("SELECT 1").is_ok());
        assert!(validate_readonly_sql("WITH x AS (SELECT 1) SELECT * FROM x").is_ok());
        assert!(validate_readonly_sql("DELETE FROM tasks").is_err());
        assert!(validate_readonly_sql("SELECT 1; DROP TABLE tasks").is_err());
    }
}
