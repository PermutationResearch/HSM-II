//! Company-scoped searchable index of agent workspace files.
//!
//! Walk `{hsmii_home}/agents/*/` and upsert file metadata into
//! `company_workspace_files`. Full-text search via PostgreSQL GIN index.
//!
//! # Routes
//! - `POST /api/company/companies/:id/workspace/reindex` — walk and upsert all files
//! - `GET  /api/company/companies/:id/workspace/files?q=&agent=&limit=&offset=` — search

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::path::Path;
use uuid::Uuid;

const SNIPPET_CHARS: usize = 160;
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MB — skip binary/huge files

// ── Public row type ───────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct WorkspaceFileRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub agent_name: String,
    pub rel_path: String,
    pub file_name: String,
    pub extension: Option<String>,
    pub size_bytes: i64,
    pub snippet: Option<String>,
    pub indexed_at: String,
}

// ── Reindex ───────────────────────────────────────────────────────────────────

/// Walk `{hsmii_home}/agents/*/` recursively and upsert every regular file
/// into `company_workspace_files` for the given company.
///
/// Returns the total number of files inserted or updated.
pub async fn reindex_company_workspace(
    pool: &PgPool,
    company_id: Uuid,
    hsmii_home: &Path,
) -> Result<usize> {
    let agents_dir = hsmii_home.join("agents");
    if !agents_dir.exists() {
        return Ok(0);
    }

    let mut count = 0usize;
    let entries = std::fs::read_dir(&agents_dir)
        .context("read agents dir")?;

    for agent_entry in entries.flatten() {
        let agent_path = agent_entry.path();
        if !agent_path.is_dir() {
            continue;
        }
        let agent_name = agent_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string();

        count += index_agent_dir(pool, company_id, &agent_name, hsmii_home, &agent_path).await?;
    }

    Ok(count)
}

async fn index_agent_dir(
    pool: &PgPool,
    company_id: Uuid,
    agent_name: &str,
    hsmii_home: &Path,
    agent_dir: &Path,
) -> Result<usize> {
    let mut count = 0usize;
    let mut stack = vec![agent_dir.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let read = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !path.is_file() {
                continue;
            }
            // Skip files that are too large (likely binary)
            let size = path.metadata().map(|m| m.len()).unwrap_or(0);
            if size > MAX_FILE_BYTES {
                continue;
            }

            let abs_path = path.to_string_lossy().to_string();
            let rel_path = path
                .strip_prefix(hsmii_home)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let extension = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_lowercase());

            let (snippet, content_hash) = read_snippet_and_hash(&path);

            upsert_file(
                pool,
                company_id,
                agent_name,
                &rel_path,
                &abs_path,
                &file_name,
                extension.as_deref(),
                size as i64,
                snippet.as_deref(),
                content_hash.as_deref(),
            )
            .await?;
            count += 1;
        }
    }
    Ok(count)
}

fn read_snippet_and_hash(path: &Path) -> (Option<String>, Option<String>) {
    let Ok(bytes) = std::fs::read(path) else {
        return (None, None);
    };
    // Skip files that look binary (contain null bytes in first 512 bytes)
    if bytes[..bytes.len().min(512)].contains(&0u8) {
        return (None, None);
    }
    let text = String::from_utf8_lossy(&bytes);
    let snippet = text
        .trim()
        .chars()
        .take(SNIPPET_CHARS)
        .collect::<String>();
    let snippet = if snippet.is_empty() {
        None
    } else {
        Some(snippet)
    };

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let hash = format!("{:x}", hasher.finalize());

    (snippet, Some(hash))
}

#[allow(clippy::too_many_arguments)]
async fn upsert_file(
    pool: &PgPool,
    company_id: Uuid,
    agent_name: &str,
    rel_path: &str,
    abs_path: &str,
    file_name: &str,
    extension: Option<&str>,
    size_bytes: i64,
    snippet: Option<&str>,
    content_hash: Option<&str>,
) -> Result<()> {
    sqlx::query(
        r#"INSERT INTO company_workspace_files
               (company_id, agent_name, rel_path, abs_path, file_name, extension,
                size_bytes, snippet, content_hash, indexed_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,now())
           ON CONFLICT (company_id, abs_path)
           DO UPDATE SET
               agent_name   = EXCLUDED.agent_name,
               rel_path     = EXCLUDED.rel_path,
               file_name    = EXCLUDED.file_name,
               extension    = EXCLUDED.extension,
               size_bytes   = EXCLUDED.size_bytes,
               snippet      = EXCLUDED.snippet,
               content_hash = EXCLUDED.content_hash,
               indexed_at   = now()"#,
    )
    .bind(company_id)
    .bind(agent_name)
    .bind(rel_path)
    .bind(abs_path)
    .bind(file_name)
    .bind(extension)
    .bind(size_bytes)
    .bind(snippet)
    .bind(content_hash)
    .execute(pool)
    .await
    .context("upsert company_workspace_files")?;
    Ok(())
}

// ── Search ────────────────────────────────────────────────────────────────────

/// Full-text + ILIKE search across `file_name` and `snippet` for a company.
/// If `query` is empty, returns the most recently indexed files.
pub async fn search_workspace(
    pool: &PgPool,
    company_id: Uuid,
    query: &str,
    agent_filter: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<WorkspaceFileRow>> {
    let q = query.trim();
    let rows = if q.is_empty() {
        if let Some(agent) = agent_filter {
            sqlx::query_as::<_, WorkspaceFileRow>(
                r#"SELECT id, company_id, agent_name, rel_path, file_name, extension,
                          size_bytes, snippet, indexed_at::text
                   FROM company_workspace_files
                   WHERE company_id = $1 AND agent_name = $2
                   ORDER BY indexed_at DESC
                   LIMIT $3 OFFSET $4"#,
            )
            .bind(company_id)
            .bind(agent)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await
        } else {
            sqlx::query_as::<_, WorkspaceFileRow>(
                r#"SELECT id, company_id, agent_name, rel_path, file_name, extension,
                          size_bytes, snippet, indexed_at::text
                   FROM company_workspace_files
                   WHERE company_id = $1
                   ORDER BY indexed_at DESC
                   LIMIT $2 OFFSET $3"#,
            )
            .bind(company_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await
        }
    } else if let Some(agent) = agent_filter {
        sqlx::query_as::<_, WorkspaceFileRow>(
            r#"SELECT id, company_id, agent_name, rel_path, file_name, extension,
                      size_bytes, snippet, indexed_at::text
               FROM company_workspace_files
               WHERE company_id = $1
                 AND agent_name = $2
                 AND (
                       to_tsvector('english', coalesce(file_name,'') || ' ' || coalesce(snippet,''))
                       @@ plainto_tsquery('english', $3)
                    OR file_name ILIKE '%' || $3 || '%'
                 )
               ORDER BY indexed_at DESC
               LIMIT $4 OFFSET $5"#,
        )
        .bind(company_id)
        .bind(agent)
        .bind(q)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as::<_, WorkspaceFileRow>(
            r#"SELECT id, company_id, agent_name, rel_path, file_name, extension,
                      size_bytes, snippet, indexed_at::text
               FROM company_workspace_files
               WHERE company_id = $1
                 AND (
                       to_tsvector('english', coalesce(file_name,'') || ' ' || coalesce(snippet,''))
                       @@ plainto_tsquery('english', $2)
                    OR file_name ILIKE '%' || $2 || '%'
                 )
               ORDER BY indexed_at DESC
               LIMIT $3 OFFSET $4"#,
        )
        .bind(company_id)
        .bind(q)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    };

    rows.context("search company_workspace_files")
}
