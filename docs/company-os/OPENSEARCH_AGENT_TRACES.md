# OpenSearch Agent Traces for Company OS

Company OS keeps its authoritative record of agent work in Postgres
(`agent_runs`, `run_execution_events`, receipts, governance events). This
integration projects that ledger into OpenTelemetry spans tagged with the
GenAI semantic conventions and ships them to an OpenSearch stack, so
operators get fleet-level views the console does not try to be: P50/P99
latency, token totals, ad hoc PPL queries over every span field, and
Agent / LLM / Tool span trees per run.

The ledger stays the source of truth. OpenSearch is a lossy, rebuildable view.
Company OS reads it only through the tenant-scoped trace-query route and never
treats projection rows as authoritative receipts.

## What is exported

One trace per finished run, trace id = run id.

| Span | Source rows | `gen_ai.operation.name` | Key attributes |
|------|-------------|--------------------------|----------------|
| root `invoke_agent <agent>` | `agent_runs` + `company_agents.name` + latest attributable quality verdict | `invoke_agent` | `gen_ai.agent.name`, `gen_ai.agent.id`, `gen_ai.conversation.id` (task id), `hsm.company_id`, `hsm.run_id`, `hsm.run_status`, `hsm.error_code`, `eval.verdict`, `eval.score`, `eval.run.id`, `eval.scorer.version`, `eval.evaluated_at`, `eval.expires_at` |
| `chat <model>` | `model_call_completed` / `model_call_failed` | `chat` | `gen_ai.request.model`, `gen_ai.response.model`, `gen_ai.provider.name`, `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, `hsm.usage.cost_usd`, `hsm.model_source`, `hsm.lane` |
| `execute_tool <tool>` | `tool_start` paired with `tool_complete` / `tool_error` by `call_id` | `execute_tool` | `gen_ai.tool.name`, `gen_ai.tool.call.id`, `hsm.tool.success`, `hsm.tool.output_len` |

Rules that bind the exporter (`src/company_os/otel_projection.rs`):

- Attributes come from an allowlist of scalar ledger columns. Raw payloads
  (prompts, tool input, outputs) are never exported. The only free text is a
  tool error message, passed through `redact_text` and truncated.
- Span ids derive from `(run_id, event_seq)`. Re-projecting a run yields the
  same ids, so restarts and backfills do not duplicate traces.
- `company_id` is a span attribute. This is deliberate and differs from the
  Prometheus metrics, where it is excluded for cardinality; a trace store
  handles it, and tenant filtering in OpenSearch keys on it.
- A `tool_start` with no completion still becomes a span, ending with the
  run and flagged `tool_start without tool_complete`.
- Runs that fail or are cancelled mark the root span errored with the
  ledger's `error_code`.
- The newest `company_run_quality_verdicts` row joined to its
  `company_eval_runs` provenance is projected onto the root span. Missing or
  expired verdicts remain visible as evidence; they are never treated as a
  promotion decision by OpenSearch. The projector watermark uses the later of
  run completion and verdict recording time, so a verdict written after a run
  finished deterministically refreshes that trace.

## Run it

1. Start the overlay (local-dev posture: security plugin disabled, every
   port on loopback), then install the span index template:

   ```bash
   docker compose -f docker-compose.observability.yml up -d
   ```

   ```bash
   bash scripts/observability-opensearch-bootstrap.sh
   ```

   The bootstrap matters: Data Prepper's stock `trace-analytics-raw` template
   maps every `resource.attributes.*` value as keyword, which rejects
   OTel-format documents ("failed to parse", 400) because dotted attribute
   keys expand into objects. The Company OS template maps only string leaves
   as keyword. Run it before the first span arrives; if Data Prepper started
   first, restart it after the bootstrap so its sink re-initializes.

   With the packaged stack: add `-f docker-compose.company-os.yml` in front
   and set `HSM_OTEL_LEDGER_PROJECTION=1` in `.env`.

2. Run Company OS with the feature and the flag. The projector polls the
   ledger every 15 s and exports newly finished runs:

   ```bash
   HSM_OTEL_LEDGER_PROJECTION=1 \
   HSM_OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:21890 \
   cargo run --bin hsm_console --features otlp-telemetry
   ```

   A binary built without `otlp-telemetry` logs a warning and runs normally.
   `scripts/company-os-up.sh` adds the feature to its Cargo build whenever
   `HSM_OTEL_LEDGER_PROJECTION=1`, so the launcher path needs only the two
   variables above.

3. Backfill history (idempotent):

   ```bash
   HSM_OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:21890 \
   cargo run --bin hsm_otel_ledger_backfill --features otlp-telemetry -- --lookback-secs 2592000
   ```

   `--dry-run` plans and counts without exporting.

4. Open Company Console at `/workspace/trace` for the five-second flight-recorder
   refresh, expandable span sequences, and tenant-scoped trace debugger. The
   projector emits finished runs, so "live" here means newly completed runs
   appear on the next projection/poll cycle; in-progress spans are not yet part
   of this projection.

5. Set up Dashboards once per install:

   ```bash
   bash scripts/observability-dashboards-bootstrap.sh
   ```

   Idempotent. Creates the Observability workspace, a no-auth data source
   for the local cluster associated with it, the traces dataset over
   `otel-v1-apm-span*` with `endTime` as the time field, and sets both as
   the workspace defaults through the workspace-scoped settings API (the
   workspace update API rejects `uiSettings`). Then open Agent monitoring,
   Traces, in the printed workspace URL. Agent/LLM/Tool kinds derive from
   `attributes.gen_ai.operation.name`.

   Verified 2026-09-15 on OpenSearch 3.8.0 / Dashboards 3.8.0 / Data Prepper
   2.16.0 with a 30-day backfill: 273 traces, 354 spans, zero bulk errors.

Environment:

| Variable | Default | Meaning |
|----------|---------|---------|
| `HSM_OTEL_LEDGER_PROJECTION` | `0` | `1` starts the background projector in `hsm_console` |
| `HSM_OTEL_EXPORTER_OTLP_ENDPOINT` | `http://localhost:21890` | Data Prepper OTLP gRPC endpoint |
| `HSM_OTEL_SERVICE_NAME` | `company-os` | `service.name` resource attribute |
| `HSM_OTEL_LEDGER_PROJECTION_INTERVAL_SECS` | `15` | Poll interval |
| `HSM_OTEL_LEDGER_PROJECTION_LOOKBACK_SECS` | `3600` | First-poll window after start |
| `HSM_OPENSEARCH_QUERY_URL` | unset (`http://opensearch:9200` in packaged Compose) | OpenSearch origin used only by the Company OS trace-query route |
| `HSM_OPENSEARCH_QUERY_USERNAME` | unset | Optional basic-auth username |
| `HSM_OPENSEARCH_QUERY_PASSWORD` | unset | Optional basic-auth password |
| `HSM_OPENSEARCH_QUERY_BEARER_TOKEN` | unset | Optional bearer token; takes precedence over basic auth when non-empty |

## Pieces

- `docker-compose.observability.yml`: OpenSearch, Dashboards, Data Prepper.
- `config/observability/data-prepper/pipelines.yaml`: `otel_trace_source`
  (plain gRPC on 21890, `output_format: otel` so field names stay
  `attributes.gen_ai.*`), `otel_traces` and `service_map` processors, sinks
  `trace-analytics-raw` and `trace-analytics-service-map`.
- `config/observability/opensearch/otel-span-index-template.json`,
  `config/observability/opensearch/otel-span-eval-mapping.json`, and
  `scripts/observability-opensearch-bootstrap.sh`: the span index template
  that makes the OTel format indexable, explicit `eval.*` fields so quality
  queries work before the first scored run, plus alias/index creation.
- `config/observability/opensearch-dashboards/opensearch_dashboards.yml`:
  the feature flags the Agent Traces view needs.
- `src/company_os/otel_projection.rs`: planner (pure, unit-tested), ledger
  readers, exporter and loop (feature `otlp-telemetry`).
- `src/company_os/trace_query.rs`: authenticated company boundary, read-only
  PPL allowlist, tenant-filter injection, row limit, response cap, and JDBC row
  normalization.
- `src/bin/hsm_otel_ledger_backfill.rs`: one-shot backfill.
- `src/otel.rs`: the pre-existing `tracing`-layer OTLP export now uses the
  batch exporter. It is a separate, log-derived path and is not what the
  Agent Traces view keys on.
- `web/company-console/app/workspace/trace`: operator table and chat-shaped
  trace investigation surface.
- `company_os_trace_query`: MCP tool for asking fleet questions from a chat
  client, then pivoting a returned run id to `company_os_why` or
  `company_os_timeline` for authoritative ledger evidence.
- `scripts/observability-dashboards-bootstrap.sh`: workspace, data source,
  dataset and defaults for the Agent Traces view.

## Tenant-scoped query API

The Console and MCP tool call:

```text
POST /api/company/companies/{company_id}/traces/query
```

with a body such as:

```json
{
  "statement": "source=otel-v1-apm-span-* | where `attributes.hsm.run_status` = 'error' | sort - endTime",
  "limit": 100
}
```

The server requires a company read principal, verifies the company, accepts only
the `otel-v1-apm-span-*` source and a read-only PPL operator allowlist, injects
the authenticated `attributes.hsm.company_id` filter before the caller's
pipeline, appends a maximum `head 200`, refuses redirects, and caps the upstream
response at 2 MiB. The POST is semantically read-only; the statement is carried
in the body so it does not leak through URL logs.

## PPL cookbook (verified against the live index, 2026-09-15)

Run these from Dashboards (Observability, PPL), the Company Console trace
debugger, `company_os_trace_query`, or the tenant-scoped API above. Direct
`POST /_plugins/_ppl` is suitable only for the loopback local-development stack
because it bypasses Company OS principal and tenant enforcement.
Shape borrowed from the OpenSearch `os-agent-observability-evals` tutorial,
field names adapted to the Company OS projection.

Traces that talked to a model but never ran a tool (the "confidently wrong" shape):

```text
source=otel-v1-apm-span-* | stats count(eval(`attributes.gen_ai.operation.name`='chat')) as chats, count(eval(`attributes.gen_ai.operation.name`='execute_tool')) as tools by traceId | where chats >= 1 AND tools = 0
```

Run outcome and mean duration per status:

```text
source=otel-v1-apm-span-* | where `attributes.gen_ai.operation.name` = 'invoke_agent' | stats count() as runs, avg(durationInNanos) as avg_ns by `attributes.hsm.run_status`
```

Model calls by model and provider:

```text
source=otel-v1-apm-span-* | where `attributes.gen_ai.operation.name` = 'chat' | stats count() as calls by `attributes.gen_ai.request.model`, `attributes.gen_ai.provider.name` | sort - calls
```

Note: arithmetic inside `stats` (for example `avg(x)/1000000000`) is rejected
by the PPL parser; divide in the client.

## What the three classic agent failures look like here

| Failure | Signal in OpenSearch | Status today |
|---------|----------------------|--------------|
| Confidently wrong (answered from the model, never called the tool) | trace has `chat` spans and no `execute_tool` span; root `hsm.child_span_count` | Real for the native worker lane, which persists `tool_start`/`tool_complete`. Desktop and broker lanes write turn receipts only, so the signal is absent for them. |
| Silently degraded (prompt or model change drops quality, error rate flat) | not a trace signal; the eval pack pass rate and the pinned regression eval on promotion | Enforced at promotion time. Continuous production scoring is not built. |
| Off the golden path (right answer, extra loop, double the tokens) | `execute_tool` sequence per trace; `gen_ai.usage.*` and `hsm.usage.total_tokens` | Gateway caps bound the damage. Token counts are exported only when the lane records them; desktop turn receipts carry none, and sampled terminal receipts had null usage. |

The fix that closes all three is in the ledger, not in OpenSearch: every lane must
persist tool events and token usage to `run_execution_events`. The projector
already maps them.

## Ledger time zone note

The memory-entry ledger compares each update's previous row image with the
last event's stored image. Before migration `20260915030000` that comparison
was byte-exact on `to_jsonb(row)`, which renders `timestamptz` in the client
session's TimeZone. Server writes run in UTC, so a `psql` session in
`America/Toronto` saw every one of 182,475 rows as "projection drift" while the
identical UPDATE from sqlx succeeded. The migration normalizes timestamp
fields before comparing and stores the ledger's own predecessor image, so
replay's byte-exact chain rule still holds. Proven red/green in a rolled-back
transaction on the operating database, then applied and recorded on
2026-09-15 (bead `hsm-n5v7`). On databases that have not applied it yet, run
maintenance sessions with `SET TIME ZONE 'UTC'`.

## Not covered

- Live `traceparent` propagation into external MCP servers. Spans stop at
  the tool boundary Company OS records.
- Tenant isolation for direct OpenSearch access. The Company OS query route
  injects and tests the authenticated `hsm.company_id` boundary even when local
  OpenSearch security is disabled. A shared deployment must still enable the
  OpenSearch security plugin with document-level security on `hsm.company_id`
  or use an index per company so direct Dashboards/OpenSearch access is isolated.
- Retention in OpenSearch is an index lifecycle setting, independent of the
  ledger's read-expiry-only rule.
