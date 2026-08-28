//! Company-scoped queryable knowledge pool.
//!
//! Backed by `company_knowledge_entries` in PostgreSQL. At query time, entries
//! are loaded and assembled into a [`HybridMemory`] for multi-strategy recall
//! (keyword + graph + temporal; semantic when embeddings are present). The
//! result is a Markdown context block that replaces the old flat
//! `companies.context_markdown` blob.
//!
//! # Example
//! ```ignore
//! // Write a fact
//! let id = insert_entry(&pool, company_id, &NewKnowledgeEntry {
//!     content: "Main repo: github.com/acme/api".into(),
//!     network: MemoryNetwork::WorldFact,
//!     tags: vec!["onboarding".into()],
//!     ..Default::default()
//! }).await?;
//!
//! // Query at task-context-build time
//! let block = query_knowledge_pool(&pool, company_id, "where is the API repo?", None, 6).await?;
//! ```

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::memory::{derive_hierarchy, HybridMemory, MemoryNetwork};

// ── DB row ────────────────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct KnowledgeEntryRow {
    id: Uuid,
    content: String,
    abstract_l0: Option<String>,
    overview_l1: Option<String>,
    network: String,
    entities: sqlx::types::Json<Vec<String>>,
    tags: sqlx::types::Json<Vec<String>>,
    importance: f64,
    embedding: Option<sqlx::types::Json<Vec<f32>>>,
    tick: i64,
}

// ── Public types ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewKnowledgeEntry {
    pub content: String,
    #[serde(default = "default_network")]
    pub network: String,
    #[serde(default)]
    pub entities: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub importance: Option<f64>,
    #[serde(skip)]
    pub embedding: Option<Vec<f32>>,
    #[serde(default)]
    pub tick: u64,
}

fn default_network() -> String {
    "WorldFact".into()
}

impl Default for NewKnowledgeEntry {
    fn default() -> Self {
        Self {
            content: String::new(),
            network: default_network(),
            entities: vec![],
            tags: vec![],
            importance: None,
            embedding: None,
            tick: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct KnowledgeEntryPublic {
    pub id: Uuid,
    pub company_id: Uuid,
    pub content: String,
    pub abstract_l0: Option<String>,
    pub network: String,
    pub entities: sqlx::types::Json<Vec<String>>,
    pub tags: sqlx::types::Json<Vec<String>>,
    pub importance: f64,
    pub created_at: String,
}

// ── CRUD ──────────────────────────────────────────────────────────────────────

/// Insert one entry into the company knowledge pool, then bump `knowledge_pool_version`.
pub async fn insert_entry(
    pool: &PgPool,
    company_id: Uuid,
    entry: &NewKnowledgeEntry,
) -> Result<Uuid> {
    let content = entry.content.trim();
    if content.is_empty() {
        anyhow::bail!("content must not be empty");
    }
    if !["WorldFact", "Experience", "EntitySummary", "Belief"].contains(&entry.network.as_str()) {
        anyhow::bail!(
            "network must be one of WorldFact, Experience, EntitySummary, Belief; got '{}'",
            entry.network
        );
    }

    let (l0, l1) = derive_hierarchy(content);
    let importance = entry.importance.unwrap_or_else(|| match entry.network.as_str() {
        "WorldFact" => 0.6,
        "Experience" => 0.7,
        "EntitySummary" => 0.5,
        "Belief" => 0.8,
        _ => 0.6,
    });
    let entities = serde_json::to_value(&entry.entities).unwrap_or(Value::Array(vec![]));
    let tags = serde_json::to_value(&entry.tags).unwrap_or(Value::Array(vec![]));
    let embedding_json: Option<Value> = entry
        .embedding
        .as_ref()
        .and_then(|v| serde_json::to_value(v).ok());

    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_knowledge_entries
               (company_id, content, abstract_l0, overview_l1, network, entities, tags,
                importance, embedding, tick)
           VALUES ($1,$2,$3,$4,$5,$6::jsonb,$7::jsonb,$8,$9::jsonb,$10)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(content)
    .bind(&l0)
    .bind(&l1)
    .bind(&entry.network)
    .bind(&entities)
    .bind(&tags)
    .bind(importance)
    .bind(embedding_json)
    .bind(entry.tick as i64)
    .fetch_one(pool)
    .await
    .context("insert company_knowledge_entries")?;

    // Bump cache-bust version
    sqlx::query(
        "UPDATE companies SET knowledge_pool_version = knowledge_pool_version + 1 WHERE id = $1",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .context("bump knowledge_pool_version")?;

    Ok(id)
}

/// Delete one entry; bumps `knowledge_pool_version`.
pub async fn delete_entry(pool: &PgPool, company_id: Uuid, entry_id: Uuid) -> Result<bool> {
    let rows = sqlx::query(
        "DELETE FROM company_knowledge_entries WHERE id = $1 AND company_id = $2",
    )
    .bind(entry_id)
    .bind(company_id)
    .execute(pool)
    .await
    .context("delete company_knowledge_entries")?
    .rows_affected();

    if rows > 0 {
        sqlx::query(
            "UPDATE companies SET knowledge_pool_version = knowledge_pool_version + 1 WHERE id = $1",
        )
        .bind(company_id)
        .execute(pool)
        .await
        .context("bump knowledge_pool_version after delete")?;
    }
    Ok(rows > 0)
}

/// List entries for a company, optionally filtered by network and/or tag.
pub async fn list_entries(
    pool: &PgPool,
    company_id: Uuid,
    network: Option<&str>,
    tag: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<KnowledgeEntryPublic>> {
    // Build query dynamically based on filters
    let rows = if let (Some(net), Some(t)) = (network, tag) {
        sqlx::query_as::<_, KnowledgeEntryPublic>(
            r#"SELECT id, company_id, content, abstract_l0, network, entities, tags, importance,
                      created_at::text
               FROM company_knowledge_entries
               WHERE company_id = $1 AND network = $2 AND tags @> $3::jsonb
               ORDER BY importance DESC, created_at DESC
               LIMIT $4 OFFSET $5"#,
        )
        .bind(company_id)
        .bind(net)
        .bind(serde_json::json!([t]))
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    } else if let Some(net) = network {
        sqlx::query_as::<_, KnowledgeEntryPublic>(
            r#"SELECT id, company_id, content, abstract_l0, network, entities, tags, importance,
                      created_at::text
               FROM company_knowledge_entries
               WHERE company_id = $1 AND network = $2
               ORDER BY importance DESC, created_at DESC
               LIMIT $3 OFFSET $4"#,
        )
        .bind(company_id)
        .bind(net)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    } else if let Some(t) = tag {
        sqlx::query_as::<_, KnowledgeEntryPublic>(
            r#"SELECT id, company_id, content, abstract_l0, network, entities, tags, importance,
                      created_at::text
               FROM company_knowledge_entries
               WHERE company_id = $1 AND tags @> $2::jsonb
               ORDER BY importance DESC, created_at DESC
               LIMIT $3 OFFSET $4"#,
        )
        .bind(company_id)
        .bind(serde_json::json!([t]))
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as::<_, KnowledgeEntryPublic>(
            r#"SELECT id, company_id, content, abstract_l0, network, entities, tags, importance,
                      created_at::text
               FROM company_knowledge_entries
               WHERE company_id = $1
               ORDER BY importance DESC, created_at DESC
               LIMIT $2 OFFSET $3"#,
        )
        .bind(company_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    };

    rows.context("list company_knowledge_entries")
}

// ── In-process recall ─────────────────────────────────────────────────────────

fn parse_network(s: &str) -> MemoryNetwork {
    match s {
        "Experience" => MemoryNetwork::Experience,
        "EntitySummary" => MemoryNetwork::EntitySummary,
        "Belief" => MemoryNetwork::Belief,
        _ => MemoryNetwork::WorldFact,
    }
}

/// Load all entries for a company into a fresh [`HybridMemory`] for in-process recall.
async fn build_memory_for_company(pool: &PgPool, company_id: Uuid) -> Result<HybridMemory> {
    let rows: Vec<KnowledgeEntryRow> = sqlx::query_as::<_, KnowledgeEntryRow>(
        r#"SELECT id, content, abstract_l0, overview_l1, network, entities, tags,
                  importance, embedding, tick
           FROM company_knowledge_entries
           WHERE company_id = $1
           ORDER BY importance DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .context("load company_knowledge_entries for HybridMemory")?;

    let mut mem = HybridMemory::new();
    for row in rows {
        let network = parse_network(&row.network);
        let embedding = row
            .embedding
            .map(|j| j.0)
            .unwrap_or_else(|| vec![0.0f32; 768]);
        mem.retain(
            &row.content,
            network,
            row.entities.0,
            row.tags.0,
            row.tick as u64,
            embedding,
        );
    }
    Ok(mem)
}

/// Run a recall query against the company's pool and return a formatted Markdown
/// block for injection into the LLM system prompt.
///
/// This replaces `build_company_wide_context_addon(context_markdown)`.
/// Falls back to an empty string if the pool has no entries.
pub async fn query_knowledge_pool(
    pool: &PgPool,
    company_id: Uuid,
    query: &str,
    query_embedding: Option<&[f32]>,
    k: usize,
) -> Result<String> {
    // Check count first — skip expensive load if pool is empty
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM company_knowledge_entries WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap_or(0);

    if count == 0 {
        return Ok(String::new());
    }

    let mut mem = build_memory_for_company(pool, company_id).await?;

    let embedding = query_embedding
        .map(|v| v.to_vec())
        .unwrap_or_else(|| vec![0.0f32; 768]);

    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let results = mem.recall(query, &embedding, k, tick);
    if results.is_empty() {
        return Ok(String::new());
    }

    let mut out = String::from("## Company knowledge\n\n");
    for r in &results {
        // Use L0 abstract if available for brevity, else first 200 chars of content
        let snippet = r
            .entry
            .abstract_l0
            .as_deref()
            .unwrap_or(&r.entry.content)
            .chars()
            .take(300)
            .collect::<String>();
        out.push_str(&format!("- **[{}]** {}\n", r.entry.network_label(), snippet));
    }
    out.push('\n');
    Ok(out)
}

// Small helper — label for display
trait NetworkLabel {
    fn network_label(&self) -> &'static str;
}

impl NetworkLabel for crate::memory::MemoryEntry {
    fn network_label(&self) -> &'static str {
        match self.network {
            MemoryNetwork::WorldFact => "Fact",
            MemoryNetwork::Experience => "Experience",
            MemoryNetwork::EntitySummary => "Entity",
            MemoryNetwork::Belief => "Belief",
        }
    }
}
