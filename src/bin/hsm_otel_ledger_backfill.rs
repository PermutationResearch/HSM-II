//! One-shot ledger -> OpenTelemetry span backfill.
//!
//! Projects every finished `agent_runs` row whose completion time or latest
//! quality-verdict recording time falls inside the lookback window into OTLP
//! spans (GenAI semantic conventions) and exits. Ids are deterministic, so
//! re-running over the same window is idempotent for the trace store.
//!
//!   HSM_OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:21890 \
//!   cargo run --bin hsm_otel_ledger_backfill --features otlp-telemetry -- --lookback-secs 2592000
//!
//! Connection: HSM_COMPANY_OS_READ_ONLY_DATABASE_URL, else
//! HSM_COMPANY_OS_DATABASE_URL, else DATABASE_URL. Read-only throughout.

use anyhow::Context as _;
use chrono::{Duration, Utc};
use company_os_core::database::{connect_read_only_tool, connect_runtime_tool};
use hyper_stigmergy::company_os::otel_projection::{self, export::LedgerSpanExporter};

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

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
        println!(
            "usage: hsm_otel_ledger_backfill [--lookback-secs N] [--dry-run] | --sentry-smoke"
        );
        println!("  --sentry-smoke      send one synthetic conversation to Sentry, without reading the database");
        println!(
            "  --lookback-secs N   project runs finished in the last N seconds (default 86400)"
        );
        println!("  --dry-run           plan spans and print counts; export nothing");
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--sentry-smoke") {
        anyhow::ensure!(args.len() == 2, "--sentry-smoke must be used alone");
        let exporter = otel_projection::sentry::SentryExporter::from_env()?;
        let id = exporter.smoke().await?;
        println!("Sentry accepted synthetic trace {}", id.simple());
        return Ok(());
    }
    let lookback_secs: i64 = arg_value(&args, "--lookback-secs")
        .map(|v| v.parse::<i64>())
        .transpose()
        .context("--lookback-secs must be an integer")?
        .unwrap_or(86_400);
    let dry_run = args.iter().any(|a| a == "--dry-run");

    // Each login may take only its own role, so the role follows the URL used.
    let pool = if let Ok(url) = std::env::var("HSM_COMPANY_OS_READ_ONLY_DATABASE_URL") {
        connect_read_only_tool(&url, 2).await
    } else {
        let url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .map_err(|_| {
                anyhow::anyhow!(
                    "set HSM_COMPANY_OS_READ_ONLY_DATABASE_URL (preferred), HSM_COMPANY_OS_DATABASE_URL, or DATABASE_URL"
                )
            })?;
        connect_runtime_tool(&url, 2).await
    }
    .context("connect to Company OS database")?;

    let since = Utc::now() - Duration::seconds(lookback_secs);
    let exporter = if dry_run {
        None
    } else {
        Some(LedgerSpanExporter::from_env().context("build OTLP exporter")?)
    };

    let mut cursor = otel_projection::RunProjectionCursor::from_timestamp(since);
    let mut runs_total = 0usize;
    let mut spans_total = 0usize;
    loop {
        let runs = otel_projection::list_finished_runs_since(&pool, &cursor, 200).await?;
        if runs.is_empty() {
            break;
        }
        for run in &runs {
            let events = otel_projection::list_all_run_events(&pool, run.id).await?;
            let plans = otel_projection::plan_run_spans(run, &events);
            tracing::info!(
                run_id = %run.id,
                status = %run.status,
                agent = plans[0].name.as_str(),
                spans = plans.len(),
                events = events.len(),
                "planned"
            );
            spans_total += plans.len();
            if let Some(exporter) = exporter.as_ref() {
                exporter.export(&plans);
            }
        }
        runs_total += runs.len();
        if let Some(last_run) = runs.last() {
            cursor = otel_projection::RunProjectionCursor::after_run(last_run);
        }
        if runs.len() < 200 {
            break;
        }
    }
    if let Some(exporter) = exporter.as_ref() {
        exporter.flush().context("flush OTLP spans")?;
    }
    println!(
        "{} {} run(s), {} span(s), window since {}",
        if dry_run { "planned" } else { "exported" },
        runs_total,
        spans_total,
        since.to_rfc3339()
    );
    Ok(())
}
