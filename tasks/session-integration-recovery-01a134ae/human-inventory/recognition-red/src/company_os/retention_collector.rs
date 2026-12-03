//! Retention collector — the physical half of `company_retention_policies`.
//!
//! Read-time expiry (view substitutions, migrations 20260801070000 and
//! 20260801090000) hides expired rows on every read path; nothing reclaimed
//! the storage. This daemon is the collector the bead
//! `hsm-company-retention-policies-unenforced-bil` calls for: it deletes rows
//! past the *delete-action* boundary, and appends a governance receipt in the
//! same transaction so deletion is itself auditable.
//!
//! Collectable subjects, and why:
//!
//! * `memory` — `company_memory_entries_stored` and `memory_artifacts`; every
//!   inbound FK is CASCADE or SET NULL, and the CASCADEs (`memory_chunks`,
//!   `memory_edges`) are where the embedding bulk lives.
//! * `messages` — `agent_channel_messages_stored`; acks and moderation events
//!   cascade. Rows still referenced by a NO ACTION referent (a reply, a review
//!   annotation) are skipped and drain on later ticks once the referent is
//!   itself collected.
//! * `artifacts` — `company_blob_artifacts` rows and their S3 objects. Object
//!   first, row second: a crash in between leaves a retryable pointer, never
//!   an unreachable orphan object. Without S3 access the subject is skipped
//!   entirely (fail closed) so pointer deletion can never orphan an object.
//!
//! Deliberately NOT collectable:
//!
//! * `governance_events` — the append-only trigger forbids DELETE by design;
//!   receipts are the ledger's proof structure and are retained forever.
//! * `runs` — settled runs are pinned by RESTRICT / NO ACTION FKs from
//!   terminal receipts and the VCS ledgers; collecting them would mean
//!   deleting evidence first.
//!
//! The capability constraint (migration 20260804190000) rejects delete-action
//! policies on both subjects at the policy surface, so such rows normally
//! cannot exist; the skip arm in the tick is defense in depth for rows written
//! before that constraint. `archive` remains writable everywhere and means
//! "retained in place, outside the read path" — which read expiry delivers.
//!
//! Only `action='delete'` policies collect, resolved by
//! `company_retention_delete_cutoff` (migration 20260804180000). That boundary
//! is provably never newer than the read boundary, so the collector only ever
//! removes rows read-time expiry already hides. Deletes target the `_stored`
//! base tables on purpose: expired rows are invisible through the views, so a
//! view-routed DELETE would match nothing.
//!
//! Fail-soft loop in the daemon-scheduler mold: one tokio task, per-subject
//! errors logged and skipped, `HSM_RETENTION_COLLECTOR=0` disables.

use std::future::Future;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

const RECEIPT_RETENTION_RECLAIMED: &str = "retention_reclaimed";
const DEFAULT_TICK_SECS: u64 = 3600;
const DEFAULT_BATCH: i64 = 500;

fn collector_enabled() -> bool {
    std::env::var("HSM_RETENTION_COLLECTOR")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

fn tick_interval() -> std::time::Duration {
    let secs = std::env::var("HSM_RETENTION_COLLECTOR_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_TICK_SECS)
        .clamp(60, 86_400);
    std::time::Duration::from_secs(secs)
}

fn batch_limit() -> i64 {
    std::env::var("HSM_RETENTION_COLLECTOR_BATCH")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(DEFAULT_BATCH)
        .clamp(1, 5_000)
}

pub fn start_retention_collector(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !collector_enabled() {
        tracing::info!(
            target: "hsm_retention_collector",
            "retention collector disabled via HSM_RETENTION_COLLECTOR=0"
        );
        return None;
    }
    let interval = tick_interval();
    super::worker_supervisor::configure_supervision(
        "retention_collector",
        super::worker_supervisor::SupervisionPolicy::periodic(interval),
    );
    Some(super::worker_supervisor::spawn_supervised_loop(
        "retention_collector",
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match retention_collector_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat("retention_collector"),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "retention_collector",
                                "retention_collector_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm_retention_collector",
                                "retention collector tick failed: {error}"
                            );
                        }
                    }
                    tokio::time::sleep(interval).await;
                }
            }
        },
    ))
}

/// One pass: for every (company, subject) governed by an enabled delete-action
/// policy, reclaim one bounded batch. Per-subject errors are logged and
/// skipped so one company's failure cannot starve the rest.
pub async fn retention_collector_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let batch = batch_limit();
    let pairs: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT DISTINCT company_id, subject_type
             FROM company_retention_policies
            WHERE enabled AND action = 'delete'
            ORDER BY company_id, subject_type"#,
    )
    .fetch_all(pool)
    .await?;

    for (company_id, subject) in pairs {
        let cutoff = match delete_cutoff(pool, company_id, &subject).await {
            Ok(Some(cutoff)) => cutoff,
            // NULL: legal hold, or no enabled delete policy survived the scan.
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(
                    target: "hsm_retention_collector",
                    %company_id, subject, "delete cutoff resolution failed: {error}"
                );
                continue;
            }
        };
        let outcome = match subject.as_str() {
            "memory" => collect_memory(pool, company_id, cutoff, batch).await,
            "messages" => collect_messages(pool, company_id, cutoff, batch).await,
            "artifacts" => {
                if !crate::object_storage::s3_enabled() {
                    tracing::warn!(
                        target: "hsm_retention_collector",
                        %company_id,
                        "artifacts delete policy set but object storage is disabled; \
                         skipping so pointer deletion cannot orphan objects"
                    );
                    continue;
                }
                collect_artifacts(pool, company_id, cutoff, batch, |bucket, key| async move {
                    crate::object_storage::delete_object(&bucket, &key).await
                })
                .await
                .map(|(rows, _failed)| rows)
            }
            // runs are pinned by receipt FKs; governance_events is append-only.
            "runs" | "governance_events" => {
                tracing::debug!(
                    target: "hsm_retention_collector",
                    %company_id, subject, "subject is not physically collectable; read expiry only"
                );
                continue;
            }
            _ => continue,
        };
        match outcome {
            Ok(deleted) if deleted > 0 => {
                tracing::info!(
                    target: "hsm_retention_collector",
                    %company_id, subject, deleted, "retention batch reclaimed"
                );
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(
                    target: "hsm_retention_collector",
                    %company_id, subject, "collection failed: {error}"
                );
            }
        }
    }
    // Deleted companies' objects and directories that could not be erased
    // right after their deletion committed (review R2).
    match super::company_erasure::drain_configured_erasure(pool, None).await {
        Ok(report) if report.erased > 0 || report.still_pending > 0 => {
            tracing::info!(
                target: "hsm_retention_collector",
                erased = report.erased,
                pending = report.still_pending,
                "company erasure outbox drained"
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(
                target: "hsm_retention_collector",
                "company erasure outbox drain failed: {error}"
            );
        }
    }
    Ok(())
}

pub(crate) async fn delete_cutoff(
    pool: &PgPool,
    company_id: Uuid,
    subject: &str,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar("SELECT company_retention_delete_cutoff($1, $2)")
        .bind(company_id)
        .bind(subject)
        .fetch_one(pool)
        .await
}

async fn append_reclamation_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    subject: &str,
    cutoff: DateTime<Utc>,
    deleted: serde_json::Value,
    batch: i64,
    batch_exhausted: bool,
) -> Result<(), sqlx::Error> {
    let payload = json!({
        "schema": "company_os.retention_reclamation.v1",
        "subject_type": subject,
        "cutoff": cutoff.to_rfc3339(),
        "deleted": deleted,
        "batch_limit": batch,
        "batch_exhausted": batch_exhausted,
    });
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, 'retention_collector', $2, 'retention_policy', $3, $4, 'system')"#,
    )
    .bind(company_id)
    .bind(RECEIPT_RETENTION_RECLAIMED)
    .bind(subject)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Reclaim one batch of expired memory rows. Entries first so the
/// `memory_artifacts.memory_id` SET NULL fires before artifact rows age out on
/// their own; chunks and edges cascade with both.
pub(crate) async fn collect_memory(
    pool: &PgPool,
    company_id: Uuid,
    cutoff: DateTime<Utc>,
    batch: i64,
) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let entries: i64 = sqlx::query_scalar(
        r#"WITH victims AS (
               SELECT id FROM company_memory_entries_stored
                WHERE company_id = $1 AND created_at < $2
                ORDER BY created_at
                LIMIT $3
           ), gone AS (
               DELETE FROM company_memory_entries_stored m
                USING victims v
                WHERE m.id = v.id AND m.company_id = $1
                RETURNING m.id
           )
           SELECT count(*) FROM gone"#,
    )
    .bind(company_id)
    .bind(cutoff)
    .bind(batch)
    .fetch_one(&mut *tx)
    .await?;
    let artifacts: i64 = sqlx::query_scalar(
        r#"WITH victims AS (
               SELECT id FROM memory_artifacts
                WHERE company_id = $1 AND created_at < $2
                ORDER BY created_at
                LIMIT $3
           ), gone AS (
               DELETE FROM memory_artifacts a
                USING victims v
                WHERE a.id = v.id AND a.company_id = $1
                RETURNING a.id
           )
           SELECT count(*) FROM gone"#,
    )
    .bind(company_id)
    .bind(cutoff)
    .bind(batch)
    .fetch_one(&mut *tx)
    .await?;
    let total = entries + artifacts;
    if total > 0 {
        append_reclamation_receipt_tx(
            &mut tx,
            company_id,
            "memory",
            cutoff,
            json!({
                "company_memory_entries_stored": entries,
                "memory_artifacts": artifacts,
            }),
            batch,
            entries == batch || artifacts == batch,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(total)
}

/// Reclaim one batch of expired channel messages. A message still referenced
/// by a reply or a review annotation (NO ACTION FKs) is skipped this batch; it
/// becomes collectable once its referents are collected, so chains drain
/// across ticks instead of erroring.
pub(crate) async fn collect_messages(
    pool: &PgPool,
    company_id: Uuid,
    cutoff: DateTime<Utc>,
    batch: i64,
) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let deleted: i64 = sqlx::query_scalar(
        r#"WITH victims AS (
               SELECT m.id FROM agent_channel_messages_stored m
                WHERE m.company_id = $1 AND m.created_at < $2
                  AND NOT EXISTS (
                      SELECT 1 FROM agent_channel_messages_stored r
                       WHERE r.company_id = m.company_id
                         AND r.channel_id = m.channel_id
                         AND r.reply_to_message_id = m.id
                  )
                  AND NOT EXISTS (
                      SELECT 1 FROM company_os_review_annotations a
                       WHERE a.company_id = m.company_id
                         AND a.delivery_channel_id = m.channel_id
                         AND a.delivery_message_id = m.id
                  )
                ORDER BY m.created_at
                LIMIT $3
           ), gone AS (
               DELETE FROM agent_channel_messages_stored m
                USING victims v
                WHERE m.id = v.id AND m.company_id = $1
                RETURNING m.id
           )
           SELECT count(*) FROM gone"#,
    )
    .bind(company_id)
    .bind(cutoff)
    .bind(batch)
    .fetch_one(&mut *tx)
    .await?;
    if deleted > 0 {
        append_reclamation_receipt_tx(
            &mut tx,
            company_id,
            "messages",
            cutoff,
            json!({ "agent_channel_messages_stored": deleted }),
            batch,
            deleted == batch,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(deleted)
}

/// Reclaim one batch of expired blob artifacts: S3 object first, pointer row
/// second. A key whose object deletion fails keeps its row and is retried on a
/// later tick. Returns (rows deleted, object deletions failed).
pub(crate) async fn collect_artifacts<F, Fut>(
    pool: &PgPool,
    company_id: Uuid,
    cutoff: DateTime<Utc>,
    batch: i64,
    delete_object: F,
) -> Result<(i64, i64), sqlx::Error>
where
    F: Fn(String, String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let candidates: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id, fil_one_bucket, fil_one_key
             FROM company_blob_artifacts
            WHERE company_id = $1 AND created_at < $2
            ORDER BY created_at
            LIMIT $3"#,
    )
    .bind(company_id)
    .bind(cutoff)
    .bind(batch)
    .fetch_all(pool)
    .await?;
    let candidate_count = candidates.len() as i64;
    let mut reclaimable: Vec<Uuid> = Vec::with_capacity(candidates.len());
    let mut failed: i64 = 0;
    for (id, bucket, key) in candidates {
        match delete_object(bucket, key.clone()).await {
            Ok(()) => reclaimable.push(id),
            Err(error) => {
                failed += 1;
                tracing::warn!(
                    target: "hsm_retention_collector",
                    %company_id, key, "object deletion failed; row retained for retry: {error}"
                );
            }
        }
    }
    if reclaimable.is_empty() {
        return Ok((0, failed));
    }
    let mut tx = pool.begin().await?;
    let deleted: i64 = sqlx::query_scalar(
        r#"WITH gone AS (
               DELETE FROM company_blob_artifacts
                WHERE company_id = $1 AND id = ANY($2)
                RETURNING id
           )
           SELECT count(*) FROM gone"#,
    )
    .bind(company_id)
    .bind(&reclaimable)
    .fetch_one(&mut *tx)
    .await?;
    append_reclamation_receipt_tx(
        &mut tx,
        company_id,
        "artifacts",
        cutoff,
        json!({
            "company_blob_artifacts": deleted,
            "object_deletions_failed": failed,
        }),
        batch,
        candidate_count == batch,
    )
    .await?;
    tx.commit().await?;
    Ok((deleted, failed))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    async fn set_policy(
        pool: &PgPool,
        company_id: Uuid,
        policy_key: &str,
        subject: &str,
        days: i32,
        action: &str,
        legal_hold: bool,
    ) {
        sqlx::query(
            r#"INSERT INTO company_retention_policies
                 (company_id, policy_key, subject_type, retention_days, action, legal_hold)
               VALUES ($1,$2,$3,$4,$5,$6)
               ON CONFLICT (company_id, policy_key)
               DO UPDATE SET retention_days=EXCLUDED.retention_days,
                             action=EXCLUDED.action,
                             legal_hold=EXCLUDED.legal_hold"#,
        )
        .bind(company_id)
        .bind(policy_key)
        .bind(subject)
        .bind(days)
        .bind(action)
        .bind(legal_hold)
        .execute(pool)
        .await
        .expect("set retention policy");
    }

    async fn seed_memory_entry(
        pool: &PgPool,
        company_id: Uuid,
        title: &str,
        age_days: i32,
    ) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries_stored
                 (company_id, scope, title, created_at)
               VALUES ($1,'shared',$2, now() - make_interval(days => $3))
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(title)
        .bind(age_days)
        .fetch_one(pool)
        .await
        .expect("seed memory entry")
    }

    async fn stored_memory_titles(pool: &PgPool, company_id: Uuid) -> Vec<String> {
        let mut titles: Vec<String> = sqlx::query_scalar(
            "SELECT title FROM company_memory_entries_stored WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .expect("read stored titles");
        titles.sort();
        titles
    }

    async fn reclamation_receipts(
        pool: &PgPool,
        company_id: Uuid,
        subject: &str,
    ) -> Vec<serde_json::Value> {
        sqlx::query_scalar::<_, SqlxJson<serde_json::Value>>(
            r#"SELECT payload FROM governance_events
                WHERE company_id=$1 AND action='retention_reclaimed'
                  AND subject_id=$2 AND origin='system'
                ORDER BY created_at"#,
        )
        .bind(company_id)
        .bind(subject)
        .fetch_all(pool)
        .await
        .expect("read receipts")
        .into_iter()
        .map(|r| r.0)
        .collect()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn delete_cutoff_only_counts_delete_policies_and_never_outruns_reads(pool: PgPool) {
        let company_id = seed_company(&pool, "cutoff-semantics").await;

        assert_eq!(
            delete_cutoff(&pool, company_id, "memory")
                .await
                .expect("cutoff"),
            None,
            "no policy must mean never delete"
        );

        set_policy(
            &pool,
            company_id,
            "mem-archive",
            "memory",
            30,
            "archive",
            false,
        )
        .await;
        assert_eq!(
            delete_cutoff(&pool, company_id, "memory")
                .await
                .expect("cutoff"),
            None,
            "an archive policy alone must not authorize deletion"
        );

        set_policy(
            &pool,
            company_id,
            "mem-delete",
            "memory",
            90,
            "delete",
            false,
        )
        .await;
        let delete_boundary = delete_cutoff(&pool, company_id, "memory")
            .await
            .expect("cutoff")
            .expect("delete policy present");
        let read_boundary: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT company_retention_cutoff($1,'memory')")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("read cutoff");
        assert!(
            delete_boundary <= read_boundary.expect("read policy present"),
            "the delete boundary must never be newer than the read boundary"
        );

        set_policy(&pool, company_id, "mem-hold", "memory", 365, "delete", true).await;
        assert_eq!(
            delete_cutoff(&pool, company_id, "memory")
                .await
                .expect("cutoff"),
            None,
            "a legal hold on the subject must block deletion entirely"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn memory_collection_reclaims_expired_rows_and_writes_a_receipt(pool: PgPool) {
        let company_id = seed_company(&pool, "memory-collect").await;
        let other = seed_company(&pool, "memory-bystander").await;
        seed_memory_entry(&pool, company_id, "stale", 60).await;
        seed_memory_entry(&pool, company_id, "fresh", 5).await;
        seed_memory_entry(&pool, other, "stale", 60).await;
        sqlx::query(
            r#"INSERT INTO memory_artifacts (company_id, media_type, source_type, created_at)
               VALUES ($1,'text/plain','upload', now() - make_interval(days => 60))"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed memory artifact");

        set_policy(
            &pool,
            company_id,
            "mem-delete",
            "memory",
            30,
            "delete",
            false,
        )
        .await;
        let cutoff = delete_cutoff(&pool, company_id, "memory")
            .await
            .expect("cutoff")
            .expect("policy present");

        let deleted = collect_memory(&pool, company_id, cutoff, 100)
            .await
            .expect("collect");
        assert_eq!(deleted, 2, "one stale entry and one stale artifact");
        assert_eq!(
            stored_memory_titles(&pool, company_id).await,
            vec!["fresh".to_string()],
            "the fresh row must survive in the base table"
        );
        assert_eq!(
            stored_memory_titles(&pool, other).await,
            vec!["stale".to_string()],
            "another company's rows must be untouched"
        );

        let receipts = reclamation_receipts(&pool, company_id, "memory").await;
        assert_eq!(receipts.len(), 1, "one sweep, one receipt");
        assert_eq!(
            receipts[0]["deleted"]["company_memory_entries_stored"],
            json!(1)
        );
        assert_eq!(receipts[0]["deleted"]["memory_artifacts"], json!(1));

        // A sweep that reclaims nothing must not add ledger noise.
        let deleted = collect_memory(&pool, company_id, cutoff, 100)
            .await
            .expect("collect again");
        assert_eq!(deleted, 0);
        assert_eq!(
            reclamation_receipts(&pool, company_id, "memory")
                .await
                .len(),
            1,
            "an empty sweep must not write a receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn messages_collection_waits_for_referents_and_converges(pool: PgPool) {
        let company_id = seed_company(&pool, "messages-collect").await;
        let channel_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_channels (company_id, kind, created_by)
               VALUES ($1,'broadcast','tester') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed channel");
        let seed_message = |age_days: i32, seq: i64, reply_to: Option<Uuid>| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    r#"INSERT INTO agent_channel_messages_stored
                         (company_id, channel_id, sequence, sender, idempotency_key, body,
                          reply_to_message_id, created_at)
                       VALUES ($1,$2,$3,'tester',$4,'x',$5, now() - make_interval(days => $6))
                       RETURNING id"#,
                )
                .bind(company_id)
                .bind(channel_id)
                .bind(seq)
                .bind(Uuid::new_v4().to_string())
                .bind(reply_to)
                .bind(age_days)
                .fetch_one(&pool)
                .await
                .expect("seed message")
            }
        };
        let parent = seed_message(80, 1, None).await;
        seed_message(70, 2, Some(parent)).await;
        seed_message(5, 3, None).await;

        set_policy(
            &pool,
            company_id,
            "msg-delete",
            "messages",
            30,
            "delete",
            false,
        )
        .await;
        let cutoff = delete_cutoff(&pool, company_id, "messages")
            .await
            .expect("cutoff")
            .expect("policy present");

        let first = collect_messages(&pool, company_id, cutoff, 100)
            .await
            .expect("first pass");
        assert_eq!(
            first, 1,
            "the reply is collectable; its parent must wait while referenced"
        );
        let second = collect_messages(&pool, company_id, cutoff, 100)
            .await
            .expect("second pass");
        assert_eq!(second, 1, "the parent drains once the reply is gone");

        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_channel_messages_stored WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(remaining, 1, "only the fresh message survives");
        assert_eq!(
            reclamation_receipts(&pool, company_id, "messages")
                .await
                .len(),
            2,
            "each reclaiming pass writes its receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn artifact_collection_keeps_rows_whose_object_deletion_failed(pool: PgPool) {
        let company_id = seed_company(&pool, "artifacts-collect").await;
        for (key, age) in [("gone-1", 60), ("stuck", 60), ("gone-2", 60), ("fresh", 5)] {
            sqlx::query(
                r#"INSERT INTO company_blob_artifacts
                     (company_id, artifact_type, fil_one_bucket, fil_one_key, created_at)
                   VALUES ($1,'report','bucket',$2, now() - make_interval(days => $3))"#,
            )
            .bind(company_id)
            .bind(key)
            .bind(age)
            .execute(&pool)
            .await
            .expect("seed artifact");
        }
        set_policy(
            &pool,
            company_id,
            "art-delete",
            "artifacts",
            30,
            "delete",
            false,
        )
        .await;
        let cutoff = delete_cutoff(&pool, company_id, "artifacts")
            .await
            .expect("cutoff")
            .expect("policy present");

        let attempted = Mutex::new(Vec::<String>::new());
        let (deleted, failed) =
            collect_artifacts(&pool, company_id, cutoff, 100, |_bucket, key| {
                let outcome = if key == "stuck" {
                    Err("simulated outage".to_string())
                } else {
                    Ok(())
                };
                attempted.lock().expect("lock").push(key);
                async move { outcome }
            })
            .await
            .expect("collect");
        assert_eq!((deleted, failed), (2, 1));
        let mut attempted = attempted.into_inner().expect("unlock");
        attempted.sort();
        assert_eq!(
            attempted,
            vec![
                "gone-1".to_string(),
                "gone-2".to_string(),
                "stuck".to_string()
            ],
            "objects are attempted before rows go, and only for expired rows"
        );

        let mut remaining: Vec<String> = sqlx::query_scalar(
            "SELECT fil_one_key FROM company_blob_artifacts WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .expect("remaining keys");
        remaining.sort();
        assert_eq!(
            remaining,
            vec!["fresh".to_string(), "stuck".to_string()],
            "a failed object deletion must keep its pointer row for retry"
        );
        let receipts = reclamation_receipts(&pool, company_id, "artifacts").await;
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["deleted"]["company_blob_artifacts"], json!(2));
        assert_eq!(receipts[0]["deleted"]["object_deletions_failed"], json!(1));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn tick_honors_holds_actions_and_uncollectable_subjects(pool: PgPool) {
        let company_id = seed_company(&pool, "tick-fail-closed").await;
        seed_memory_entry(&pool, company_id, "stale", 60).await;

        // archive action: read-expires, never deletes.
        set_policy(
            &pool,
            company_id,
            "mem-archive",
            "memory",
            30,
            "archive",
            false,
        )
        .await;
        // delete on a receipt-pinned subject cannot even be written: the
        // capability constraint (20260804190000) rejects the promise at the
        // policy surface, so the collector's runs/governance skip arm is
        // defense in depth, not the only guard.
        for subject in ["runs", "governance_events"] {
            let rejected = sqlx::query(
                r#"INSERT INTO company_retention_policies
                     (company_id, policy_key, subject_type, retention_days, action)
                   VALUES ($1, $2 || '-delete', $2, 30, 'delete')"#,
            )
            .bind(company_id)
            .bind(subject)
            .execute(&pool)
            .await;
            assert!(
                rejected.is_err(),
                "a delete policy on {subject} must violate the capability constraint"
            );
        }
        // anonymize has no worker anywhere, so it is rejected outright.
        let rejected = sqlx::query(
            r#"INSERT INTO company_retention_policies
                 (company_id, policy_key, subject_type, retention_days, action)
               VALUES ($1, 'mem-anon', 'memory', 30, 'anonymize')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await;
        assert!(
            rejected.is_err(),
            "anonymize must be rejected until a worker exists"
        );
        // ...while archive (read-expiry, retained in place) stays writable there.
        set_policy(
            &pool,
            company_id,
            "runs-archive",
            "runs",
            30,
            "archive",
            false,
        )
        .await;
        retention_collector_tick(&pool).await.expect("tick");
        assert_eq!(
            stored_memory_titles(&pool, company_id).await,
            vec!["stale".to_string()],
            "an archive policy must not physically delete"
        );

        // delete policy under legal hold: blocked.
        set_policy(
            &pool,
            company_id,
            "mem-delete",
            "memory",
            30,
            "delete",
            false,
        )
        .await;
        set_policy(
            &pool, company_id, "mem-hold", "memory", 365, "archive", true,
        )
        .await;
        retention_collector_tick(&pool)
            .await
            .expect("tick under hold");
        assert_eq!(
            stored_memory_titles(&pool, company_id).await,
            vec!["stale".to_string()],
            "a legal hold must block the collector"
        );

        // hold lifted: the delete policy finally collects.
        set_policy(
            &pool, company_id, "mem-hold", "memory", 365, "archive", false,
        )
        .await;
        retention_collector_tick(&pool)
            .await
            .expect("tick after hold");
        assert!(
            stored_memory_titles(&pool, company_id).await.is_empty(),
            "lifting the hold lets the delete policy reclaim"
        );
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='retention_reclaimed' AND origin='system'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("receipts");
        assert_eq!(
            receipt_count, 1,
            "exactly the reclaiming tick wrote a receipt"
        );
    }
}
