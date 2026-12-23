//! Sentry consumes only the configured company's new finishes. Unlike the
//! OpenSearch view, a later score must not bill another copy of a trace.
use super::{
    plan_run_spans, run_execution_events::apply_embedded_receipt_projection,
    sentry::SentryExporter, AttrValue, ProjectedRun, RunExecutionEventRow, RunProjectionCursor,
    DEFAULT_INTERVAL_SECS, ENV_INTERVAL_SECS, RUN_BATCH_LIMIT,
};
use crate::company_os::work_package_governance::redact_secret_text;
use chrono::Utc;
use company_os_core::database::begin_read_only_tenant_transaction;
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct FinishedRun {
    #[sqlx(flatten)]
    run: ProjectedRun,
    conversation_id: Uuid,
    failure_class: Option<String>,
    reason_code: Option<String>,
}

async fn project(
    pool: &PgPool,
    exporter: &SentryExporter,
    cursor: &mut RunProjectionCursor,
) -> anyhow::Result<usize> {
    let mut tx = begin_read_only_tenant_transaction(pool, exporter.company_id).await?;
    let runs = sqlx::query_as::<_, FinishedRun>(
        r#"SELECT r.id, r.company_id, r.task_id, r.company_agent_id,
                  NULL::text AS agent_name, r.status, r.started_at, r.finished_at,
                  r.finished_at AS projection_updated_at, r.external_system,
                  COALESCE(r.task_id,
                      md5(r.company_id::text || ':' || NULLIF(btrim(r.native_session_id), ''))::uuid,
                      r.id) AS conversation_id,
                  f.failure_class, f.evidence->>'reason_code' AS reason_code,
                  v.verdict_state AS quality_verdict, v.mean_score AS quality_score,
                  v.eval_run_id AS quality_eval_run_id, v.scorer_version AS quality_scorer_version,
                  v.evaluated_at AS quality_evaluated_at, v.expires_at AS quality_expires_at
           FROM agent_runs r
           LEFT JOIN LATERAL (
               SELECT failure_class, evidence FROM run_failure_events
               WHERE company_id = r.company_id AND run_id = r.id AND source = 'run_terminal'
                 AND evidence->>'classifier' = 'terminal-v2'
               ORDER BY created_at DESC, id DESC LIMIT 1
           ) f ON TRUE
           LEFT JOIN LATERAL (
               SELECT q.verdict_state, q.eval_run_id, q.scorer_version, q.evaluated_at,
                      q.expires_at, e.mean_score::float8 AS mean_score
               FROM company_run_quality_verdicts q
               JOIN company_eval_runs e ON e.id = q.eval_run_id AND e.company_id = q.company_id
               WHERE q.company_id = r.company_id AND q.run_id = r.id
               ORDER BY q.recorded_at DESC, q.id DESC LIMIT 1
           ) v ON TRUE
           WHERE r.company_id = $1 AND r.finished_at IS NOT NULL
             AND (r.finished_at > $2 OR (r.finished_at = $2 AND r.id > $3::uuid))
           ORDER BY r.finished_at, r.id LIMIT $4"#,
    )
    .bind(exporter.company_id)
    .bind(cursor.updated_at)
    .bind(cursor.after_run_id)
    .bind(RUN_BATCH_LIMIT)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for item in &runs {
        let run = &item.run;
        let mut tx = begin_read_only_tenant_transaction(pool, exporter.company_id).await?;
        let mut events = sqlx::query_as::<_, RunExecutionEventRow>(
            "SELECT * FROM run_execution_events WHERE company_id=$1 AND run_id=$2 ORDER BY event_seq",
        )
        .bind(exporter.company_id)
        .bind(run.id)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        for event in &mut events {
            apply_embedded_receipt_projection(event);
        }
        let mut spans = plan_run_spans(run, &events);
        if let Some(root) = spans.first_mut() {
            super::push_str(
                &mut root.attributes,
                "hsm.failure_class",
                item.failure_class.as_deref(),
            );
            super::push_str(
                &mut root.attributes,
                "hsm.reason_code",
                item.reason_code.as_deref(),
            );
        }
        // Apply the Company OS structured secret detector before the narrower
        // Sentry wire allowlist, including on model and tool identifiers.
        for span in &mut spans {
            span.attributes.retain(|(_, value)| match value {
                AttrValue::Str(s) => redact_secret_text(s) == s.as_str(),
                _ => true,
            });
        }
        // The ledger remains authoritative. A rejected trace must not block
        // later runs or cause successful deliveries to be sent again.
        if let Err(error) = exporter
            .send(run.company_id, item.conversation_id, &spans, false)
            .await
        {
            tracing::warn!(%error, run_id = %run.id, "Sentry agent trace export failed");
        }
        *cursor = RunProjectionCursor::after_run(run);
    }
    Ok(runs.len())
}

pub(super) async fn run(pool: PgPool, exporter: SentryExporter) {
    let interval = std::env::var(ENV_INTERVAL_SECS)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(DEFAULT_INTERVAL_SECS);
    let mut cursor = RunProjectionCursor::from_timestamp(Utc::now());
    tracing::info!("Sentry agent tracing started for newly finished runs");
    loop {
        match project(&pool, &exporter, &mut cursor).await {
            Ok(n) if n == RUN_BATCH_LIMIT as usize => continue,
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "Sentry ledger poll failed"),
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
    }
}
