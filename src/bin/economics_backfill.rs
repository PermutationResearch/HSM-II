//! Audited owner backfill for workflow-economics lighthouse baselines
//! (hsm-scenario-lab-workflow-economics-6jr.11).
//!
//! Dry-run by default; pass --apply to write. Must run under an owner or
//! migration principal: the runtime role's column-restricted grants cannot
//! supply the historical recorded_at this reconstruction requires.
//!
//! Usage:
//!   economics_backfill --company <slug> --workflow-key <key> \
//!       --title-like '<sql like pattern>' [--workflow-version v1] \
//!       [--workflow-title '<title>'] [--batch-size 100] [--max-tasks 10000] [--apply]
//!
//! Connection: HSM_COMPANY_OS_MIGRATION_DATABASE_URL if set, else DATABASE_URL.

use hyper_stigmergy::company_os::workflow_economics::backfill::{
    backfill_recurring_family, BackfillRequest,
};

fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args();
    while let Some(current) = args.next() {
        if current == name {
            return args.next();
        }
    }
    None
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let apply = std::env::args().any(|a| a == "--apply");
    let request = BackfillRequest {
        company_slug: arg("--company")
            .ok_or_else(|| anyhow::anyhow!("--company <slug> is required"))?,
        workflow_key: arg("--workflow-key")
            .ok_or_else(|| anyhow::anyhow!("--workflow-key <key> is required"))?,
        workflow_version: arg("--workflow-version").unwrap_or_else(|| "v1".into()),
        workflow_title: arg("--workflow-title")
            .unwrap_or_else(|| "Backfilled recurring workflow".into()),
        title_like: arg("--title-like")
            .ok_or_else(|| anyhow::anyhow!("--title-like '<pattern>' is required"))?,
        cohort_key: arg("--cohort").unwrap_or_else(|| "completed".into()),
        reporting_currency: arg("--currency").unwrap_or_else(|| "USD".into()),
        batch_size: arg("--batch-size")
            .map(|value| value.parse())
            .transpose()?
            .unwrap_or(100),
        max_tasks: arg("--max-tasks")
            .map(|value| value.parse())
            .transpose()?
            .unwrap_or(10_000),
    };

    let url = std::env::var("HSM_COMPANY_OS_MIGRATION_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .map_err(|_| {
            anyhow::anyhow!("set HSM_COMPANY_OS_MIGRATION_DATABASE_URL (preferred) or DATABASE_URL")
        })?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await?;

    let report = backfill_recurring_family(&pool, &request, apply).await?;
    println!(
        "{} company={} workflow={} settled_tasks={} skipped_no_success_run={} batches_committed={} receipts+{} events+{} spend_links+{}",
        if report.applied {
            "APPLIED"
        } else {
            "DRY-RUN (pass --apply to write)"
        },
        report.company_id,
        report.workflow_id,
        report.tasks_settled,
        report.tasks_skipped_no_success_run,
        report.batches_committed,
        report.receipts_created,
        report.events_created,
        report.spend_links_created,
    );
    if let Some(snapshot) = &report.snapshot {
        println!(
            "baseline snapshot {} as_of={} evidence_digest={} attempted={} successful={} censored={} spend_accepted={} unresolved_spend={}",
            snapshot.snapshot_id,
            snapshot.as_of,
            snapshot.evidence_digest,
            snapshot.evidence.attempted_runs,
            snapshot.evidence.successful_runs,
            snapshot.evidence.censored_runs,
            snapshot.evidence.spend.len(),
            snapshot.quality.unresolved_spend_count,
        );
    }
    Ok(())
}
