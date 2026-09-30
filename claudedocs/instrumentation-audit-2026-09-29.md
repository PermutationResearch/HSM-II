# Instrumentation audit: can Company OS prove its three claims?

Date: 2026-09-29.
Scope: read-only audit of the code (branch `feat/decision-claims-and-pilot`) and the live
database `hsm_company_os`.

Method:
- Four parallel audits (cost, reuse/improvement lineage, human intervention, outcomes and
  task types), each on code plus SQL.
- Queried as role `hsm`, a superuser, so row-level security hides nothing.
- Known positives: companies = 139, tasks = 1,582.
- About 20 headline numbers were re-run independently. All matched.

## Verdict

None of the three claims can be measured from what Company OS records today. The blocker is
missing instrumentation, not a negative result: nothing shows the claims are false.

| Claim | Measurable today? | Main blockers |
|---|---|---|
| "Every task makes the next one cheaper" | **No** | No task-type key. Recent runs (host-managed Claude Code, Codex, omp) record no tokens or cost. Every stored `cost_usd` is 0 (free models). No run has had skill reuse turned on. |
| "Self-improving" | **No** | Every lineage table is empty. The 6 applied improvements were self-approved by the daemon, never injected into any run, and scored over a ~29-hour window. |
| "Agents run autonomously" | **No** | 58 of 74 recent runs have no task. Approval decisions carry no `run_id`. Pause and auto-proceed decisions are not persisted. "Nobody was needed" cannot be told apart from "a human acted outside the system". |

Live traffic is also thin: 74 runs in the last 30 days, the last on 2026-09-18. About half of
all runs (1,517 of 3,074) are meta-harness evaluation scaffolding. **A controlled experiment
harness is needed. Live data alone will not produce enough comparable runs.**

## Evidence

### Runs and outcomes

- `agent_runs`: 3,074 runs from 2026-04-10 to 2026-09-18.
  - Status: 1,725 success, 844 error, 503 cancelled, 2 deferred.
  - By month: Apr 690, May 1,397, Jun 373, Jul 182, Aug 358, Sep 74.
- Company lifecycle: runs in `fixture` companies 125, in `production` companies 2,949.
  - The production companies still carry test traffic: meta-harness eval 1,517 runs,
    "E2E browser test" 333, and more.
- Verifier and quality verdicts: `company_run_quality_verdicts` has 0 rows.
- Verification flag: `meta.execution_verified` is set on 38% of runs, and only as
  "observational".
- Retry and repair are not persisted. Rollback tables (`company_vcs_rewind_*`, run forks) have
  0 rows.
- `run_failure_events` covers 56% of error runs.

### Task-type key (needed to group recurring work)

- No template or type column exists on `tasks` or `agent_runs`.
- The 40-template library (`config/company-os-task-templates.v1.json`) is never stamped onto
  tasks. `company_template_adoption_events` has 0 rows.
- The best proxy is `agent_runs.meta->>'skill'`, on 35% of runs. Only 3 values recur (at least
  10 runs over at least 3 days): `operator-chat`, `repo-intel`, and `validate-delivery`.
  - `repo-intel` and `validate-delivery` are both meta-harness traffic.

### Cost

| Sink | Rows | Last 30 days | Notes |
|---|---|---|---|
| `llm_gateway_events` (native worker) | 2,696 over 351 runs | **0** (latest 2026-08-28) | Tokens 100%. `cost_usd` > 0 on **0** rows (free OpenRouter models) |
| `run_execution_events` `runtime_turn_completed` (host-managed) | 75 | recent | Model identity recorded on all 75. Tokens on **1**. `cost_usd` and `duration_ms` never set. `task_id` on **0/75** |
| `spend_events` | 3,526 | 0 | All amounts 0. `run_id` on 5 rows |
| `agent_run_traces.total_tokens` | 685 | 0 | NULL on every row (it reads `model_call_completed` events, which are never written) |
| `agent_run_budget_usage` | 17 | 3 | `spend_cents` always 0 |

- `model_pricing` has 7 stale rows and is not on the cost path.
- The claim that "the ledger has no `model_call_*`/`tool_*` rows" is still true for
  `run_execution_events`.

### Reuse and self-improvement lineage

| Signal | State |
|---|---|
| Decision, improvement, and learning-influence tables | **0 rows** each (`company_decision_episodes`, `company_improvement_episodes`, `company_decision_learning_influences`, and 10 others) |
| Skills | 1,598. Of these, 1,596 are `imported` and 2 `promoted`. The 2 promoted skills were inserted by a migration, and their reviewer is `operator-approved-codex-execution`, not an independent evaluator |
| Trace-to-skill proposals | 212, **all** still `proposed`. None verified, re-run, or regression-evaluated |
| Self-improvement applies | 6, all `approved_by = self_improvement_daemon`, `gate_mode = low_risk_auto`. The "effectiveness" is a count of same-class failures in a ~29-hour window after the apply, while the system was idle. It is not a paired comparison |
| Learned-evidence injection arm | 113 runs, **all `control`**. Treatment runs: 0. No applied patch ever reached a run prompt |
| Per-run skill use | Slug only. Skill id and version are NULL. Trace writing stopped on 2026-08-25 |

- CASS (`src/cass/mod.rs`) is an in-memory skill matcher for a personal agent. It is not a
  run-level record in Company OS.
- Under `DECISION_LEARNING_CLAIM_CONTRACT.md`, not even the **Structural** level is met.

### Human intervention and autonomy

| Signal | State |
|---|---|
| Approval requests | 31 in total. **2** were decided by a human. The other 29 are pending and past expiry, because expiry is only applied when someone tries to decide. Run linkage exists only inside the request's JSON payload |
| HITL overrides | 9. Workflow id is NULL on all 9. `parent_run_id` is present on 6 |
| HITL ask→auto promotion | Implemented (3 consecutive overrides), but it has **never fired**. The single preference row is `mode = ask` |
| Should-pause and auto-proceed decisions | Not persisted |
| Steer, rewind, model escalation, manual re-run | 0 rows, or no writer at all |
| Run to task linkage (last 30 days) | 58 of 74 runs have no `task_id`. 71 of 74 are desktop or adapter sessions launched by an operator |

A naive query gives "85% of runs had no intervention". That number is an artifact of missing
data and must not be cited.

## What to instrument, in order

### P0: needed by all three claims

1. **Stamp a task-type key** on tasks and runs when they are created.
   - Use the template key from the 40-template library; fall back to an explicit `task_type`.
   - **Implemented on this branch; not applied to the live DB.**
     - Migration `20261001010000__task_type_key.sql` adds the write-once column
       `tasks.task_type_key`.
     - Tasks accept it through `POST /tasks` and the `company_create_task` tool.
     - Runs get their type through their task. Task-less runs remain item 2.
2. **Link every run to a task.** Desktop and adapter runs currently create task-less runs.
3. **Persist per-run usage for host-managed runs.**
   - Fill tokens, cost, and duration on `runtime_turn_completed`. The columns already exist
     and are almost always NULL.
   - Where the host does not report usage, record it as `unknown`, not 0.

### Needed for "cheaper"

4. **Define cost as a price-independent vector**: tokens, wall time, human steps, and tool
   calls.
   - Dollars are derived from a maintained price table. Free models make `cost_usd`
     meaningless.
5. **Pin skill use per run**: populate `skill_snapshot_skill_id`, version, and content hash.
   These fields exist but are empty.
6. **Add a run-level reuse arm flag** (on or off).
   - The learned-evidence arm already exists (113 control runs). Enable treatment for the
     experiment arm.

### Needed for "self-improving"

7. **Route applies through Improvement Episodes** with an independent evaluator and a paired
   before/after comparison on fresh cases. Stop scoring by failure count over a time window.
8. **Unblock the promotion pipeline.** 212 proposals are stuck at `proposed`.

### Needed for "autonomous"

9. **Keep one per-run intervention ledger.** It should record:
   - approval decisions, with `run_id`;
   - should-pause outcomes (paused or auto-proceeded);
   - who caused a cancellation (human or system);
   - steers, and re-runs.
10. **Add a run-level `human_attended` flag** for operator-launched sessions, so that "nobody
    was needed" is distinguishable from "not recorded".
    - **Partly done on this branch.** Each run now records who launched it as admission facts
      (`company_os.run_launch.v1`). There is no attended verdict yet.
      - The record goes in the append-only `agent_run_created` event (desktop and API runs) and
        in the `external_adapter_wake_created` receipt (APEX wakes).
      - Live principals resolve as follows:
        - desktop `owner` is the bootstrap agent row: `human_principal: false`,
          `bootstrap_owner: true`;
        - `codex` is an agent row with no adapter, so `model_backed: false`, even though a model
          drives it;
        - `apex-lab-*` actors are unresolved.
      - So nothing currently proves a human launched a run. The fix is to have the desktop app
        authenticate with a human-membership token, which lives in the desktop repo.
      - Create-and-link at wake (task-less APEX runs) is deferred until the root crate can be
        built and its replay tests run.
11. **Apply approval expiry eagerly**, so that lapsed requests stop looking live.

## Experiment design, once P0 plus items 4–6 land

- **Source:** a controlled harness, not live traffic.
  - Pick 2–3 task types from the template library that genuinely recur.
  - Give each a fixed specification, and stamp the pack id and prompt hash on the task.
- **Arms:** A has reuse and learned evidence off; B has them on. Same model, same budget,
  same task inputs.
- **Repetitions:** N runs per task type per arm, interleaved over several days.
- **Metrics, predeclared through the pilot preflight
  (`scripts/company_os_decision_learning_pilot.py`):**
  - tokens, wall time, human steps, and success;
  - success needs a populated quality verdict.
- **Claim wording, once evidence exists:**
  - "Recurring task type T costs X% fewer tokens by run N, compared with reuse off (95%
    interval …)".
  - "An independently evaluated improvement raised success on T from a to b".
  - "Y% of runs of T completed with no human step, with Z% failures".
  - Each claim stays scoped to the task types tested.

## Not verified

- OpenSearch and JSONL sinks.
- `agent_run_trace_steps` counts.
- The desktop fork's receipt writer (out of tree).
- The Rust caller of `run_failure_events`.
- Whether the running daemon binary includes the governed-admission writer.
- Whether the ~858 "residual" runs are real customer work.
