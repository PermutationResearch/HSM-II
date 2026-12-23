# Company OS agent traces in Sentry

Company OS projects newly finished agent runs from PostgreSQL into Sentry Agents. Each run has one `invoke_agent` span. Recorded model turns and tool calls become `chat` and `execute_tool` children. A desktop turn can represent several underlying provider calls. A run with no execution events still gets a root span.

## Enable one company

Set the following values in the runtime environment or the checkout's ignored `.env`. Use the public HTTPS project DSN from Sentry's Client Keys page and the company UUID that owns the ledger. Keep the DSN out of Git.

```dotenv
HSM_SENTRY_AGENT_TRACING=1
HSM_SENTRY_COMPANY_ID=<company UUID>
HSM_SENTRY_DSN=<public Sentry SaaS project DSN>
```

Use one exporter per company. On the next source launch, `bash scripts/company-os-up.sh` includes the `otlp-telemetry` feature when tracing is enabled. The desktop source launcher includes it in fresh builds. An installed or pinned runtime needs a rebuilt console with that feature and a restart. Reopening a window attached to an older running server will reuse it. Look for `Sentry agent tracing started for newly finished runs` in the server log.

The exporter uses the runtime pool and read-only transactions scoped to the configured tenant. It works independently of [OpenSearch](OPENSEARCH_AGENT_TRACES.md). Leave the OpenSearch switch off unless you also want that destination. Set `HSM_SENTRY_AGENT_TRACING=0` and restart to stop future exports.

## Verify the destination

With the company UUID and DSN **exported in the shell**, run this once from the repository root. The standalone tool does not load the app's environment files.

```bash
bash scripts/cargo-reliable.sh run --locked --features otlp-telemetry \
  --bin hsm_otel_ledger_backfill -- --sentry-smoke
```

This sends four synthetic spans and never opens PostgreSQL. HTTP acceptance confirms delivery to the ingestion endpoint. Confirm indexing separately in Sentry Explore by searching for the printed trace ID. In Agents, expect one conversation, two model calls, one tool and five synthetic tokens. After a real run finishes, confirm its `hsm.run_id` appears with `hsm.synthetic` set to false.

## Review regressions

1. In Explore, select the project, filter to service `company-os` and exclude synthetic traffic. Count root spans by `hsm.run_status`. Track `hsm.missing_execution_events` separately, since missing evidence makes tool and latency comparisons incomplete.
2. Group failed roots by `hsm.failure_class` and `hsm.reason_code` when present. These come from terminal classifications marked `terminal-v2`. On a failed chat span, the code describes that turn only. Check the final run status before counting a failed attempt as a failed run.
3. Compare p95 chat duration, per-call token usage and reported cost by model. Group tool failures by `gen_ai.tool.name`. A tool observed only in a desktop summary has unknown timing and outcome. Exclude these from measured tool success and latency.
4. Look up the original run locally by `hsm.run_id`. The trace ID is the run UUID without hyphens. Conversations group by task, then by a company-scoped hash of the native session, then by run. Reproduce confirmed regressions with synthetic inputs in the [E2B pilot](E2B_REGRESSION.md).

The exporter sends operational identifiers, status, timing, failure labels, counts, usage, and quality scores available at export. It omits prompts, replies, tool arguments and results, raw errors and agent display names. It polls every 15 seconds by default (`HSM_OTEL_LEDGER_PROJECTION_INTERVAL_SECS`). Delivery is best effort. Runs completed while the exporter was offline, late verdicts and rejected exports are not replayed. The Company OS ledger remains authoritative. Check logs for `Sentry ledger poll failed` and `Sentry agent trace export failed` when investigating gaps.
