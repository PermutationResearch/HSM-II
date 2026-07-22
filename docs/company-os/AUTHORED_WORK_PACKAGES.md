# Authored Work Packages

Company OS now has a first-class contract for repo-authored work:

- **DaemonPack**: `.agents/daemons/<daemon_id>/DAEMON.md`
- **Workflow packs**: `company-workflows/registry.yml` plus `company-workflows/workflows/<name>/<step>.md`
- **HALO-style trace reports**: trace-backed improvement artifacts
- **Context canvas branches**: selected text -> question -> child context node

This is the product layer between "chat with an agent" and "operate a company
with reviewable automation."

## DaemonPack

Daemon files use YAML frontmatter plus a markdown body.

Required shape:

```md
---
id: company-os-docs-drift
purpose: Keep Company OS documentation aligned with recent source and product-surface changes.
watch:
  - A pull request changes Company OS source files.
schedule:
  - cron("0 15 * * 1")
routines:
  - Identify affected docs.
  - Propose one small source-backed docs patch.
deny:
  - Do not edit product behavior.
limits:
  max_links: 5
---

# Body guidance
```

Tools:

- `company_daemon_validate`
- `company_daemon_install`
- `company_daemon_wake`

API-backed workspace actions:

- `POST /api/company/companies/:company_id/work-packages/daemon/install`
- `POST /api/company/companies/:company_id/work-packages/daemon/wake`

Install persists Company OS routine rows and trigger subscriptions. Wake creates
a Beads-shaped task, a queued routine run, a task event, and a governance
receipt before any external action runs.

## Workflow Packs

The registry defines reusable agents, sandboxes, and typed events. Markdown
steps use `on:` for entry points and `after:` for dependencies.

Tools:

- `company_workflow_compile`
- `company_workflow_doctor`
- `company_workflow_trigger`

The compiler emits a Beads DAG. The trigger tool matches an event and returns a
run receipt plus Beads-shaped tasks. The persistence endpoint:

- `POST /api/company/companies/:company_id/work-packages/workflow/trigger`

turns matching Beads into Company OS tasks and a governance receipt. It does not
execute agent steps by itself; normal Company OS workers pick up the resulting
tasks.

## HALO-Style Trace Reports

`company_halo_trace_report` turns run traces into:

- failure diagnoses
- redundant tool-call findings
- prompt deltas
- skill candidates
- eval cases
- promotion gates

Recommendations are derived from the diagnoses that actually fired: a clean
trace produces an empty improvement plan, not boilerplate. Each report carries a
stable `report_id` derived from the goal and trace content.

Failure detection is structural, not substring-based: it inspects known
error/status fields (`error`, `errors`, `exit_code`, `ok`, `success`, `status`,
`state`, `result`, `outcome`, `level`) and failure language in string message
values, and each signal carries its JSON path as evidence. `"errors": 0` or a
tool named `error_search` no longer count as failures; `"exit_code": 1` and
`"status": "failed"` do.

The persistence endpoint:

- `POST /api/company/companies/:company_id/work-packages/halo/report`

stores every report as a governance receipt (`authored_halo_trace_report`) so
repeated traces accumulate into an auditable ledger for the promotion gate, and
creates an optional follow-up task when `createTask` is set. Persistence is
receipt-only by default: a task per report is operator noise unless the report
diagnosed something worth acting on.

Only authenticated reports linked by `traceId` to a company-owned
`agent_run_traces` row are eligible for the clean-streak promotion gate. The
server rebuilds eligible evidence from that durable trace and rejects replay of
the same trace; caller-supplied JSON remains useful for an advisory diagnosis
receipt but can never advance promotion.

The promotion gate endpoint:

- `GET /api/company/companies/:company_id/work-packages/halo/promotion`

evaluates the ledger mechanically: `promotion_ready` is true only after
`requiredCleanStreak` (default 2) consecutive zero-diagnosis reports, optionally
scoped to one `goal`. The gate is evidence-only — repeated clean traces are
necessary, but a reviewed prompt/skill/tool diff is still required before
durable promotion.

This adapts the useful part of `context-labs/halo`: use traces to improve the
agent system instead of relying on memory or vibes.

## Governance Controls

Every work-package receipt carries a `governance` block with:

- **identity**: the claimed `actor` verified against `company_agents` and
  `agent_bindings`, classified as `registered_agent`, `agent_binding`, or
  `unverified` — free-text actors are recorded but no longer trusted silently.
- **delegation**: whether the action ran under an explicit scoped grant
  (`delegated`, with the delegation id and grantor) or an all-access token
  (`unscoped_bearer`). Unscoped access still works but is always labeled.
- **auth_mode**: `bearer` or `insecure_no_auth` (the dev bypass leaves a mark).
- **model_id**: the runtime model, for drift linkage.

Scoped consent endpoints:

- `POST /api/company/companies/:company_id/work-packages/delegations` — grant
  `{ grantor, grantee, actionScope, expiresInHours? }` for a known scope
  (`work_packages:daemon|workflow|halo|context_canvas` or `*`). The grant
  writes its own `authored_delegation_grant` receipt.
- `GET /api/company/companies/:company_id/work-packages/delegations` — list
  currently effective grants.

Data minimization: caller-supplied JSON (`event`, `payload`, `trace`) passes a
deterministic redaction pass before analysis or persistence — sensitive keys
(`token`, `secret`, `password`, `api_key`, `authorization`, …) and
credential-shaped string values are replaced with `[redacted]`, so secrets never
enter `governance_events` or task specifications.

Model drift: HALO receipts record the `model_id` that produced the trace, and
the promotion gate is model-scoped — a model change breaks the clean streak,
because clean traces from a previous model are not evidence about the current
one.

## Context Canvas

`company_context_canvas_branch` creates a Rabbithole-style branch artifact from:

- document
- task
- Bead
- proof receipt
- memory item

The branch records selected text, question, lens, memory artifact, edge, receipt,
and optional Bead.

The persistence endpoint:

- `POST /api/company/companies/:company_id/context-canvas/branches`

stores the branch as a governance receipt and creates an optional Bead-shaped
task for follow-up.

Workspace surfaces:

- `/workspace/daemons`
- `/workspace/context-canvas`

## Current Boundary

This v1 is deterministic and safe:

- validates files
- compiles workflow DAGs
- creates install/trigger/wake receipts
- produces Beads-shaped payloads
- persists daemon routines and trigger subscriptions
- creates tasks, routine runs, task events, and governance receipts
- exposes UI proof surfaces with click actions

Boundary: the API now writes canonical Company OS rows, but it does not run a
new scheduler by itself. Routine and workflow execution still flows through the
existing Company OS routine, trigger, approval, and worker lanes.
