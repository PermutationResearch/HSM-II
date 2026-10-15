//! Audited owner backfill for the workflow-economics evidence ledgers
//! (hsm-scenario-lab-workflow-economics-6jr.11 enablement).
//!
//! Historical settled work predates the economics ledgers, so a lighthouse
//! baseline needs its lineage reconstructed once: hash-chained terminal
//! receipts, run events, and spend links derived from the real `tasks`,
//! `agent_runs`, and `spend_events` history. This is exactly the "explicit,
//! audited backfill path" the recorded_at hardening reserved for the table
//! owner: it must run under an owner/migration principal (the runtime role's
//! column-restricted grant cannot supply historical `recorded_at`).
//!
//! Guarantees:
//! - append-only and idempotent: deterministic idempotency keys, re-runs
//!   insert nothing new;
//! - honest: every event grounds to a real task/run/receipt so the
//!   source-guard and snapshot-grounding triggers accept it, superseded
//!   failures stay visible, and identity-unresolved spend is linked so the
//!   snapshot's quality counters expose it rather than omitting it;
//! - dry-run by default: the same code path runs in a transaction that is
//!   rolled back, so reported counts are exact.

use super::evidence::{
    canonical_spend_source_digest, materialize_evidence_snapshot, EvidenceSnapshotRequest,
    WorkflowEvidenceSnapshot,
};
use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct BackfillRequest {
    pub company_slug: String,
    pub workflow_key: String,
    pub workflow_version: String,
    pub workflow_title: String,
    /// SQL LIKE pattern selecting the recurring task family by title.
    pub title_like: String,
    pub cohort_key: String,
    pub reporting_currency: String,
    /// Maximum number of task rows processed in one committed transaction.
    pub batch_size: u32,
    /// Hard safety bound for one title-selected family.
    pub max_tasks: u32,
}

#[derive(Debug, Default)]
pub struct BackfillReport {
    pub company_id: Uuid,
    pub workflow_id: Uuid,
    pub tasks_settled: u64,
    pub tasks_skipped_no_success_run: u64,
    pub receipts_created: u64,
    pub events_created: u64,
    pub spend_links_created: u64,
    pub batches_committed: u64,
    pub applied: bool,
    pub snapshot: Option<WorkflowEvidenceSnapshot>,
}

struct SettledTask {
    task_id: Uuid,
    success_run_id: Uuid,
    success_started_at: DateTime<Utc>,
    success_finished_at: DateTime<Utc>,
}

/// Reconstructs economics lineage for one recurring settled-task family and,
/// when `apply` is true, materializes the replayable baseline snapshot.
pub async fn backfill_recurring_family(
    pool: &PgPool,
    request: &BackfillRequest,
    apply: bool,
) -> anyhow::Result<BackfillReport> {
    anyhow::ensure!(
        request.batch_size > 0,
        "batch_size must be greater than zero"
    );
    anyhow::ensure!(request.max_tasks > 0, "max_tasks must be greater than zero");
    anyhow::ensure!(
        request.batch_size <= request.max_tasks,
        "batch_size must not exceed max_tasks"
    );

    let mut report = BackfillReport::default();

    let company_id: Uuid = sqlx::query_scalar("SELECT id FROM companies WHERE slug=$1")
        .bind(&request.company_slug)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("company slug {:?} not found", request.company_slug))?;
    report.company_id = company_id;

    let family_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tasks WHERE company_id=$1 AND state='done' AND title LIKE $2",
    )
    .bind(company_id)
    .bind(&request.title_like)
    .fetch_one(pool)
    .await?;
    anyhow::ensure!(
        family_count <= i64::from(request.max_tasks),
        "title pattern matches {family_count} done tasks; max_tasks is {}",
        request.max_tasks
    );

    let mut workflow_id = None;
    let mut cursor: Option<Uuid> = None;
    let mut rows_seen = 0_u64;
    let mut settled = Vec::new();
    loop {
        let mut tx = pool.begin().await?;
        let current_workflow_id: Uuid = match sqlx::query_scalar(
            "SELECT id FROM company_workflow_states WHERE company_id=$1 AND workflow_key=$2",
        )
        .bind(company_id)
        .bind(&request.workflow_key)
        .fetch_optional(&mut *tx)
        .await?
        {
            Some(id) => id,
            None => {
                let id = workflow_id.unwrap_or_else(Uuid::new_v4);
                sqlx::query(
                    "INSERT INTO company_workflow_states(id,company_id,workflow_key,title) VALUES($1,$2,$3,$4)",
                )
                .bind(id)
                .bind(company_id)
                .bind(&request.workflow_key)
                .bind(&request.workflow_title)
                .execute(&mut *tx)
                .await?;
                id
            }
        };
        workflow_id = Some(current_workflow_id);
        report.workflow_id = current_workflow_id;

        // Keyset pagination keeps memory and lock duration bounded while the
        // stable UUID order makes an interrupted apply safely resumable.
        let rows = sqlx::query(
            r#"SELECT t.id AS task_id, run.id AS run_id, run.started_at, run.finished_at
                 FROM tasks t
                 LEFT JOIN LATERAL (
                    SELECT r.id, r.started_at, r.finished_at
                      FROM agent_runs r
                     WHERE r.company_id=t.company_id AND r.task_id=t.id
                       AND r.status='success' AND r.finished_at IS NOT NULL
                     ORDER BY r.finished_at DESC LIMIT 1
                 ) run ON TRUE
                WHERE t.company_id=$1 AND t.state='done' AND t.title LIKE $2
                  AND ($3::uuid IS NULL OR t.id > $3)
                ORDER BY t.id
                LIMIT $4"#,
        )
        .bind(company_id)
        .bind(&request.title_like)
        .bind(cursor)
        .bind(i64::from(request.batch_size))
        .fetch_all(&mut *tx)
        .await?;

        if rows.is_empty() {
            tx.rollback().await?;
            break;
        }
        rows_seen += rows.len() as u64;
        anyhow::ensure!(
            rows_seen <= u64::from(request.max_tasks),
            "title pattern exceeded max_tasks={} while the backfill was running; committed batches remain safely resumable",
            request.max_tasks
        );

        let mut batch_tasks = Vec::with_capacity(rows.len());
        for row in rows {
            cursor = Some(row.get("task_id"));
            let run_id: Option<Uuid> = row.get("run_id");
            match run_id {
                Some(success_run_id) => batch_tasks.push(SettledTask {
                    task_id: row.get("task_id"),
                    success_run_id,
                    success_started_at: row.get("started_at"),
                    success_finished_at: row.get("finished_at"),
                }),
                None => report.tasks_skipped_no_success_run += 1,
            }
        }
        report.tasks_settled += batch_tasks.len() as u64;
        settled.extend(batch_tasks.iter().map(|task| SettledTask {
            task_id: task.task_id,
            success_run_id: task.success_run_id,
            success_started_at: task.success_started_at,
            success_finished_at: task.success_finished_at,
        }));

        if batch_tasks.is_empty() {
            tx.rollback().await?;
            continue;
        }

        // Historical databases may predate the maintained head row. Repair it
        // before allocating this batch's first sequence, then hold the row lock
        // until commit so canonical settlement and concurrent resumptions
        // cannot interleave receipt chains.
        sync_receipt_head(&mut tx, company_id).await?;
        for task in &batch_tasks {
            backfill_one_task(
                &mut tx,
                company_id,
                current_workflow_id,
                request,
                task,
                &mut report,
            )
            .await?;
        }

        if apply {
            tx.commit().await?;
            report.batches_committed += 1;
        } else {
            tx.rollback().await?;
        }
    }

    anyhow::ensure!(
        report.tasks_settled > 0,
        "no settled tasks with a finished success run match {:?}",
        request.title_like
    );
    if !apply {
        report.applied = false;
        return Ok(report);
    }
    report.applied = true;

    let (window_start, window_end): (DateTime<Utc>, DateTime<Utc>) = (
        settled
            .iter()
            .map(|t| t.success_started_at)
            .min()
            .expect("non-empty")
            - Duration::hours(1),
        settled
            .iter()
            .map(|t| t.success_finished_at)
            .max()
            .expect("non-empty")
            + Duration::hours(1),
    );
    let snapshot = materialize_evidence_snapshot(
        pool,
        &EvidenceSnapshotRequest {
            company_id,
            workflow_key: request.workflow_key.clone(),
            workflow_version: request.workflow_version.clone(),
            starts_at: window_start,
            ends_at: window_end,
            as_of: Utc::now(),
            cohort_key: request.cohort_key.clone(),
            reporting_currency: request.reporting_currency.clone(),
        },
    )
    .await?;
    report.snapshot = Some(snapshot);
    Ok(report)
}

async fn sync_receipt_head(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO company_terminal_receipt_heads(company_id) VALUES ($1) ON CONFLICT (company_id) DO NOTHING",
    )
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"UPDATE company_terminal_receipt_heads head
              SET last_sequence=latest.sequence,
                  last_receipt_hash=latest.receipt_hash,
                  updated_at=clock_timestamp()
             FROM (
                 SELECT sequence, receipt_hash
                   FROM company_terminal_receipts
                  WHERE company_id=$1
                  ORDER BY sequence DESC LIMIT 1
             ) latest
            WHERE head.company_id=$1 AND latest.sequence > head.last_sequence"#,
    )
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn backfill_one_task(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    workflow_id: Uuid,
    request: &BackfillRequest,
    task: &SettledTask,
    report: &mut BackfillReport,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO company_terminal_receipt_heads(company_id) VALUES ($1) ON CONFLICT (company_id) DO NOTHING",
    )
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    let (head_sequence, previous_hash): (i64, String) = sqlx::query_as(
        "SELECT last_sequence, last_receipt_hash FROM company_terminal_receipt_heads WHERE company_id=$1 FOR UPDATE",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;

    // Hash-chained terminal receipt for the definitive success, unless one
    // already exists for this settlement (idempotent re-run). This check runs
    // after the receipt-head lock so concurrent resumptions cannot both decide
    // to allocate a receipt for the same semantic identity.
    let existing: Option<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, receipt_hash FROM company_terminal_receipts
            WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND terminal_generation=1"#,
    )
    .bind(company_id)
    .bind(task.task_id)
    .bind(task.success_run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (receipt_id, receipt_hash) = match existing {
        Some(found) => found,
        None => {
            let sequence = head_sequence + 1;
            let receipt_id = Uuid::new_v4();
            let receipt_hash: String = sqlx::query_scalar(
                r#"SELECT company_terminal_receipt_hash(
                       $1,$2,$3,$4,$5,1,'done','terminal_settled',$6,
                       jsonb_build_object('backfill','workflow_economics_lighthouse'))"#,
            )
            .bind(receipt_id)
            .bind(company_id)
            .bind(sequence)
            .bind(task.task_id)
            .bind(task.success_run_id)
            .bind(&previous_hash)
            .fetch_one(&mut **tx)
            .await?;
            sqlx::query(
                r#"INSERT INTO company_terminal_receipts(
                       id,company_id,sequence,task_id,run_id,terminal_generation,
                       terminal_state,receipt_kind,previous_hash,receipt_hash,payload,created_at)
                   VALUES($1,$2,$3,$4,$5,1,'done','terminal_settled',$6,$7,
                          jsonb_build_object('backfill','workflow_economics_lighthouse'),$8)"#,
            )
            .bind(receipt_id)
            .bind(company_id)
            .bind(sequence)
            .bind(task.task_id)
            .bind(task.success_run_id)
            .bind(&previous_hash)
            .bind(&receipt_hash)
            .bind(task.success_finished_at)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "UPDATE company_terminal_receipt_heads SET last_sequence=$2, last_receipt_hash=$3, updated_at=clock_timestamp() WHERE company_id=$1",
            )
            .bind(company_id)
            .bind(sequence)
            .bind(&receipt_hash)
            .execute(&mut **tx)
            .await?;
            report.receipts_created += 1;
            (receipt_id, receipt_hash)
        }
    };

    // Attempt lineage for every run of the task; failure terminals only for
    // error runs that finished before the definitive success, so the latest
    // terminal outcome stays the settlement the task ledger records.
    let runs = sqlx::query(
        r#"SELECT id, status, started_at, finished_at FROM agent_runs
            WHERE company_id=$1 AND task_id=$2 AND started_at IS NOT NULL
            ORDER BY started_at"#,
    )
    .bind(company_id)
    .bind(task.task_id)
    .fetch_all(&mut **tx)
    .await?;
    for run in &runs {
        let run_id: Uuid = run.get("id");
        let status: String = run.get("status");
        let started_at: DateTime<Utc> = run.get("started_at");
        let finished_at: Option<DateTime<Utc>> = run.get("finished_at");
        for (kind, at) in [("admitted", started_at), ("attempt_started", started_at)] {
            report.events_created += insert_event(
                tx,
                company_id,
                workflow_id,
                request,
                task.task_id,
                run_id,
                kind,
                None,
                "agent_runs",
                run_id,
                "backfilled-from-agent-runs",
                at,
            )
            .await?;
        }
        if status == "error" {
            if let Some(finished) = finished_at {
                if finished < task.success_finished_at {
                    report.events_created += insert_event(
                        tx,
                        company_id,
                        workflow_id,
                        request,
                        task.task_id,
                        run_id,
                        "terminal_failure",
                        Some("error"),
                        "agent_runs",
                        run_id,
                        "backfilled-from-agent-runs",
                        finished,
                    )
                    .await?;
                }
            }
        }
    }
    let terminal_event_inserted = insert_event(
        tx,
        company_id,
        workflow_id,
        request,
        task.task_id,
        task.success_run_id,
        "terminal_success",
        Some("settled_success"),
        "company_terminal_receipts",
        receipt_id,
        &receipt_hash,
        task.success_finished_at,
    )
    .await?;
    report.events_created += terminal_event_inserted;

    let terminal_event_id: Uuid = sqlx::query_scalar(
        r#"SELECT id FROM company_workflow_economics_run_events
            WHERE company_id=$1 AND task_id=$2 AND run_id=$3
              AND event_kind='terminal_success' AND terminal_generation=1"#,
    )
    .bind(company_id)
    .bind(task.task_id)
    .bind(task.success_run_id)
    .fetch_one(&mut **tx)
    .await?;

    // Link the task's spend so identity-unresolved or mixed-unit rows surface
    // in the snapshot's quality counters instead of silently vanishing. The
    // canonical digest is Rust-only, so each link is computed row by row.
    let spend_rows = sqlx::query(
        r#"SELECT id, task_id, company_agent_id, kind, amount, unit, created_at
             FROM spend_events WHERE company_id=$1 AND task_id=$2"#,
    )
    .bind(company_id)
    .bind(task.task_id)
    .fetch_all(&mut **tx)
    .await?;
    for spend in &spend_rows {
        let spend_id: Uuid = spend.get("id");
        let kind: String = spend.get("kind");
        // Same representation the snapshot reader recomputes with (BigDecimal
        // to_string), so link digests verify instead of tripping the
        // source_digest_mismatch exclusion on scale differences.
        let amount = spend
            .get::<sqlx::types::BigDecimal, _>("amount")
            .to_string();
        let unit: String = spend.get("unit");
        let digest = canonical_spend_source_digest(
            company_id,
            spend_id,
            spend.get::<Option<Uuid>, _>("task_id"),
            spend.get::<Option<Uuid>, _>("company_agent_id"),
            &kind,
            &amount,
            &unit,
            spend.get::<DateTime<Utc>, _>("created_at"),
        );
        let inserted = sqlx::query(
            r#"INSERT INTO company_workflow_economics_spend_links(
                   company_id,run_event_id,spend_event_id,source_digest,
                   idempotency_key,occurred_at,recorded_at)
               VALUES($1,$2,$3,$4,$5,$6,$6)
               ON CONFLICT (company_id,idempotency_key) DO NOTHING"#,
        )
        .bind(company_id)
        .bind(terminal_event_id)
        .bind(spend_id)
        .bind(digest)
        .bind(format!("backfill-spend:{spend_id}"))
        .bind(spend.get::<DateTime<Utc>, _>("created_at"))
        .execute(&mut **tx)
        .await?;
        report.spend_links_created += inserted.rows_affected();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_event(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    workflow_id: Uuid,
    request: &BackfillRequest,
    task_id: Uuid,
    run_id: Uuid,
    kind: &str,
    outcome_code: Option<&str>,
    source_table: &str,
    source_id: Uuid,
    source_digest: &str,
    occurred_at: DateTime<Utc>,
) -> anyhow::Result<u64> {
    // agent_runs-sourced events carry a deterministic digest of the run row
    // reference: the run row itself is the source of truth and the source
    // guard validates it directly, but the digest still identifies the source.
    let digest = if source_table == "company_terminal_receipts" {
        source_digest.to_string()
    } else {
        format!(
            "{:x}",
            Sha256::digest(format!("{source_table}:{source_id}:{source_digest}").as_bytes())
        )
    };
    let inserted = sqlx::query(
        r#"INSERT INTO company_workflow_economics_run_events(
               company_id,workflow_id,workflow_version,task_id,run_id,
               terminal_generation,event_kind,outcome_code,source_table,
               source_id,source_digest,idempotency_key,occurred_at,recorded_at)
           VALUES($1,$2,$3,$4,$5,1,$6,$7,$8,$9,$10,$11,$12,$12)
           ON CONFLICT (company_id,idempotency_key) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(workflow_id)
    .bind(&request.workflow_version)
    .bind(task_id)
    .bind(run_id)
    .bind(kind)
    .bind(outcome_code)
    .bind(source_table)
    .bind(source_id)
    .bind(digest)
    .bind(format!("backfill:{run_id}:{kind}"))
    .bind(occurred_at)
    .execute(&mut **tx)
    .await?;
    Ok(inserted.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    async fn seed_history(pool: &PgPool) -> (Uuid, String) {
        let slug = format!("backfill-{}", Uuid::new_v4());
        let company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Backfill Co') RETURNING id",
        )
        .bind(&slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let agent: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name) VALUES($1,'perf-analyst') RETURNING id",
        )
        .bind(company)
        .fetch_one(pool)
        .await
        .unwrap();
        let base = Utc::now() - Duration::days(30);
        // Three settled family tasks; the second has a failed attempt before
        // its success; one family task is done but has no success run; one
        // unrelated task must be ignored.
        for (index, with_failure) in [(0_i64, false), (1, true), (2, false)] {
            let task: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,$2,'done',$3) RETURNING id",
            )
            .bind(company)
            .bind(format!("meta-harness eval · perf-analyst · {index:02}"))
            .bind(10 + index)
            .fetch_one(pool)
            .await
            .unwrap();
            let at = base + Duration::days(index);
            if with_failure {
                sqlx::query(
                    r#"INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,started_at,finished_at)
                       VALUES($1,$2,$3,'error',$4,$5)"#,
                )
                .bind(company)
                .bind(task)
                .bind(agent)
                .bind(at)
                .bind(at + Duration::minutes(5))
                .execute(pool)
                .await
                .unwrap();
            }
            sqlx::query(
                r#"INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,started_at,finished_at)
                   VALUES($1,$2,$3,'success',$4,$5)"#,
            )
            .bind(company)
            .bind(task)
            .bind(agent)
            .bind(at + Duration::minutes(10))
            .bind(at + Duration::minutes(20))
            .execute(pool)
            .await
            .unwrap();
            // Historical text-only spend stays identity-unresolved on purpose.
            sqlx::query(
                r#"INSERT INTO spend_events(company_id,task_id,agent_ref,kind,amount,unit,created_at)
                   VALUES($1,$2,'perf-analyst','llm_output_tokens','0.0000','usd',$3)"#,
            )
            .bind(company)
            .bind(task)
            .bind(at + Duration::minutes(15))
            .execute(pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'meta-harness eval · perf-analyst · no-run','done',20)",
        )
        .bind(company)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'unrelated work','done',21)",
        )
        .bind(company)
        .execute(pool)
        .await
        .unwrap();
        (company, slug)
    }

    fn request(slug: &str) -> BackfillRequest {
        BackfillRequest {
            company_slug: slug.to_string(),
            workflow_key: "meta_harness_eval_perf_analyst".into(),
            workflow_version: "v1".into(),
            workflow_title: "Meta-harness eval · perf-analyst".into(),
            title_like: "meta-harness eval · perf-analyst%".into(),
            cohort_key: "completed".into(),
            reporting_currency: "USD".into(),
            batch_size: 2,
            max_tasks: 10,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn backfill_reconstructs_grounded_lineage_idempotently(pool: PgPool) {
        let (company, slug) = seed_history(&pool).await;

        // Dry-run reports exact counts and writes nothing.
        let dry = backfill_recurring_family(&pool, &request(&slug), false)
            .await
            .unwrap();
        assert_eq!(dry.tasks_settled, 3);
        assert_eq!(dry.tasks_skipped_no_success_run, 1);
        assert_eq!(dry.receipts_created, 3);
        // 3 tasks × (admitted+attempt_started) per run: task 1 has 2 runs.
        // Events: 4 runs × 2 + 1 terminal_failure + 3 terminal_success = 12.
        assert_eq!(dry.events_created, 12);
        assert_eq!(dry.spend_links_created, 3);
        assert_eq!(dry.batches_committed, 0);
        assert!(!dry.applied);
        let persisted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_workflow_economics_run_events WHERE company_id=$1",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(persisted, 0, "dry-run must not persist");

        // Apply: the grounding + source-guard triggers accept every row and
        // the baseline snapshot materializes with honest counts.
        let applied = backfill_recurring_family(&pool, &request(&slug), true)
            .await
            .unwrap();
        assert!(applied.applied);
        assert_eq!(applied.receipts_created, 3);
        assert_eq!(applied.events_created, 12);
        assert_eq!(applied.batches_committed, 2);
        let snapshot = applied.snapshot.expect("baseline snapshot");
        assert_eq!(snapshot.evidence.successful_runs, 3);
        assert_eq!(snapshot.evidence.terminal_runs, 3);
        assert_eq!(snapshot.evidence.attempted_runs, 4);
        // The pre-success failure is a superseded terminal on its task's
        // generation: the definitive outcome stays success (failed_runs 0),
        // while the failed run itself counts as an attempt that never became
        // the definitive terminal (censored 1).
        assert_eq!(snapshot.evidence.censored_runs, 1);
        assert_eq!(snapshot.evidence.failed_runs, 0);
        // Identity-unresolved historical spend is excluded into the quality
        // counters, not silently dropped and not accepted.
        assert!(snapshot.evidence.spend.is_empty());
        assert_eq!(snapshot.quality.unresolved_spend_count, 3);
        assert!(snapshot.has_valid_digests());

        // The receipt head ledger continues from the backfilled chain.
        let (head_sequence,): (i64,) = sqlx::query_as(
            "SELECT last_sequence FROM company_terminal_receipt_heads WHERE company_id=$1",
        )
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(head_sequence, 3);

        // Idempotent: a second apply inserts nothing, and the re-materialized
        // snapshot (new as-of, so a new request digest) carries identical
        // evidence content.
        let again = backfill_recurring_family(&pool, &request(&slug), true)
            .await
            .unwrap();
        assert_eq!(again.receipts_created, 0);
        assert_eq!(again.events_created, 0);
        assert_eq!(again.spend_links_created, 0);
        let replay = again.snapshot.expect("replayed snapshot");
        assert_eq!(replay.evidence, snapshot.evidence);
        assert_eq!(replay.quality, snapshot.quality);
    }
}
