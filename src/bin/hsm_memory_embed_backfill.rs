//! Backfill missing memory embeddings.
//!
//! 70% of `company_memory_entries` rows carried no `embedding_vec` on
//! 2026-09-15, which caps vector recall at coverage rather than at index
//! quality. This walks entries with a NULL vector, builds the same L0/L1 text
//! the write path uses, embeds through the configured backend
//! (`HSM_EMBED_BACKEND`, default ollama, model `HSM_EMBED_MODEL`), and stores
//! the vector. Read-then-update only; never touches admission, quarantine or
//! lineage. Dream routing snapshots are skipped: they are task counters written
//! into memory before 2026-09-23, and a vector would only make them compete
//! with real entries in search.
//!
//!   cargo run --bin hsm_memory_embed_backfill -- --dry-run
//!   cargo run --bin hsm_memory_embed_backfill -- --company <uuid> --limit 5000
//!
//! Connection: HSM_COMPANY_OS_DATABASE_URL, else DATABASE_URL. The login must be
//! allowed to take the `hsm_company_runtime` role.

use anyhow::Context as _;
use hyper_stigmergy::company_os::company_memory_hybrid::{
    cached_embed_text, current_embedding_space, store_entry_embedding_if_current,
    EntryEmbeddingSource,
};
use hyper_stigmergy::company_os::memory_retrieval::{text_for_embedding_l0_l1, RetrievalSurface};
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[derive(sqlx::FromRow)]
struct Pending {
    id: Uuid,
    company_id: Uuid,
    title: String,
    body: String,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
}

const BODY_FALLBACK_CHARS: usize = 2000;

/// Dream routing snapshots, which never get a vector.
const IS_SNAPSHOT: &str = "(source = 'dream_engine' AND title LIKE 'Dream routing snapshot%')";

/// Entries whose vector is absent, or that search would reject as stale.
/// `$2` is the current embedding space.
const NEEDS_VECTOR: &str = "(embedding_vec IS NULL OR embedding_space IS DISTINCT FROM $2
    OR embedding_surface IS DISTINCT FROM 'l0_l1'
    OR embedding_source_digest IS DISTINCT FROM
       company_memory_entry_embedding_digest(title,body,summary_l0,summary_l1))";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("usage: hsm_memory_embed_backfill [--dry-run] [--company <uuid>] [--limit N] [--batch N]");
        println!("  --dry-run          count and sample; embed nothing");
        println!("  --company <uuid>   restrict to one company");
        println!("  --limit N          stop after N rows (default: all)");
        println!("  --batch N          rows per page (default 200)");
        return Ok(());
    }
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let company: Option<Uuid> = arg_value(&args, "--company")
        .map(|v| v.parse::<Uuid>())
        .transpose()
        .context("--company must be a uuid")?;
    let limit: Option<i64> = arg_value(&args, "--limit")
        .map(|v| v.parse::<i64>())
        .transpose()
        .context("--limit must be an integer")?;
    let batch: i64 = arg_value(&args, "--batch")
        .map(|v| v.parse::<i64>())
        .transpose()
        .context("--batch must be an integer")?
        .unwrap_or(200)
        .clamp(1, 2000);

    let url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .map_err(|_| anyhow::anyhow!("set HSM_COMPANY_OS_DATABASE_URL or DATABASE_URL"))?;
    let pool = PgPoolOptions::new()
        .max_connections(4)
        // The login role is NOINHERIT: it holds no privileges until it takes
        // the runtime role.
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await?;

    // Read candidates from company_memory_entries (the retention-filtered
    // view), not company_memory_entries_stored (the unfiltered base table):
    // store_embedding_vec() below writes through the view, and an UPDATE
    // through it cannot reach a row already past the retention boundary
    // (migrations/20260801070000__memory_retention_view_substitution.sql).
    // Selecting from the base table would count expired rows as "missing",
    // send their text to the embedding backend, then silently no-op the
    // UPDATE and still count them as `done`.
    let (total, snapshots, missing): (i64, i64, i64) = sqlx::query_as(&format!(
        r#"SELECT count(*)::bigint,
                  count(*) FILTER (WHERE {IS_SNAPSHOT})::bigint,
                  count(*) FILTER (WHERE {NEEDS_VECTOR} AND NOT {IS_SNAPSHOT})::bigint
           FROM company_memory_entries
           WHERE ($1::uuid IS NULL OR company_id = $1)"#
    ))
    .bind(company)
    .bind(current_embedding_space())
    .fetch_one(&pool)
    .await?;
    println!(
        "entries={total} skipped_snapshots={snapshots} missing_embedding={missing} space={} dry_run={dry_run}",
        current_embedding_space()
    );
    if dry_run {
        let sample: Vec<Pending> = sqlx::query_as(&format!(
            r#"SELECT id, company_id, title, body, summary_l0, summary_l1
               FROM company_memory_entries
               WHERE {NEEDS_VECTOR} AND NOT {IS_SNAPSHOT}
                 AND ($1::uuid IS NULL OR company_id = $1)
               ORDER BY created_at DESC LIMIT 3"#
        ))
        .bind(company)
        .bind(current_embedding_space())
        .fetch_all(&pool)
        .await?;
        for row in sample {
            let text = embed_text(&row);
            println!(
                "  sample {} company={} chars={}",
                row.id,
                row.company_id,
                text.chars().count()
            );
        }
        return Ok(());
    }

    let client = reqwest::Client::new();
    let mut done: i64 = 0;
    let mut failed: i64 = 0;
    let mut skipped_empty: i64 = 0;
    let mut last_id: Option<Uuid> = None;
    loop {
        let page: Vec<Pending> = sqlx::query_as(&format!(
            r#"SELECT id, company_id, title, body, summary_l0, summary_l1
               FROM company_memory_entries
               WHERE {NEEDS_VECTOR} AND NOT {IS_SNAPSHOT}
                 AND ($1::uuid IS NULL OR company_id = $1)
                 AND ($3::uuid IS NULL OR id > $3)
               ORDER BY id ASC LIMIT $4"#
        ))
        .bind(company)
        .bind(current_embedding_space())
        .bind(last_id)
        .bind(batch)
        .fetch_all(&pool)
        .await?;
        if page.is_empty() {
            break;
        }
        for row in &page {
            last_id = Some(row.id);
            if let Some(max) = limit {
                if done + failed + skipped_empty >= max {
                    break;
                }
            }
            let text = embed_text(row);
            if text.trim().is_empty() {
                skipped_empty += 1;
                continue;
            }
            match cached_embed_text(&client, &text).await {
                Ok(emb) => {
                    let source = EntryEmbeddingSource {
                        company_id: row.company_id,
                        title: row.title.clone(),
                        body: row.body.clone(),
                        summary_l0: row.summary_l0.clone(),
                        summary_l1: row.summary_l1.clone(),
                    };
                    match store_entry_embedding_if_current(
                        &pool,
                        row.id,
                        &source,
                        RetrievalSurface::L0L1,
                        &emb,
                    )
                    .await
                    {
                        Ok(true) => done += 1,
                        Ok(false) => failed += 1,
                        Err(error) => {
                            failed += 1;
                            tracing::warn!(id = %row.id, %error, "store failed");
                        }
                    }
                }
                Err(error) => {
                    failed += 1;
                    tracing::warn!(id = %row.id, %error, "embed failed");
                    if failed >= 20 && done == 0 {
                        anyhow::bail!("20 consecutive embedding failures and no successes; is the embedding backend up?");
                    }
                }
            }
            if (done + failed) % 500 == 0 && done + failed > 0 {
                tracing::info!(done, failed, skipped_empty, "progress");
            }
        }
        if let Some(max) = limit {
            if done + failed + skipped_empty >= max {
                break;
            }
        }
    }
    // skipped_empty rows are left with a NULL embedding_vec too (only `done`
    // rows got one written), so they still count toward what is missing;
    // subtracting them here previously undercounted the true remaining total.
    println!(
        "embedded={done} failed={failed} skipped_empty={skipped_empty} remaining={}",
        missing - done
    );
    Ok(())
}

/// Same shape as the write path: title + L1 + L0. Entries with no summaries
/// fall back to a bounded slice of the body so the row is not skipped forever.
fn embed_text(row: &Pending) -> String {
    let text = text_for_embedding_l0_l1(
        &row.title,
        row.summary_l0.as_deref(),
        row.summary_l1.as_deref(),
    );
    if text.trim().len() > row.title.trim().len() {
        return text;
    }
    let body: String = row.body.chars().take(BODY_FALLBACK_CHARS).collect();
    if body.trim().is_empty() {
        text
    } else {
        format!("{}\n{}", row.title.trim(), body.trim())
    }
}
