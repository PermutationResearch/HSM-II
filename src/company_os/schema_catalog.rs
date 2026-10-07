//! Schema catalog for agents: tables/columns/types, semantic metadata, search, safe SQL, evolution.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{
    postgres::{PgColumn, PgPoolOptions, PgRow},
    Column, PgPool, Postgres, Row, Transaction, TypeInfo,
};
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

/// Transaction-bound core of `ensure_company_os_source`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `ensure_company_os_source` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn ensure_company_os_source_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM schema_catalog_sources
           WHERE company_id = $1 AND kind = 'company_os' LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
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
    .fetch_one(&mut **tx)
    .await
}

pub async fn ensure_company_os_source(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let source_id = ensure_company_os_source_tx(&mut tx, company_id).await?;
    tx.commit().await?;
    Ok(source_id)
}

/// Transaction-bound persistence half of `sync_source`. Introspection is deliberately excluded:
/// it reads an operator-supplied database over the network, and running it inside the caller's
/// transaction would hold the company authority lock for as long as that remote database takes
/// to answer.
async fn persist_source_tables_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: Uuid,
    tables: &[TableBrief],
) -> Result<Value, sqlx::Error> {
    let fp = fingerprint_tables(tables);
    let col_count: i32 = tables.iter().map(|t| t.columns.len() as i32).sum();

    for table in tables {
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
        .fetch_one(&mut **tx)
        .await?;

        sqlx::query("DELETE FROM schema_catalog_columns WHERE table_id = $1")
            .bind(table_id)
            .execute(&mut **tx)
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
            .execute(&mut **tx)
            .await?;
        }
    }

    let prev_fp: Option<String> = sqlx::query_scalar(
        r#"SELECT fingerprint FROM schema_catalog_snapshots
           WHERE source_id = $1 ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(source_id)
    .fetch_optional(&mut **tx)
    .await?;

    let change_summary = match prev_fp.as_deref() {
        None => "Initial catalog snapshot.".to_string(),
        Some(p) if p == fp => "No structural change since last snapshot.".to_string(),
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
        .execute(&mut **tx)
        .await?;
    }

    sqlx::query(
        "UPDATE schema_catalog_sources SET last_synced_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(source_id)
    .execute(&mut **tx)
    .await?;

    Ok(json!({
        "source_id": source_id,
        "tables_synced": tables.len(),
        "columns_synced": col_count,
        "fingerprint": fp,
        "change_summary": change_summary,
    }))
}

/// Pool wrapper preserving the pre-split contract: introspect outside a transaction, then persist
/// the whole snapshot atomically.
pub async fn sync_source(
    pool: &PgPool,
    company_id: Uuid,
    source_id: Uuid,
    target: &PgPool,
    schemas: &[String],
) -> Result<Value, sqlx::Error> {
    let tables = introspect_pool(target, schemas, DEFAULT_MAX_TABLES).await?;
    let mut tx = pool.begin().await?;
    let summary = persist_source_tables_tx(&mut tx, company_id, source_id, &tables).await?;
    tx.commit().await?;
    Ok(summary)
}

/// Transaction-bound core of `ingest_migration_changelog`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `ingest_migration_changelog` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn ingest_migration_changelog_tx(
    tx: &mut Transaction<'_, Postgres>,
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
        .execute(&mut **tx)
        .await?;
        if n.rows_affected() > 0 {
            count += 1;
        }
    }
    Ok(count)
}

pub async fn ingest_migration_changelog(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<i32, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let inserted = ingest_migration_changelog_tx(&mut tx, company_id).await?;
    tx.commit().await?;
    Ok(inserted)
}

pub fn validate_readonly_sql(sql: &str) -> Result<(), String> {
    super::sql_read_policy::parse_postgres_read_query(sql).map(|_| ())
}

pub(crate) fn validate_select_only_sql(sql: &str) -> Result<(), String> {
    super::sql_read_policy::validate_postgres_select_query(sql)
}

fn bounded_query_sql(sql: &str, limit: i64) -> Result<String, String> {
    super::sql_read_policy::plan_postgres_read_query(sql, limit).map(|plan| plan.execution_sql)
}

async fn set_local_query_timeout(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> Result<(), sqlx::Error> {
    let timeout = format!("{}ms", QUERY_TIMEOUT_SECS.saturating_mul(1_000));
    sqlx::query_scalar::<_, String>("SELECT pg_catalog.set_config('statement_timeout', $1, true)")
        .bind(timeout)
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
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

/// Catalog sync runs in two phases. Every read of a remote, operator-supplied database happens
/// first, outside any transaction; only then does the route open the transaction that takes the
/// company authority lock, revalidates its admission, and applies every catalog write atomically.
/// Introspecting inside that transaction would let a slow or hostile operator database hold the
/// company's mutation lock for the duration of its own response.
async fn sync_catalog(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SyncBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;

    let schemas = body
        .include_schemas
        .unwrap_or_else(|| vec!["public".to_string()]);

    let os_tables = introspect_pool(pool, &schemas, DEFAULT_MAX_TABLES)
        .await
        .map_err(db_err)?;
    let external = match body
        .database_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(url) => {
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
            let tables = introspect_pool(&ext_pool, &schemas, DEFAULT_MAX_TABLES)
                .await
                .map_err(db_err)?;
            Some((name, tables))
        }
    };

    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;

    let mut results = Vec::new();
    let os_source = ensure_company_os_source_tx(&mut tx, company_id)
        .await
        .map_err(db_err)?;
    let os_sync = persist_source_tables_tx(&mut tx, company_id, os_source, &os_tables)
        .await
        .map_err(db_err)?;
    results.push(json!({ "source": "company_os", "sync": os_sync }));

    if let Some((name, tables)) = external {
        let source_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO schema_catalog_sources (company_id, name, kind, description, connection_hint)
               VALUES ($1, $2, 'external', 'Operator-provided Postgres (read-only agent queries).', 'ephemeral')
               ON CONFLICT (company_id, name) DO UPDATE SET updated_at = now()
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&name)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        let ext_sync = persist_source_tables_tx(&mut tx, company_id, source_id, &tables)
            .await
            .map_err(db_err)?;
        results.push(json!({ "source": name, "sync": ext_sync }));
    }

    let migrations = ingest_migration_changelog_tx(&mut tx, company_id)
        .await
        .map_err(db_err)?;

    // Catalog sync mutates the durable schema projection and its migration changelog. Keep the
    // authenticated receipt in this same transaction so a failed commit cannot leave either a
    // catalog snapshot or an apparent success audit trail behind.
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "schema_catalog_synced",
        "schema_catalog_source",
        &os_source.to_string(),
        json!({
            "sources": results,
            "migration_entries": migrations,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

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
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<QueryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if company_os_core::deployment_profile::CompanyOsDeploymentProfile::from_environment()
        .map_err(|error| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": error.to_string() })),
            )
        })?
        .requires_approved_analytics_queries()
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "raw SQL is disabled; use an exact approved analytics query version",
                "required_endpoint": "governed-analytics/query",
            })),
        ));
    }
    let Some(ref read_only_pool) = st.company_db_read_only else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;

    validate_readonly_sql(&body.sql)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;

    let limit = body
        .limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);
    // Always impose an outer bound. Looking for a lexical `LIMIT` is unsafe because an inner CTE,
    // subquery, comment, or string can contain that text while the outer query remains unbounded.
    // Fetch one extra row so truncation can be detected without ever buffering an unbounded result.
    let sql = bounded_query_sql(body.sql.trim(), limit)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;

    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(read_only_pool, company_id)
            .await
            .map_err(db_err)?;
    set_local_query_timeout(&mut tx).await.map_err(db_err)?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let source_label = if let Some(sid) = body.source_id {
        let kind: String = sqlx::query_scalar(
            "SELECT kind FROM schema_catalog_sources WHERE id = $1 AND company_id = $2",
        )
        .bind(sid)
        .bind(company_id)
        .fetch_optional(&mut *tx)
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
        "company_os".to_string()
    } else {
        "company_os".to_string()
    };

    let fetch_limit = limit.saturating_add(1) as usize;
    let rows = tokio::time::timeout(std::time::Duration::from_secs(QUERY_TIMEOUT_SECS), async {
        let mut stream = sqlx::query(&sql).fetch(&mut *tx);
        let mut rows = Vec::with_capacity(fetch_limit);
        while rows.len() < fetch_limit {
            let Some(row) = stream.try_next().await? else {
                break;
            };
            rows.push(row);
        }
        Ok::<_, sqlx::Error>(rows)
    })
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
            obj.insert(name.to_string(), pg_column_value_to_json(row, i, col));
        }
        out_rows.push(Value::Object(obj));
    }

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "source": source_label,
        "row_count": out_rows.len(),
        "limit": limit,
        "truncated": rows.len() > limit as usize,
        "rows": out_rows,
        "safeguards": {
            "read_only": "database_enforced_transaction",
            "database_lane": "company_db_read_only",
            "max_rows": limit,
            "timeout_secs": QUERY_TIMEOUT_SECS,
        }
    })))
}

/// Decode one `safe_sql_query` result cell into JSON by its actual Postgres type instead of
/// assuming everything is text. `row.try_get::<String, _>` only succeeds for text-typed columns;
/// for any other type it returns a type-mismatch error, which previously was swallowed by `.ok()`
/// and reported as `null` — indistinguishable from a genuine SQL NULL. Every branch here still
/// collapses a real SQL NULL (`Ok(None)`) and a decode error (`Err`, e.g. an exotic type this
/// dispatch doesn't cover) to `Value::Null`, matching the file's existing best-effort style.
fn pg_column_value_to_json(row: &PgRow, i: usize, col: &PgColumn) -> Value {
    let type_name = col.type_info().name();
    if let Some(elem_name) = type_name.strip_suffix("[]") {
        return pg_array_column_value_to_json(row, i, elem_name);
    }
    match type_name {
        "BOOL" => row
            .try_get::<Option<bool>, _>(i)
            .ok()
            .flatten()
            .map(Value::Bool),
        "INT2" => row
            .try_get::<Option<i16>, _>(i)
            .ok()
            .flatten()
            .map(Value::from),
        "INT4" => row
            .try_get::<Option<i32>, _>(i)
            .ok()
            .flatten()
            .map(Value::from),
        "INT8" => row
            .try_get::<Option<i64>, _>(i)
            .ok()
            .flatten()
            .map(Value::from),
        "FLOAT4" => row
            .try_get::<Option<f32>, _>(i)
            .ok()
            .flatten()
            .map(Value::from),
        "FLOAT8" => row
            .try_get::<Option<f64>, _>(i)
            .ok()
            .flatten()
            .map(Value::from),
        // Kept as a JSON string (not a float) so money/precision amounts survive round-trip
        // exactly, matching how this crate already serializes BigDecimal elsewhere.
        "NUMERIC" => row
            .try_get::<Option<sqlx::types::BigDecimal>, _>(i)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_string())),
        "UUID" => row
            .try_get::<Option<Uuid>, _>(i)
            .ok()
            .flatten()
            .map(|u| Value::String(u.to_string())),
        "TIMESTAMPTZ" => row
            .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>(i)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_rfc3339())),
        "TIMESTAMP" => row
            .try_get::<Option<chrono::NaiveDateTime>, _>(i)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_string())),
        "DATE" => row
            .try_get::<Option<chrono::NaiveDate>, _>(i)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_string())),
        "TIME" => row
            .try_get::<Option<chrono::NaiveTime>, _>(i)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_string())),
        "JSON" | "JSONB" => row.try_get::<Option<Value>, _>(i).ok().flatten(),
        // TEXT/VARCHAR/BPCHAR/etc, and any type this dispatch doesn't special-case.
        _ => row
            .try_get::<Option<String>, _>(i)
            .ok()
            .flatten()
            .map(Value::String),
    }
    .unwrap_or(Value::Null)
}

/// Array counterpart of `pg_column_value_to_json`: `elem_name` is the element type name with the
/// sqlx-reported `[]` suffix already stripped (e.g. "INT4" for an `INT4[]` column).
fn pg_array_column_value_to_json(row: &PgRow, i: usize, elem_name: &str) -> Value {
    match elem_name {
        "BOOL" => row
            .try_get::<Option<Vec<bool>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::Bool).collect())),
        "INT2" => row
            .try_get::<Option<Vec<i16>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::from).collect())),
        "INT4" => row
            .try_get::<Option<Vec<i32>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::from).collect())),
        "INT8" => row
            .try_get::<Option<Vec<i64>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::from).collect())),
        "FLOAT4" => row
            .try_get::<Option<Vec<f32>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::from).collect())),
        "FLOAT8" => row
            .try_get::<Option<Vec<f64>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::from).collect())),
        "NUMERIC" => row
            .try_get::<Option<Vec<sqlx::types::BigDecimal>>, _>(i)
            .ok()
            .flatten()
            .map(|v| {
                Value::Array(
                    v.into_iter()
                        .map(|d| Value::String(d.to_string()))
                        .collect(),
                )
            }),
        "UUID" => row
            .try_get::<Option<Vec<Uuid>>, _>(i)
            .ok()
            .flatten()
            .map(|v| {
                Value::Array(
                    v.into_iter()
                        .map(|u| Value::String(u.to_string()))
                        .collect(),
                )
            }),
        "TIMESTAMPTZ" => row
            .try_get::<Option<Vec<chrono::DateTime<chrono::Utc>>>, _>(i)
            .ok()
            .flatten()
            .map(|v| {
                Value::Array(
                    v.into_iter()
                        .map(|d| Value::String(d.to_rfc3339()))
                        .collect(),
                )
            }),
        // TEXT[]/VARCHAR[]/etc, and any element type this dispatch doesn't special-case.
        _ => row
            .try_get::<Option<Vec<String>>, _>(i)
            .ok()
            .flatten()
            .map(|v| Value::Array(v.into_iter().map(Value::String).collect())),
    }
    .unwrap_or(Value::Null)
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
mod sync_catalog_admission_tests {
    use super::*;
    use axum::extract::{Extension, Path, State};

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn mutation_auth(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (
        HeaderMap,
        Extension<super::super::http_api::VerifiedMutationAdmission>,
    ) {
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .expect("bootstrap catalog owner");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .expect("bootstrap token")
                .parse()
                .expect("principal header"),
        );
        (
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".to_string(),
                platform_authority: false,
            }),
        )
    }

    fn state(pool: &PgPool) -> ConsoleState {
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-schema-catalog-admission-test"),
            Some(pool.clone()),
        )
    }

    fn probe_body() -> SyncBody {
        SyncBody {
            database_url: None,
            source_name: None,
            include_schemas: Some(vec!["catalog_probe".to_string()]),
        }
    }

    async fn seed_probe_schema(pool: &PgPool) {
        sqlx::query("CREATE SCHEMA catalog_probe")
            .execute(pool)
            .await
            .expect("probe schema");
        sqlx::query(
            "CREATE TABLE catalog_probe.invoices (id uuid PRIMARY KEY, amount numeric, customer_email text)",
        )
        .execute(pool)
        .await
        .expect("probe table");
    }

    async fn catalog_table_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM schema_catalog_tables WHERE company_id = $1 AND table_schema = 'catalog_probe'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("count catalog tables")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn sync_persists_catalog_under_admitted_authority(pool: PgPool) {
        seed_probe_schema(&pool).await;
        let company_id = seed_company(&pool, "catalog-admitted").await;
        let (headers, admission) = mutation_auth(&pool, company_id).await;

        let Json(response) = sync_catalog(
            State(state(&pool)),
            Path(company_id),
            headers,
            admission,
            Json(probe_body()),
        )
        .await
        .expect("admitted sync accepted");

        assert_eq!(response["ok"], json!(true));
        assert_eq!(
            response["synced"][0]["sync"]["tables_synced"],
            json!(1),
            "probe schema should contribute exactly one catalog table: {response}"
        );
        assert_eq!(catalog_table_count(&pool, company_id).await, 1);
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id = $1 AND action = 'schema_catalog_synced'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count catalog sync receipts");
        assert_eq!(
            receipt_count, 1,
            "catalog sync must commit one authenticated receipt"
        );
        let columns: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM schema_catalog_columns c
               JOIN schema_catalog_tables t ON t.id = c.table_id
               WHERE t.company_id = $1 AND t.table_schema = 'catalog_probe'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count catalog columns");
        assert_eq!(columns, 3, "every probe column should be persisted");
    }

    /// The route settles its own authority now that the central guard no longer holds a
    /// connection across it, so a token admitted for one company must not sync another's catalog.
    #[sqlx::test(migrations = "./migrations")]
    async fn sync_rejects_admission_bound_to_another_company(pool: PgPool) {
        seed_probe_schema(&pool).await;
        let target = seed_company(&pool, "catalog-target").await;
        let intruder = seed_company(&pool, "catalog-intruder").await;
        let (headers, admission) = mutation_auth(&pool, intruder).await;

        let (status, Json(error)) = sync_catalog(
            State(state(&pool)),
            Path(target),
            headers,
            admission,
            Json(probe_body()),
        )
        .await
        .expect_err("cross-company sync must be refused");

        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            error["error"],
            json!("mutation target belongs to a different company")
        );
        assert_eq!(
            catalog_table_count(&pool, target).await,
            0,
            "a refused sync must not persist catalog rows for the target company"
        );
        assert_eq!(catalog_table_count(&pool, intruder).await, 0);
    }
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

    #[test]
    fn cte_inner_limit_cannot_bypass_outer_row_bound() {
        let sql = bounded_query_sql(
            "WITH sample AS (SELECT * FROM generate_series(1, 1000) LIMIT 1) \
             SELECT * FROM generate_series(1, 1000)",
            10,
        )
        .expect("bounded SQL");

        assert!(sql.contains("sample AS (SELECT * FROM generate_series(1, 1000) LIMIT 1)"));
        assert!(sql.ends_with(") AS __hsm_bounded_query LIMIT 11"));
    }

    #[test]
    fn limit_text_in_comments_and_strings_cannot_bypass_outer_row_bound() {
        for query in [
            "SELECT ' limit 999999 ' FROM generate_series(1, 1000)",
            "SELECT * FROM generate_series(1, 1000) /* limit 999999 */",
            "SELECT * FROM generate_series(1, 1000) -- limit 999999",
        ] {
            let sql = bounded_query_sql(query, 7).expect("bounded SQL");
            assert!(
                sql.ends_with(") AS __hsm_bounded_query LIMIT 8"),
                "missing outer bound: {sql}"
            );
        }
    }

    #[test]
    fn terminal_semicolon_is_removed_without_splitting_quoted_semicolons() {
        let sql = bounded_query_sql("SELECT ';' AS value; -- one statement", 3)
            .expect("semicolon query remains one statement");
        assert!(sql.contains("SELECT ';' AS value"));
        assert!(sql.ends_with(") AS __hsm_bounded_query LIMIT 4"));
        assert!(validate_readonly_sql("SELECT ';' AS value;").is_ok());
        assert!(bounded_query_sql("SELECT 1; SELECT 2", 3).is_err());
    }

    #[test]
    fn existing_outer_limit_is_preserved_and_still_capped() {
        let sql = bounded_query_sql("SELECT * FROM generate_series(1, 1000) LIMIT 5", 10)
            .expect("bounded SQL");
        assert!(sql.contains("generate_series(1, 1000) LIMIT 5"));
        assert!(sql.ends_with(") AS __hsm_bounded_query LIMIT 11"));
    }
}

#[cfg(test)]
mod safe_sql_read_only_tests {
    use super::*;
    use axum::extract::{Extension, Path, State};

    async fn seed_company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('analytics-read-only', 'Analytics read only') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn mutation_auth(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (
        HeaderMap,
        Extension<super::super::http_api::VerifiedMutationAdmission>,
    ) {
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .expect("bootstrap analytics owner");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .expect("bootstrap token")
                .parse()
                .expect("principal header"),
        );
        (
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".to_string(),
                platform_authority: false,
            }),
        )
    }

    #[sqlx::test]
    async fn executor_sets_database_statement_timeout(pool: PgPool) {
        let mut tx = pool.begin().await.expect("begin transaction");
        set_local_query_timeout(&mut tx)
            .await
            .expect("set local statement timeout");

        let timeout: String = sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(&mut *tx)
            .await
            .expect("read statement timeout");
        assert_eq!(timeout, format!("{}s", QUERY_TIMEOUT_SECS));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn select_cannot_invoke_a_function_with_database_side_effects(pool: PgPool) {
        sqlx::query("CREATE TABLE analytics_side_effect_probe (value integer NOT NULL)")
            .execute(&pool)
            .await
            .expect("create side-effect probe");
        sqlx::query(
            r#"CREATE FUNCTION analytics_mutating_probe() RETURNS integer
               LANGUAGE plpgsql AS $$
               BEGIN
                   INSERT INTO analytics_side_effect_probe(value) VALUES (1);
                   RETURN 1;
               END
               $$"#,
        )
        .execute(&pool)
        .await
        .expect("create mutating function");

        let company_id = seed_company(&pool).await;
        let (headers, admission) = mutation_auth(&pool, company_id).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-schema-catalog-read-only-test"),
            Some(pool.clone()),
        );

        let result = safe_sql_query(
            State(state),
            Path(company_id),
            headers,
            admission,
            Json(QueryBody {
                sql: "SELECT analytics_mutating_probe()".to_string(),
                source_id: None,
                limit: None,
            }),
        )
        .await;

        assert!(
            result.is_err(),
            "a SELECT that performs writes through a function must be refused"
        );
        let side_effects: i64 =
            sqlx::query_scalar("SELECT count(*) FROM analytics_side_effect_probe")
                .fetch_one(&pool)
                .await
                .expect("count side effects");
        assert_eq!(side_effects, 0, "refused SQL must leave no side effects");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn safe_sql_query_decodes_non_text_columns_by_type(pool: PgPool) {
        sqlx::query(
            r#"CREATE TABLE analytics_typed_probe (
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
            r#"INSERT INTO analytics_typed_probe (id, quantity, amount, is_active, created_at, tags, meta)
               VALUES ($1, 7, 12.50, true, '2026-01-02T03:04:05Z', ARRAY['a','b'], '{"k": "v"}'::jsonb)"#,
        )
        .bind(row_id)
        .execute(&pool)
        .await
        .expect("insert typed probe row");

        let company_id = seed_company(&pool).await;
        let (headers, admission) = mutation_auth(&pool, company_id).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-schema-catalog-typed-decode-test"),
            Some(pool.clone()),
        );

        let response = safe_sql_query(
            State(state),
            Path(company_id),
            headers,
            admission,
            Json(QueryBody {
                sql: "SELECT id, quantity, amount, is_active, created_at, tags, meta \
                      FROM analytics_typed_probe"
                    .to_string(),
                source_id: None,
                limit: None,
            }),
        )
        .await
        .expect("safe_sql_query should succeed")
        .0;

        // Before the fix, every field below except a genuinely-text column would come back as
        // JSON null because row.try_get::<String, _> fails to decode non-text Postgres types.
        let row = &response["rows"][0];
        assert_eq!(row["id"], serde_json::json!(row_id.to_string()));
        assert_eq!(row["quantity"], serde_json::json!(7));
        assert_eq!(row["amount"], serde_json::json!("12.50"));
        assert_eq!(row["is_active"], serde_json::json!(true));
        assert_eq!(
            row["created_at"],
            serde_json::json!("2026-01-02T03:04:05+00:00")
        );
        assert_eq!(row["tags"], serde_json::json!(["a", "b"]));
        assert_eq!(row["meta"], serde_json::json!({"k": "v"}));
    }
}
