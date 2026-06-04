# DB-to-CXO intelligence preview

This is the OpenNeko-style wedge for Company OS:

```text
connect DB
  -> inspect schema and small redacted samples
  -> semantic onboarding summary
  -> infer business model, entities, KPIs
  -> generate executive dashboard as the first product surface
  -> generate role-specific briefings immediately
  -> propose scheduled insight workflows
  -> later, after approval: route anomalies into tasks/governance
```

The current implementation is preview-only. It does not store database
credentials, create dashboards, schedule workflows, or create tasks.

## Endpoint

```http
POST /api/company/companies/{company_id}/intelligence/db-preview
```

Body:

```json
{
  "database_url": "postgres://user:pass@host:5432/app",
  "include_schemas": ["public"],
  "max_tables": 12,
  "sample_rows": 3
}
```

Response includes:

- `product_surface: "executive_dashboard_first"`
- `bi_value_prop`
- `semantic_onboarding`
- `business_model`
- `executive_dashboard`
- `tables`
- `entities`
- `cxo_briefings`
- `role_briefings`
- `kpi_candidates`
- `dashboard_cards`
- `recurring_checks`
- `scheduled_insight_workflows`
- `next_actions`

## Product story

The first screen after a DB connection should not be a raw schema explorer. It
should be a generated executive operating dashboard:

1. **Automatic semantic onboarding** — name the business model, primary
   entities, operating domains, and confidence from schema/data evidence.
2. **Executive dashboard first** — show CEO/CFO/COO/CX cards as the default
   product surface.
3. **Role briefings immediately** — generate CEO, CFO, COO, and CX first
   questions, candidate KPIs, and source tables.
4. **Simple BI value prop** — “connect a database; get an operating dashboard
   and scheduled agent checks.”
5. **Scheduled insight workflows** — propose recurring checks that can later
   create tasks and governance events when anomalies fire.

## Safety boundaries

- PostgreSQL only.
- `database_url` is used for the request and is not stored.
- Samples are capped by `sample_rows`.
- Tables are capped by `max_tables`.
- Likely secret columns are redacted.
- Email-looking values are redacted.
- Long text is truncated.
- Output is marked `review_only`.
- No recurring check, task, governance event, dashboard version, or policy is
  created.
- `scheduled_insight_workflows` are proposals only until explicitly promoted.

## Promotion path

The intended next step is operator review, then explicit promotion:

```text
db-preview output
  -> operator verifies entity/KPI/check candidates
  -> RuntimePolicyDelta or workflow proposal
  -> separate-verifier approval
  -> active dashboard/check version
  -> anomaly creates task/governance event
```

## Why this matters

Company OS already has tasks, goals, governance, eval packs, memory, connectors,
runtime daemons, and dashboards. This endpoint gives those pieces a sharp
onboarding wedge: connect operational data and immediately produce an executive
map of what the business appears to be, what should be watched, and which checks
could become agent-run workflows after review.
