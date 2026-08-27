# Airflow Primitive Adoption

Beads epic: `hsm-airflow-primitives-nwy`

## Outcome

Four orchestration primitives that Apache Airflow has and Company OS does not are
adopted where they fit an agent runtime, and explicitly rejected where they encode
a batch-ETL worldview. The four were selected from a capability diff against
`apache/airflow` (46.3k stars, 91 provider packages, `airflow-core/src/airflow/`).

Adopted: deferrable sensors, an executor seam, declarative per-step retry and
trigger rules, and a time-proportional run view.

Not adopted, and why: data intervals / logical dates / catchup (they assume
idempotent re-execution over time partitions, which agent runs violate), and the
provider catalog (MCP discovery is this system's integration story).

## Evidence baseline

Verified against the working tree on 2026-07-31, branch `codex/one-runtime-api-gate4`.

| Claim | Evidence |
|---|---|
| No sensor or deferral primitive exists | `grep -ril "sensor" src` returns one unrelated hit, `src/dks/stigmergic_entity.rs` |
| A `waiting` run state already exists | `migrations/20260713223000__agent_runs_waiting_status.sql` extends `agent_runs_status_chk` and `task_run_snapshots_status_chk` |
| Polling today is interval-gated task creation, not step blocking | `src/company_os/trigger_delivery.rs` (593 lines), `filter_spec.interval_sec` default 300 / min 30, `action_type: create_task` |
| Scheduling today is a fixed cron tick | `src/company_os/daemon_scheduler.rs` (656 lines), 60s `TICK_INTERVAL`, `last_fired_at` watermark |
| No executor abstraction exists | `grep -rn "trait .*Executor" src` returns no matches; no Kubernetes/Celery execution backend in `src` or `crates` |
| Worker orchestration already moved above the kernel | `src/company_os/worker_lane.rs` is a 3-line facade re-exporting `company_os_api::worker_lane` |
| The workflow combinator engine is unwired | `src/workflow.rs` (682 lines); `WorkflowBuilder` / `WorkflowRegistry` referenced only by the `pub use` at `src/lib.rs:281`; no consumer in `src`, `crates`, `tests`, `examples`, or `src/bin` |
| Gantt data already exists and is already served | `run_execution_events` carries `ts`, `duration_ms`, `phase`, `lane`, `backend`, `model`, `tool_name`, `event_seq`, indexed `(run_id, event_seq)` and `(company_id, ts DESC)`; exposed at `/api/company/companies/{company_id}/agent-runs/{run_id}/execution-events` |
| The console renders events as an unscaled list | `web/company-console/app/components/console/VerifiedRunTimeline.tsx` (594 lines) maps events to fixed-height rows and never reads `duration_ms` |

## Program interaction

`hsm-th1.1` through `hsm-th1.7` are closed. The runtime-expansion freeze in
`docs/plans/2026-07-22-runtime-consolidation-canonical-cutover.md` was conditioned
on `hsm-th1.3`, which is closed, so the freeze no longer gates this work.

`hsm-th1.8` (Gate 7, canonical-path cutover) is still open, and its acceptance
includes "old paths cannot become authoritative". Introducing a second execution
dimension before that gate closes would mean the cutover has to prove N paths
instead of one. Only the executor seam has that property, so only the executor
seam depends on `hsm-th1.8`. The other three are additive above the kernel or
console-only and may proceed now.

## Workstream 1 — Deferrable sensor steps

**Problem.** An agent step that waits on a human, a CI run, or an external system
holds a worker slot for the duration, or is approximated by a daemon that creates
a fresh task on an interval. Neither expresses "block this step until a predicate
holds, then resume it with its context intact".

**Approach.** A sensor is a step that evaluates a named predicate and, when the
predicate is false, releases its worker slot and records a resume condition. A
poller re-evaluates due conditions and re-admits the run.

**Correction, 2026-07-31 — `waiting` is not free for reuse.** This workstream
was originally scoped on the premise that `agent_runs.status = 'waiting'`
(migration `20260713223000__agent_runs_waiting_status.sql`) already meant
"parked, will resume", so the state vocabulary would not change. That premise is
wrong. In the live system `waiting` is a **terminal handoff**:

| Evidence | Meaning |
|---|---|
| `classify_rlm_terminal()` (`src/company_os/rlm_repl.rs:239`) returns `waiting` as one of three terminal outcomes beside `success` and `error` | `waiting` is a settlement classification |
| `settle_rlm_worker_run()` (`src/company_os/rlm_repl.rs:254`) settles a `waiting` run through the terminal path | terminal receipts are written |
| `src/company_os/http_worker.rs:3957` stamps `finished_at` when status is `waiting`, `success`, or `error` | a `waiting` run is recorded as finished |
| `src/company_os/agent_runs.rs:348` groups `waiting` with `error` and `cancelled` in the needs-human filter | `waiting` reads as not-active work |
| The migration's own comment: "A waiting RLM dispatch has no live owner continuation" | by construction there is nothing to resume |

Reusing it for a resumable park would stamp `finished_at` on a live run, make a
parked run indistinguishable from an operator handoff, and route a run that
intends to continue through terminal settlement — which is exactly the invariant
`hsm-th1.7.1` (linked close settlement) and `hsm-th1.7.4` (tamper-evident
receipts) exist to protect.

A parked run therefore needs its own status. The current vocabulary is
`running | waiting | settlement_pending | success | error | cancelled`
(`normalize_run_status`, `src/company_os/agent_runs.rs:223`); the sensor state
must be a **new, explicitly non-terminal** value — `deferred` — that never sets
`finished_at` and is proven non-terminal at every settlement guard.

That widens the schema work beyond what this bead originally scoped: the two
status check constraints, `normalize_run_status`, the terminal-settlement
guards, `control_plane/projection.rs`, and the console status contract all have
to admit `deferred` and agree it is live work. What is new beyond that is the
durable resume condition, the predicate registry, and slot release.

Scope boundaries: a sensor evaluates a predicate and may not mutate task state,
approve work, or write governance evidence. Predicate evaluation is bounded in
time and output size. Resume must be exactly-once against a run generation, using
the same idempotency discipline as existing terminal writers.

**Acceptance criteria.**
- A new non-terminal `deferred` run status is added to `agent_runs_status_chk`,
  `task_run_snapshots_status_chk`, and `normalize_run_status`; it never sets
  `finished_at`, is rejected by every terminal-settlement path, and is counted as
  live work by `control_plane/projection.rs` and the console status contract.
  Adversarial tests prove a `deferred` run cannot reach linked close.
- A `run_wait_conditions` table binds a deferred run to a predicate id, bounded
  predicate arguments, a next-evaluation timestamp, a deadline, and an evaluation
  count; it is scoped by `company_id` and cascades with the run.
- A predicate registry exposes at minimum: bead/task reaches a status, an external
  HTTP probe returns a bounded expected shape, a file or artifact exists in the
  workspace, and a human approval is recorded. Unknown predicate ids fail closed.
- Entering the wait state releases the worker slot: admission control observes the
  freed capacity, verified by a test that saturates lanes, parks one run, and
  shows a queued run starting before the parked run resumes.
- The poller re-evaluates only due conditions, applies bounded exponential backoff
  between evaluations, and never re-enters a run whose generation has advanced.
- Deadline expiry transitions the run to a terminal error with a distinct
  `error_code`, not a silent hang; deadline is mandatory and bounded.
- Resume restores run context from durable storage and emits a
  `run_execution_events` row on both park and resume, with `phase` set.
- Crash between park and resume does not double-resume and does not strand the
  run; covered by a crash-injected test.
- A predicate that panics, times out, or returns oversized output is recorded as
  an evaluation failure and retried under backoff, and never kills the poller.
- Focused PostgreSQL evidence is recorded before close.

## Workstream 2 — `trait Executor` seam

**Problem.** Execution is one hardwired path. There is no interface at which a
different execution substrate could be substituted, so "runs on this box" is
structural rather than configured.

**Approach.** Extract the executor-facing contract that `hsm-agent-core` already
owns (per `hsm-th1.3`) into a named trait with exactly one implementation — the
current in-process path. No second backend in this bead. The deliverable is the
seam and its conformance suite, not portability.

This is deliberately a no-behavior-change bead. Its value is that retrofitting the
seam later across `company_os_api::worker_lane`, `worker_supervisor.rs`, and
`http_worker.rs` (4145 lines) costs far more than defining it now.

**Acceptance criteria.**
- A single trait defines submit, poll/observe, cancel, and terminal-result
  retrieval for a unit of execution, expressed in kernel types with no Postgres,
  Console, tenancy, or concrete-provider types in its signature.
- Compile-time dependency checks prove the trait's crate does not import product
  or concrete-adapter crates, consistent with the `hsm-th1.3` boundary tests.
- The existing in-process path is the sole implementation and is reached through
  the trait by `company_os_api::worker_lane`, `worker_supervisor.rs`, and
  `http_worker.rs`; no caller bypasses it.
- A conformance suite runs against the implementation and against an in-memory
  fake, and covers cancellation, terminal-event equivalence, pending-handoff is
  not success, and tool-evidence ordering — matching the semantics `hsm-th1.5`
  already proved across surfaces.
- Terminal semantics are unchanged: the `hsm-th1.5` entrypoint conformance suite
  and the linked-close settlement suite (`hsm-th1.7.1`) pass unmodified.
- No new execution mode, protocol, or language binding is added.
- Depends on `hsm-th1.8` so the cutover proves one path before a seam admits more.

## Workstream 3 — Declarative per-step retry and trigger rules

**Disposition resolved, 2026-07-31 — `src/workflow.rs` is retired.** This
workstream was blocked on deciding what to do with the 682-line Mastra-inspired
combinator engine (`.then`, `.parallel`, `.branch`, `.do_until`, `.for_each`,
`.suspend`, `.map`), which was absent from
`docs/company-os/RUNTIME_REMOVAL_LEDGER.md` and so neither retired nor adopted by
`hsm-th1.7`. `hsm-airflow-primitives-nwy.3` closed it as **retire**: the module
had no callers, and three defects prove it was never exercised.

| Evidence | Meaning |
|---|---|
| `WorkflowBuilder`, `WorkflowRegistry` and `ContextValue` are reachable only through the `pub use` at `src/lib.rs:280`; no constructor exists in `src`, `crates`, `tests`, `examples` or `src/bin` | zero live callers |
| `.for_each()` is documented but never implemented | never exercised |
| `.parallel()` runs sequentially, with an in-code admission and no `tokio::spawn` | never exercised |
| `resume()` re-enters at the root, so a multi-step workflow re-runs its preceding steps | never exercised |

The module, its `pub mod` and its `src/lib.rs` re-export are removed. The
decision is recorded as inventory row `root-workflow-combinators` (`agent_loops`,
decision `retire`, status `removed`) with a `Removed` row in
`docs/company-os/RUNTIME_REMOVAL_LEDGER.md` and a git-revert rollback.

**Retarget.** Retry policy and trigger rules therefore attach to the live task
DAG — `src/company_os/goal_graph.rs`, `replanner.rs` and the frontier dispatcher
— with attempt-level evidence in `run_execution_events`. The acceptance criteria
below stand as written; only the target surface changed.

**Correction, 2026-07-31 — the compatibility default is `all_done`, and
`one_failed` has no task-level substrate.** Two premises stated below were wrong
and are now encoded correctly in `crates/company-os-core/src/step_policy.rs`.

First, "the default is `all_success` and matches today's behaviour" is wrong on
both counts:

| Evidence | Meaning |
|---|---|
| `FRONTIER_DEPENDENCY_GATE_SQL` (`crates/company-os-core/src/task_admission.rs:13`) admits a task when every predecessor is `IN ('done', 'closed', 'cancelled')` | today's rule is `all_done`, and a **cancelled** predecessor already releases its successor |
| Six call sites share that gate — `goal_graph`, `auto_dispatch`, `http_api` (×2), `flywheel_dynamics`, `flywheel_selector` | it is the single live admission rule, so it defines "today's behaviour" |
| `TriggerRule::AllDone` carries `#[default]` (`crates/company-os-core/src/step_policy.rs:117`) | the landed core encodes the corrected default |

`AllDone` is therefore the compatibility default. `AllSuccess` is strictly
stronger and must be opt-in, because it newly **skips** a successor whose
predecessor was cancelled — work that is released today.

Second, `one_failed` and `none_failed` have no task-level substrate to read:

| Evidence | Meaning |
|---|---|
| The task-state allow-list at `src/company_os/http_tasks.rs:980-991` is exactly `open`, `in_progress`, `blocked`, `waiting_admin`, `close_pending`, `done`, `closed`, `cancelled` | there is no `failed` task state |
| Failure lives on the run, as `agent_runs.status = 'error'` | the rule has to combine task state with terminal run status |
| `derive_outcome()` fails closed to `Pending` for a settled task whose run is still live, and does not treat terminal `waiting` as a success | a handoff is not a success, and an undecided predecessor never releases a successor |

**Acceptance criteria (retry and trigger rules).**
- A step carries a declared retry policy — max attempts, backoff base and cap,
  and which failure classes are retryable — and the engine honours it rather than
  each call site hand-rolling backoff.
- A step carries a trigger rule over its predecessors, covering at minimum
  `all_success`, `all_done`, `one_failed`, and `none_failed`; the default is
  `all_done`, which is what the frontier gate does today.
- A step that is skipped by its trigger rule is recorded as skipped, not failed,
  and is distinguishable in `run_execution_events`.
- Retry attempts are individually addressable in the event stream so the console
  can show attempt N of M.
- Policy is data, not code: it round-trips through serialization and is visible
  to the operator surface.
- Budget and spend accounting treat a retry as a new charged attempt; a retry
  storm cannot bypass the hard-stop budget.
- Existing hand-rolled backoff call sites are either migrated to the declared
  policy or explicitly documented as out of scope with a reason.

**Hand-rolled backoff call sites — disposition, 2026-07-31.** The premise above
names five call sites. Measured against the tree, one is not a call site at all,
three retry a unit that is not a DAG step, and one is the genuine migration
target.

| Call site | Unit retried | Disposition | Reason |
|---|---|---|---|
| `src/company_os/worker_supervisor.rs:132-166` | a supervised background worker loop, after it exits or panics | **out of scope** | Supervises a long-lived daemon, not a DAG step. It deliberately has no attempt ceiling — a supervisor that gives up leaves the runtime dead — so `RetryPolicy`'s `max_attempts` and give-up decision are not merely unnecessary here but wrong. Its reset signal is `stable_run` (the loop survived ≥30s), not a step outcome. |
| `src/llm/client.rs:1085-1145` | one provider HTTP request | **out of scope** | Below the step boundary: a single step may issue many provider calls. It floors its delay with the provider's `Retry-After` header (`effective_retry_delay`, capped at `RETRY_AFTER_CAP_MS` = 60s), and `RetryPolicy::backoff_for` models no externally-supplied floor, so migrating as-is would silently drop `Retry-After` compliance. Revisit only if the policy grows an external-hint floor. |
| `src/tools/registry.rs:2932-2985` | one tool call | **out of scope** | Below the step boundary, and its retry *admissibility* turns on properties the step policy does not model: it retries only when the effect is `RuntimeToolEffect::ReadOnly` — a non-idempotent tool must never be replayed — **and** `transient_tool_failure(&result)` holds, all under a hard `deadline` enforced by `timeout_at`. It is also a fixed delay, not exponential backoff. |
| `src/company_os/http_api.rs` — `HSM_TASK_MAX_ATTEMPTS` (2226, 2335) and the job ledger's `max_attempts` / `next_attempt` / `next_run_at` (2718-2768) | a queued job row | **deferred — in scope** | This is the one genuine step-adjacent retry ledger in the tree and the real migration target. Not taken in this pass: the file is under concurrent edit by the `hsm-20f` / `tbh.1.2.5.3` admission migration, and it also holds 2 of the 6 `FRONTIER_DEPENDENCY_GATE_SQL` call sites that the trigger-rule wiring must touch, so both changes want the same lines. Sequence it after that lane lands. (The fixed `sleep`s at 1500, 1535 and 1553 are poll intervals, not retry backoff, and are not in scope.) |
| `src/company_os/self_improvement.rs` | — | **premise wrong — not a call site** | There is no production backoff in this file. Its `#[cfg(test)] mod tests` begins at line 2868, and every `tokio::time::sleep` match (3418, 3560, 3566, 3678, 3753, 3801) falls inside it. The one non-test match, line 283, is the JSON string `"Retry with bounded backoff and fallback path after timeout."` — the text of a rule, not backoff code. |

## Workstream 4 — Run Gantt and cross-run grid

**Problem.** The single most-used debugging surface in Airflow is the grid view:
runs on one axis, time on the other, with per-task duration visible at a glance.
The console renders execution events as a fixed-height vertical list, so a step
that took 40 ms and one that took 40 s look identical.

This is cheap because the data and the API already exist. No migration, no new
endpoint, no runtime change.

**Acceptance criteria.**
- The run detail view lays events out proportionally on a time axis derived from
  `ts` and `duration_ms`, grouped by `phase` and `lane`.
- Events without `duration_ms` render as instants and are visually distinct from
  measured spans, rather than being assigned a fabricated width.
- The runs index gains a compact grid of recent runs against time, with per-run
  status and total duration, linking into the detail view.
- Long runs remain legible: the axis is zoomable or bucketed, and rendering at
  the existing 500-event page limit stays within the console's interaction budget.
- Accessibility holds: keyboard navigation across spans, non-colour status
  encoding, contrast, reduced-motion, and screen-reader labels for each span.
- Degraded and empty states are explicit, consistent with
  `createWorkspaceRouteState` usage on the existing pages.
- No console action added here mutates run state, approves work, or writes
  governance evidence.

## Sequencing

```text
hsm-airflow-primitives-nwy (epic, P1)
├── .1  sensors ..................... P1  ready now
├── .2  executor seam ............... P1  blocked by hsm-th1.8
├── .3  workflow disposition ........ P2  ready now
│   └── .5  retry + trigger rules ... P2  blocked by .3
└── .4  run gantt + grid ............ P2  ready now
```

Three of five are ready immediately. The two blocks are real, not procedural: the
executor seam would widen the surface `hsm-th1.8` has to prove, and the policy
work has no defined target until the disposition lands.
