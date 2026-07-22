# Atomic Task Graph: plan → frontier → replan

Company OS already had the ATG *data structure* (beads/tasks in a dependency
graph with a computable ready-frontier). This adds the three moving parts the
paper argues for — decomposition, frontier-parallel execution, and a feedback
loop — while keeping what the paper ignores: authority and evidence.

## 1. Plan materialization (decomposition module)

- Tool: `company_plan_materialize` ([company_goal_tools.rs](../../src/tools/company_goal_tools.rs)).
  The **model** produces the plan (atoms + edges + owners); the tool persists it.
- API: `POST /api/company/companies/:id/plan/materialize`
  ([goal_graph.rs](../../src/company_os/goal_graph.rs)). Validates keys, rejects
  unknown deps and cycles (Kahn topological sort), then in one transaction
  writes a `goals` row, one `tasks` row per atom, and `task_dependencies`
  edges, plus a `authored_plan_materialized` governance receipt. Returns the
  ready frontier. `GET …/plan/frontier` reads the current frontier.
- Edges table: `migrations/20260712100000__task_dependencies.sql` — a real
  many-to-many DAG (the legacy single `tasks.blocked_by_task_id` still works and
  is ANDed into the same gate).

## 2. Frontier dispatcher (execution engine)

- The existing `auto_dispatch_eligible_tasks` in
  [http_api.rs](../../src/company_os/http_api.rs) now ANDs
  `goal_graph::FRONTIER_DEPENDENCY_GATE_SQL` into its eligibility query: a task
  dispatches only when every dependency (legacy + `task_dependencies`) is
  `done|closed|cancelled`. A materialized plan therefore drains in dependency
  order automatically, and downstream atoms unlock as upstream ones finish.
- Concurrency cap: `HSM_FRONTIER_MAX_DISPATCH` (default 3, clamp 0..=32; `0`
  disables). This is the Guardrails throttle on the ATG execution engine.
- **Failure cap** (`HSM_TASK_MAX_ATTEMPTS`, default 3): a task with ≥N errored
  `agent_runs` stops being selected for dispatch. Without it the revert-to-open
  path re-runs a permanently-failing task every tick forever (runaway spend)
  AND its churning `updated_at` starves the replanner's quiet-window. The cap
  hands a stuck task to the replanner instead of looping — this is what makes
  the feedback loop actually fire in the common single-failing-task case.
- Authority/evidence the paper omits: dispatch already runs each task under its
  owner persona and records `agent_runs` + governance receipts per atom.

## 3. Replanner (feedback loop) — approval-gated

- [replanner.rs](../../src/company_os/replanner.rs): a 120s background loop
  (daemon-scheduler mold; `HSM_REPLANNER=0` disables). For each task whose
  latest `agent_runs` row is `error`, it files ONE `requires_human` recovery
  proposal task (retry / re-decompose / cancel-downstream) carrying the failure
  evidence, plus an `authored_replan_proposal` receipt. Graph surgery is
  **proposed to the Approvals inbox, never applied silently** — downstream atoms
  stay blocked naturally because their edges point at the failed task.

## Invariants worth keeping

- `agent_runs.status` enum is `running|success|error|cancelled` — there is no
  `failed`. The replanner watches `error`.
- `governance_events.origin` now DEFAULTS to `'external'` (fail-closed, per
  migration `20260712170000`). **Every trusted internal writer must set
  `origin='system'` explicitly** or its receipt is misclassified and won't pass
  the `origin='system'` promotion/gate filters. goal_graph and replanner both do.
- Plans are ledger state: "what is the company trying to do" is
  `GET …/plan/frontier`, not a chat scroll.
