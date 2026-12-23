//! Retire duplicate `dream_engine`-sourced memory rows through the memory
//! ledger, for any title sharing (company, title, body) — not only "Dream
//! routing snapshot" rows.
//!
//! `intelligence_operator::dream_routing_tick` appended the same
//! "Dream routing snapshot · <day>" memory row on every tick from 2026-05-24
//! until the idempotency guard landed on 2026-09-15: 182,110 rows for 337
//! distinct (company, title, body) keys, 99.8% of all company memory. This
//! keeps the newest row per key and deletes the rest from
//! `company_memory_entries_stored` in batched transactions. Every delete goes
//! through the row trigger, which appends `memory_entry_deleted.v1` to
//! `company_memory_entry_events` with the actor and reason set here, and each
//! batch appends a `memory_dedupe_reclaimed` governance receipt, the same shape
//! the retention collector uses. Nothing bypasses
//! `company_projection_rebuild_authorized`; a drifted row aborts its batch.
//!
//! Governance events from the flood are append-only ledger rows and are not
//! touched here.
//!
//!   cargo run --bin hsm_dream_snapshot_dedupe -- --dry-run
//!   cargo run --bin hsm_dream_snapshot_dedupe -- --company <uuid> --batch 1000 --limit 20000
//!
//! Connection: HSM_COMPANY_OS_DATABASE_URL, else DATABASE_URL. The login must be
//! allowed to take the `hsm_company_runtime` role.

use anyhow::Context as _;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

const ACTOR: &str = "dream_snapshot_dedupe";
const REASON: &str = "hsm-pg2m: duplicate dream_engine memory row retired, newest row per (company, title, body) kept";
const RECEIPT_ACTION: &str = "memory_dedupe_reclaimed";

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[derive(sqlx::FromRow)]
struct CompanyDuplicates {
    company_id: Uuid,
    duplicate_rows: i64,
    distinct_keys: i64,
}

/// Duplicate counts per company: rows beyond the newest one for each
/// (company, title, body) key.
async fn duplicate_inventory(
    pool: &PgPool,
    company: Option<Uuid>,
) -> anyhow::Result<Vec<CompanyDuplicates>> {
    sqlx::query_as::<_, CompanyDuplicates>(
        r#"WITH ranked AS (
               SELECT company_id,
                      row_number() OVER (
                          PARTITION BY company_id, title, md5(coalesce(body, ''))
                          ORDER BY created_at DESC, id DESC
                      ) AS rn
                 FROM company_memory_entries_stored
                WHERE source = 'dream_engine'
                  AND ($1::uuid IS NULL OR company_id = $1)
           )
           SELECT company_id,
                  count(*) FILTER (WHERE rn > 1)::bigint AS duplicate_rows,
                  count(*) FILTER (WHERE rn = 1)::bigint AS distinct_keys
             FROM ranked
            GROUP BY company_id
           HAVING count(*) FILTER (WHERE rn > 1) > 0
            ORDER BY duplicate_rows DESC"#,
    )
    .bind(company)
    .fetch_all(pool)
    .await
    .context("inventory duplicate dream snapshots")
}

/// Delete one batch of duplicates for a company inside one transaction and
/// receipt it. Returns the number of rows retired.
async fn retire_batch(pool: &PgPool, company_id: Uuid, batch: i64) -> anyhow::Result<i64> {
    let mut tx = pool.begin().await?;
    // The ledger trigger compares to_jsonb(row) against the baseline snapshot,
    // and timestamptz text depends on the session timezone. sqlx already
    // connects in UTC; pin it so a differently configured pool cannot make
    // every row look drifted.
    sqlx::query("SET LOCAL TimeZone = 'UTC'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT set_config('hsm.memory_event_actor', $1, true)")
        .bind(ACTOR)
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT set_config('hsm.memory_event_reason', $1, true)")
        .bind(REASON)
        .execute(&mut *tx)
        .await?;
    let retired: i64 = sqlx::query_scalar(
        r#"WITH ranked AS (
               SELECT id,
                      row_number() OVER (
                          PARTITION BY company_id, title, md5(coalesce(body, ''))
                          ORDER BY created_at DESC, id DESC
                      ) AS rn
                 FROM company_memory_entries_stored
                WHERE company_id = $1 AND source = 'dream_engine'
           ), victims AS (
               SELECT id FROM ranked WHERE rn > 1 ORDER BY id LIMIT $2
           ), gone AS (
               DELETE FROM company_memory_entries_stored m
                USING victims v
                WHERE m.id = v.id AND m.company_id = $1
                RETURNING m.id
           )
           SELECT count(*) FROM gone"#,
    )
    .bind(company_id)
    .bind(batch)
    .fetch_one(&mut *tx)
    .await
    .context("retire duplicate dream snapshot batch")?;
    if retired > 0 {
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, origin)
               VALUES ($1, $2, $3, 'memory', 'dream_engine', $4, 'system')"#,
        )
        .bind(company_id)
        .bind(ACTOR)
        .bind(RECEIPT_ACTION)
        .bind(sqlx::types::Json(json!({
            "schema": "company_os.memory_dedupe_reclamation.v1",
            "source": "dream_engine",
            "key": ["company_id", "title", "md5(body)"],
            "kept": "newest row per key",
            "retired": retired,
            "batch_limit": batch,
            "batch_exhausted": retired == batch,
            "ledger": "memory_entry_deleted.v1 per row via company_memory_entry_before_delete",
            "bead": "hsm-pg2m",
        })))
        .execute(&mut *tx)
        .await
        .context("append dedupe receipt")?;
    }
    tx.commit().await?;
    Ok(retired)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let company = arg_value(&args, "--company")
        .map(|v| Uuid::parse_str(&v))
        .transpose()
        .context("--company must be a UUID")?;
    let batch: i64 = arg_value(&args, "--batch")
        .map(|v| v.parse())
        .transpose()
        .context("--batch must be an integer")?
        .unwrap_or(1000)
        .max(1);
    let limit: Option<i64> = arg_value(&args, "--limit")
        .map(|v| v.parse())
        .transpose()
        .context("--limit must be an integer")?;

    let url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .context("HSM_COMPANY_OS_DATABASE_URL or DATABASE_URL must be set")?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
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
        .await
        .context("connect")?;

    let inventory = duplicate_inventory(&pool, company).await?;
    let total: i64 = inventory.iter().map(|c| c.duplicate_rows).sum();
    println!(
        "duplicate dream snapshots: {total} rows across {} companies{}",
        inventory.len(),
        if dry_run {
            " (dry run, nothing deleted)"
        } else {
            ""
        }
    );
    for c in &inventory {
        println!(
            "  {}  duplicates={}  distinct_keys_kept={}",
            c.company_id, c.duplicate_rows, c.distinct_keys
        );
    }
    if dry_run || total == 0 {
        return Ok(());
    }

    let mut remaining = limit.unwrap_or(i64::MAX);
    let mut retired_total = 0i64;
    for c in &inventory {
        while remaining > 0 {
            let retired = retire_batch(&pool, c.company_id, batch.min(remaining)).await?;
            if retired == 0 {
                break;
            }
            retired_total += retired;
            remaining -= retired;
            println!(
                "  {}  retired {retired} (total {retired_total})",
                c.company_id
            );
        }
        if remaining == 0 {
            println!("--limit reached");
            break;
        }
    }
    println!("retired {retired_total} duplicate dream snapshots through the memory ledger");
    Ok(())
}
