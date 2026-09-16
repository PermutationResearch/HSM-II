# Nomological Network: Terminal Settlement Integrity of a Dispatch Generation

Construct family: **agents** (non-duplication of settlement, receipt completeness). Neighbors borrowed from **data** (projection fidelity) and **security** (authority compliance).

Evidence base, 2026-09-06 (America/Montreal):

| Source | What it contributes | Marker |
| --- | --- | --- |
| Repository at `3b3a30cc` plus the working tree on `fix/company-os-fixture-isolation` | Status vocabulary, DB guards, settlement transaction, tests, gates | observed-in-repo |
| Shared dev database `hsm_company_os`, read-only SQL probes run 02:00-02:15 EDT | Population counts for every indicator that has a formula | needs-runtime (one snapshot, one tenant cluster) |
| Beads and memory notes: hsm-6j5k, hsm-th1.7.1, hsm-th1.7.4, hsm-g3ki, hsm-0qzh | Incident history, why each guard exists | observed-in-repo unless marked |

Every number below is from that one snapshot; treat it as a point estimate of one dev cluster, not of production.

---

## A. Construct specification

**Label.** Terminal Settlement Integrity (TSI) of a dispatch generation.

**Definition (genus + differentia).** TSI is a property of one dispatch generation's record in the run ledger (genus: a lifecycle-record property, not a property of the agent, the model, the prompt, or the task) such that the generation reaches exactly one terminal disposition, recorded once, only through a generation-fenced transition, atomically with a receipt whose disposition and reason match what happened, within a bounded time after the generation loses its live owner (differentia).

**Facets that can disagree** (no "overall" score without them):

| Facet | Invariant it maps to | Where the invariant lives today |
| --- | --- | --- |
| **U · Uniqueness** | at most one terminal disposition per `(agent_runs.id, meta.dispatch_generation)`; an exact replay is acknowledged, never re-settled | `company_tasks_promote_terminal_run` raises unless exactly one `settlement_pending` run is promoted ([migration 20260726020000:998-1045](../migrations/20260726020000__linked_task_terminal_settlement_guard.sql)); `terminal_replay_is_acknowledged_tx` ([task_terminal_settlement.rs:175](../src/company_os/task_terminal_settlement.rs)); second terminal refused ([prompt_receipts.rs:610](../src/company_os/prompt_receipts.rs)) |
| **L · Liveness (bounded closure)** | a generation with no live lease reaches a terminal, or is superseded by a receipted successor generation, within window W | heartbeat every 60 s renewing a 5-minute lease fenced on generation ([http_worker.rs:49, 273-284](../src/company_os/http_worker.rs)); reclaim mints a new generation only when `worker_lease_expires_at <= NOW()` ([http_worker.rs:244-257](../src/company_os/http_worker.rs)); dead-letter after `HSM_NATIVE_WORKER_RECLAIM_MAX_REFUSALS` ([http_ops.rs:3257](../src/company_os/http_ops.rs)) |
| **R · Receipt completeness** | terminal recorded ⇔ receipt exists carrying `run_id`, `dispatch_generation`, `status`; non-success ⇒ non-empty `reason`; receipt and status written in one transaction | `native_terminal_receipt_reason` ([http_worker.rs:1180](../src/company_os/http_worker.rs)); receipt + status in one `tx` ([http_worker.rs:2414-2517](../src/company_os/http_worker.rs)); rollback test [tests.rs:1421](../src/company_os/http_worker/tests.rs) |
| **F · Disposition fidelity** | the terminal class (`success`, `error`, `cancelled`, `waiting`) agrees with an observer that did not write it | trace outcome (`agent_run_traces.outcome`), task-event ledger, human investigation |

**Unit.** The dispatch generation: `(agent_runs.id, meta->>'dispatch_generation')`. Rows without a generation (everything before migration `20260714230000`, 2026-07-14) have no unit and are outside the population. In the snapshot that excludes all 383 success runs on the 35 tasks that have more than one success run.

**Stability.** A state of one run. Aggregated over a window it becomes a trait of a *writer lane* (`external_system` × settlement path), never a trait of an agent, a model, or a company.

**Decision the construct may drive.** Whether the run ledger may be treated as authoritative by a downstream settler:

1. linked-task close through the Beads outbox (`exact_complete_is_ready_tx`, [control_plane/settlement.rs:7](../src/company_os/control_plane/settlement.rs));
2. spend and economics finalization (`workflow_economics`);
3. automatic reclaim or successor-generation dispatch with no human in the loop;
4. page severity for stranded work;
5. publication of a run's trace into the self-improvement loop (traces stay `settlement_pending` until promotion).

**Explicit non-equivalences.** A high TSI number must not be read as any of:

- *the task is complete.* 1,151 canonical `success` runs exist while 0 of 791 terminal tasks carry a `terminal_run_id`; two runs are still `running` on tasks that are `cancelled`.
- *the work was good or helpful.* No quality facet exists in this construct.
- *admission was legitimate.* 40,861 `dispatch_refused` receipts produced zero runs; TSI is silent about them by construction.
- *tools stayed inside granted authority.* Tool-call authority is journaled per call, not per generation.
- *the agent is "done".* See jangle J-1 below: `tasks.state`, `agent_runs.status`, `company_terminal_receipts.terminal_state`, and the console's `succeeded` are four different things.

---

## B. Node inventory

Kinds: latent · indicator · criterion · manipulation · context. Indicator methods: static analysis, test oracle, trace/metric, human review, model grade, production incident, synthetic probe, contract diff, security suite.

| id | kind | definition | collection method |
| --- | --- | --- | --- |
| L-TSI | latent | composite of U, L, R, F for one dispatch generation | never measured directly |
| L-U | latent | at most one terminal per generation | via I1, I2, I9, I12 |
| L-L | latent | ownerless generation closes or is superseded within W | via I3, I4, I11 |
| L-R | latent | terminal ⇔ receipt with identity, status, reason | via I5, I6, I1 |
| L-F | latent | terminal class agrees with an independent observer | via I7, I16, I17 |
| N1 | latent (neighbor) | task completion: `tasks.state ∈ {done, closed}` with every linked external close settled | via I15 |
| N2 | latent (neighbor) | admission legitimacy: the generation was allowed to start under current authority | via I13 |
| N3 | latent (neighbor) | tool-authority compliance: every tool call inside the granted scope | via I14 |
| N4 | latent (neighbor / context) | provider and model availability for the tenant (`host_model_authority_invalid`) | via I13 payload reason |
| N5 | latent (neighbor) | latency and cost of the generation | `run_execution_events.duration_ms`, `cost_usd` |
| I1 | indicator · contract diff | status-row invariants: terminal ⇒ `finished_at` set; non-terminal ⇒ `finished_at` NULL; `settlement_pending` ⇒ `task_id` set and `finished_at` NULL | SQL over `agent_runs`; only the `settlement_pending` half is a DB CHECK (`agent_runs_settlement_pending_chk`) |
| I2 | indicator · test oracle | duplicate-terminal rejection: second settle on a settled run fails closed | [prompt_receipts.rs:610](../src/company_os/prompt_receipts.rs); [execution_controller.rs:4231](../src/company_os/execution_controller.rs); [tests.rs:921](../src/company_os/http_worker/tests.rs); [settlement_projection_regression_tests.rs:149](../src/company_os/http_worker/tests/settlement_projection_regression_tests.rs) |
| I3 | indicator · trace/metric | zombie census: `status='running'` and (lease NULL or expired) and no heartbeat inside W and no later task events | SQL over `agent_runs` joined to `task_events` |
| I4 | indicator · production incident | reclaim refusals, dead letters, reconciliation receipts | `reclaim_refusals`, `automation_dead_letters` kind `native_worker_reclaim`, `task_events` type `execution_dead_letter`, `company_agent_run_terminal_reconciliation_receipts` |
| I5 | indicator · contract diff | receipt-per-terminal join: terminal run has an `execution_complete` or `execution_dead_letter` task event whose payload `run_id` and `dispatch_generation` match | SQL over `agent_runs` × `task_events` |
| I6 | indicator · contract diff | reason retention: non-success terminal receipt carries a non-empty `reason` that is not the `NATIVE_TERMINAL_REASON_UNSPECIFIED` marker | SQL over `task_events` payload |
| I7 | indicator · trace | trace-outcome agreement: `agent_run_traces.outcome` equals `agent_runs.status` for the same run | SQL join |
| I8 | indicator · trace | snapshot projection agreement: `task_run_snapshots.run_status` equals `agent_runs.status` (cancelled projects to error by design, [http_worker.rs:2210](../src/company_os/http_worker.rs)) | SQL join |
| I9 | indicator · contract diff | lifecycle replay drift: `company_run_lifecycle_projection_drift` (DB trigger-written history replayed and compared to the row) | [scripts/company-os-run-ledger-drift.sh](../scripts/company-os-run-ledger-drift.sh), wired into market readiness |
| I10 | indicator · test oracle | settlement transaction properties: task lock before run and receipt; failed receipt rolls back success; settlement wins over concurrent telemetry; snapshot bound to run and generation | [tests.rs:921, 958, 1002, 1067, 1421](../src/company_os/http_worker/tests.rs); [settlement_projection_regression_tests.rs:64, 149](../src/company_os/http_worker/tests/settlement_projection_regression_tests.rs) |
| I11 | indicator · synthetic probe | five-loop proof: kill the console mid-run; same run id survives, lease generation increments, no success while supervision unhealthy | [scripts/company-os-five-loop-proof-contract.test.mjs](../scripts/company-os-five-loop-proof-contract.test.mjs); operator-gated live run |
| I12 | indicator · test oracle | duplicate terminal receipts do not inflate economics volume | [workflow_economics/evidence.rs:1023](../src/company_os/workflow_economics/evidence.rs) |
| I13 | indicator · production incident | refusal receipts: `dispatch_refused` task events with `reason`, `http_status`, `detail` | [http_worker.rs:4009-4031](../src/company_os/http_worker.rs) |
| I14 | indicator · trace | tool cycle journal: `ToolClaim` / `ToolResult` checkpoints per call, lease-bound | [tool_cycle_journal.rs:22-106](../src/company_os/tool_cycle_journal.rs) |
| I15 | indicator · contract diff | task terminal binding and receipt chain: `tasks.terminal_run_id`, `terminal_generation`, hash-chained `company_terminal_receipts`, `company_verify_terminal_receipt_chain` | SQL; verifier is called only by [scripts/company-os-ledger-role-adversarial.sh](../scripts/company-os-ledger-role-adversarial.sh) and `paperclip_parity.rs`, not by market readiness |
| I16 | indicator · human review | operator names the failure cause from the receipt alone | investigation record on the bead (hsm-6j5k) |
| I17 | indicator · model grade | `run_failure_events.failure_class` with `confidence` from classifier v1 | table `run_failure_events` (682 rows, mean confidence 0.71) |
| C1 | criterion · production outcome | a human had to reconcile or hand-cancel a stranded run | `company_agent_run_terminal_reconciliation_receipts` (22), `company_agent_run_lifecycle_classification_receipts` (1,138) |
| C2 | criterion · production outcome | a downstream ledger settled the same generation twice (Beads close applied twice, spend finalized twice) | no production join exists today |
| C3 | criterion · human-labelled | investigation cost to name the cause of a failed run from the ledger | hsm-6j5k: six investigation runs, two retracted root causes |
| C4 | criterion · production outcome | task terminal while a linked external close is unsettled | trigger violations (`23514 linked task terminal settlement refused`) and break-glass receipts |
| M1 | manipulation | lease heartbeat plus generation compare-and-set on every lifecycle write | [http_worker.rs:244-284](../src/company_os/http_worker.rs) |
| M2 | manipulation | reclaim with bounded refusals, then dead-letter (run → error, task → waiting_admin) | [http_ops.rs:2421-2470, 3252-3270](../src/company_os/http_ops.rs) |
| M3 | manipulation | receipt and status in one transaction; projections suppressed if it fails | [http_worker.rs:2468-2517, 6832](../src/company_os/http_worker.rs) |
| M4 | manipulation | durable cancel: `cancel_requested_at` observed by the heartbeat, 15 s grace, host settles `cancelled` | [http_worker.rs:2078-2145](../src/company_os/http_worker.rs) |
| M5 | manipulation | DB triggers: promote exact `settlement_pending` run; refuse linked terminal without settled closes; append-only receipts; one canonical running run per task | migrations `20260726020000`, `20260728010000`, `20260729235950`, `20260809164000` |
| X1 | context | writer lane: `hsm`, `hsm_auto`, `external_adapter` (canonical) vs `worker-dispatch*` (observational, forbidden from task authority), `zeron-desktop`, `news_digest`, `vendor_cli` backend | `agent_runs.external_system`, `meta->>'task_lifecycle_authority'`, receipt `backend` |
| X2 | context | schema era of the row: pre-generation (< 2026-07-14), pre-lease (< 2026-07-17), pre-settlement-guard (< 2026-07-26), pre-reason-fix (< 2026-09-02 22:33) | `started_at` |
| X3 | context | deployed binary vs HEAD (receipt shape depends on which writer compiled it) | not recorded in any receipt today |
| X4 | context | tenant size and traffic mix | `company_id` |
| X5 | context | test databases vs shared dev vs production | database URL lane |

---

## C. Edge inventory (laws)

Types: facet-of, converges-with, discriminates-from, predicts, causes, precedes, mediates, moderates, contaminates, games. Status: stipulated | theory | estimated | unknown.

| # | from → to | type | sign / shape | band | status | rationale |
| --- | --- | --- | --- | --- | --- | --- |
| E1 | L-U → L-TSI | facet-of | + | strong | stipulated | definitional |
| E2 | L-L → L-TSI | facet-of | + | strong | stipulated | definitional |
| E3 | L-R → L-TSI | facet-of | + | strong | stipulated | definitional |
| E4 | L-F → L-TSI | facet-of | + | moderate | stipulated | fidelity needs an observer outside the writer; weaker by design |
| E5 | M1 → L-U | causes | + | strong | observed-in-repo | heartbeat and reclaim SQL fenced on `worker_lease_generation`; promotion requires the exact run |
| E6 | M1 → L-L | causes | + step: zero effect when lease is NULL | strong (leased) / null (lease-less) | estimated | reclaim predicate is `worker_lease_expires_at <= NOW()`; all 57 running rows have a NULL lease, so none is reclaimable |
| E7 | M2 → L-L | causes | + | moderate | estimated | one dead letter observed (2026-09-05, run `91b2e43c`, five `host_model_authority_invalid` refusals) |
| E8 | M3 → L-R | causes | + | strong | observed-in-repo | receipt and status share `tx`; `native_worker_required_receipt_terminal_failure_rolls_back_success` |
| E9 | M4 → L-L | causes | + | moderate | theory | durable cancel proven by tests, not yet observed in the snapshot (`cancel_requested_at` NULL on every running row) |
| E10 | M5 → L-U | causes | + | strong | observed-in-repo | `GET DIAGNOSTICS promoted <> 1` raises 23514; `uq_agent_runs_one_canonical_running_per_task` |
| E11 | I2 → L-U | converges-with | + | strong | observed-in-repo | four independent duplicate-terminal oracles across three modules |
| E12 | I9 → L-U | converges-with | + | strong | estimated | 0 of 300 most recent runs drift from their trigger-written history; the writer of the history is the DB, not the worker |
| E13 | I1 → L-R | converges-with | + | strong | estimated | 1 violation: a `success` row from 2026-07-30 with `finished_at` NULL; 0 non-terminal rows with `finished_at` |
| E14 | I5 → L-R | converges-with | + | strong | estimated | native lane since 2026-08-01: 125 of 126 terminals have an `execution_complete`; the 126th is the dead-lettered run, whose receipt is an `execution_dead_letter` event |
| E15 | I6 → L-R | converges-with | + | strong | estimated | 0 of 180 non-success receipts carry `reason`; 0 of 2 written after the fix commit |
| E16 | I3 → L-L | converges-with | − | strong | estimated | 57 zombies, oldest 2026-04-15, only 2 with any later task event |
| E17 | I4 → L-L | converges-with | + | moderate | estimated | 1 dead letter, 22 reconciliation receipts |
| E18 | I11 → L-L, L-U | converges-with | + | moderate | observed-in-repo, needs-runtime | contract pins the assertions; the live proof is operator-gated |
| E19 | I7 → L-F | converges-with | + | moderate | estimated | 3 of 679 joined rows disagree (`status=error`, `outcome=success`); shares the writer with the status row for native runs |
| E20 | I17 → L-F | converges-with | + | weak | estimated | classifier v1, confidence 0.71; drifts with classifier version |
| E21 | I16 → L-F, L-R | converges-with | + | strong | needs-human-label | hsm-6j5k is one labelled case |
| E22 | L-R → I8 | predicts | mismatch when the receipt transaction fails | weak | theory | line 6832 suppresses projections on receipt failure; 2 of 747 snapshots say `running` while the run says `error` |
| E23 | L-TSI ↔ N1 | discriminates-from | independent | — | observed-in-repo | 0 of 791 terminal tasks bind a `terminal_run_id`; runs succeed on open tasks; runs run on cancelled tasks |
| E24 | N2 → L-TSI | precedes | a generation exists only if admitted | — | observed-in-repo | 40,861 refusals, 0 runs created; subagents are the exception (E28) |
| E25 | L-TSI ↔ N3 | discriminates-from | independent | — | hypothesized | no per-call authority receipt keyed by generation was found; independence cannot yet be tested |
| E26 | N4 → L-F | contaminates | − | strong now | estimated | native lane since 2026-08-01 is 123 error : 3 success, one cause (`host_model_authority_invalid`); fidelity estimates are about provider config |
| E27 | N4 → I13 | contaminates | + cadence | strong | estimated | 40,861 refusal receipts from 3 tasks in 10 days (6,670 on 2026-09-04): the count measures the retry loop, not distinct refusals |
| E28 | N2 → L-TSI (subagents) | mediates | admission failure becomes an `error` terminal | moderate | observed-in-repo | child run exists before subagent admission; failure settles it ([subagent_admission.rs:237-380](../src/company_os/http_worker/subagent_admission.rs)); parent lane refuses before any row exists |
| E29 | X1 → any status aggregate | contaminates | ± | strong | observed-in-repo | 1,165 observational `worker-dispatch*` rows share the `success` vocabulary while a trigger forbids them task authority |
| E30 | X2 → L-U, I3 | moderates | unit missing | strong | estimated | 383 of 383 multi-success runs lack a generation; all 57 zombies predate leases or belong to observational lanes |
| E31 | X3 → I6 | moderates | − | unknown | hypothesized | post-fix receipts lack `reason` and `terminal_fingerprint`; either the running binary predates `7b2b9f2a` or the second `execution_complete` emitter ([execution_controller.rs:1836](../src/company_os/execution_controller.rs)) wrote them |
| E32 | I13 → N2 | converges-with | + | strong | observed-in-repo | payload carries `reason`, `http_status`, `detail`, `requested_actor` |
| E33 | I14 → N3 | converges-with | + | moderate | observed-in-repo | claim and result per call; arguments redacted |
| E34 | I15 → N1 | converges-with | + | moderate | estimated | 67 hash-chained receipts, all `terminal_settled/done`, dated 2026-04-25 to 2026-08-28, none matched by a task that still holds `terminal_run_id` |
| E35 | L-L → C1 | predicts | − | strong | estimated | every reconciliation receipt is a human closing what liveness did not |
| E36 | L-U → C2 | predicts | − | strong | theory | economics dedupes by terminal receipt (I12); no production join exists to confirm zero double settlement |
| E37 | L-R → C3 | predicts | − | strong | needs-human-label | absent reason cost six runs and two wrong root causes |
| E38 | L-F → C4 | predicts | − | moderate | theory | guard raises before a mismatched close; break-glass leaves a receipt |
| E39 | KPI on I3 → L-F | games | blanket cancel lowers zombies while destroying fidelity | — | theory | cancelled runs have 0 traces; a `cancelled` terminal is unfalsifiable by I7 |
| E40 | KPI on I6 → L-R | games | the unspecified-reason marker counts as a reason | — | theory | count the marker as a failure or the metric saturates at 100% |
| E41 | KPI on I5 → L-R | games | empty receipts satisfy the join | — | theory | require `status`, `dispatch_generation`, and `reason`-or-success in the payload |

Required-edge check: convergent indicators without a shared method: I9 (DB trigger history) vs I5 (worker-written receipt) vs I11 (crash probe) ✔. Discriminant neighbors: N1, N2, N4 with data; N3 hypothesized ✔. Criterion outside the test set: C1, C3 ✔. Contamination: E26, E27, E29, E31 ✔.

---

## D. Multitrait–multimethod slice

Traits: **T1** TSI (focal) · **T2** task completion (N1) · **T3** admission legitimacy (N2).
Methods: **(a)** SQL contract probes over the ledger · **(b)** test oracles · **(c)** writer-independent history (lifecycle trigger events, traces) · **(d)** production outcomes (dead letters, reconciliation receipts) · **(e)** human label.

| cell | expectation | today |
| --- | --- | --- |
| T1(a) vs T1(b) | high (same trait, different method) | **disagree**: tests exist for U and R (not executed in this session); ledger shows R failing (I6 0/180) and L failing (I3 57) |
| T1(a) vs T1(c) | high | agree on U (I9 0/300) and mostly on F (I7 3/679) |
| T1(a) vs T1(d) | high | agree on L: 57 zombies, 22 reconciliations, 1 dead letter |
| T1(a) vs T2(a) | low (different traits, same method) | low: success runs with open tasks; terminal tasks with no bound run |
| T1(a) vs T3(a) | low | low: refusals create no runs |
| T2(a) vs T3(a) | low | low |
| T1(b) vs T2(b) | low | low: settlement tests never assert task closure, `company_bead_close_requires_pending_task` tests never assert run status |

Mono-method inflation to call out:

- `agent_runs.status`, `task_run_snapshots.run_status`, `agent_run_traces.outcome`, and the `execution_complete` receipt are all written by the same native-worker transaction ([http_worker.rs:2414-2517](../src/company_os/http_worker.rs)). Their agreement is one writer agreeing with itself. Only the lifecycle trigger history (I9), the crash probe (I11), the reclaimer (I4), and humans (I16) are writer-independent.
- Every status value passes through `RunStatus::parse_agent_run` ([run_status.rs:106](../src/company_os/run_status.rs)); vocabulary agreement across tables proves nothing about disposition.
- All quantitative indicators read one Postgres. A blanked table (RLS with no tenant context) or a stale binary makes every cell green or every cell red together (proxy collapse).

---

## E. Operationalization map

Window W for liveness: lease TTL 5 min + heartbeat 60 s + reclaim tick; use **15 minutes** for leased rows and **24 hours** for the observational reconciliation rule already in the schema.

| indicator | formula or probe | window / filters | known confounders |
| --- | --- | --- | --- |
| I1 | `count(*) where status in (success,error,cancelled,waiting) and finished_at is null` and the converse for `running, deferred, settlement_pending` | whole table; report by `external_system` | `deferred` was added 2026-07-31; `waiting` is terminal by decision, not by name |
| I2 | test suite pass/fail | per commit | sqlx tests need the five lane URLs; a green suite says nothing about the deployed binary |
| I3 | `status='running' and (worker_lease_expires_at is null or worker_lease_expires_at < now() - W) and not exists (task_events after started_at + W)` | report leased vs lease-less separately | pre-lease rows (< 2026-07-17); observational lanes; `console_heartbeat` and `live-http-e2e` rows are not work |
| I4 | counts of `reclaim_refusals >= max`, `automation_dead_letters kind='native_worker_reclaim'`, `task_events type='execution_dead_letter'`, reconciliation receipts | per day | reclaim covers only `external_system='hsm'`; refusals caused by N4 inflate the count without any settlement defect |
| I5 | terminal run has an `execution_complete` **or** `execution_dead_letter` event with `payload->>'run_id' = id` and `payload->>'dispatch_generation' = meta->>'dispatch_generation'` | `external_system in (hsm, hsm_auto)`, `started_at >= 2026-08-01` | receipts before 2026-05-22 do not exist; `vendor_cli` receipts omit `dispatch_generation` checks unless enforced |
| I6 | non-success `execution_complete` with `btrim(payload->>'reason') <> ''` and `reason <> NATIVE_TERMINAL_REASON_UNSPECIFIED`; the marker counts as a failure with its own bucket | events after the deploy timestamp of `7b2b9f2a` | binary staleness (X3); second emitter in `execution_controller.rs`; `summary` is the agent's last reply, not the cause |
| I7 | `agent_run_traces.outcome <> agent_runs.status` for joined runs | terminal runs with a trace | cancelled runs have no trace (0 of 63); trace coverage of success is 394 of 1,151 |
| I8 | `task_run_snapshots.run_status <> agent_runs.status`, excluding the documented `cancelled → error` projection | all snapshots | snapshots are fenced on `dispatch_generation`; a re-dispatch leaves the old snapshot untouched by design |
| I9 | `company_run_lifecycle_projection_drift` over all runs (the readiness script) | whole table | `company_projection_rebuild_authorized('run')` bypasses the trigger; a rebuild is a legitimate cause of zero history |
| I10 | test suite | per commit | as I2 |
| I11 | five-loop proof `--preflight` then live run | per release | seven gates including an adopted company model; `HSM_HARNESS_TOOL_CHECKPOINT_DIR` must be set or every mutating tool is refused while heartbeats look alive |
| I12 | test | per commit | test-only; no production join |
| I13 | `dispatch_refused` events deduplicated by `(task_id, payload->>'reason', date_trunc('hour', created_at))` | per day | raw count is retry cadence (E27) |
| I14 | `ToolClaim` without matching `ToolResult`; claims marked `destructive` | per run | journal is lease-bound; a lost lease drops the tail |
| I15 | `tasks.terminal_run_id is not null` among terminal tasks; `company_verify_terminal_receipt_chain(company_id).valid` | per company | binding is set only on the linked-Beads path; unlinked tasks close without it (0 of 791 today) |
| I16 | operator finds the cause from the receipt alone: yes / no / wrong | per investigated failure | needs a labelled set; today n = 1 |
| I17 | `failure_class` distribution and mean `confidence` | per week | classifier version; `feedback_blocker` source is a different population |

---

## F. Predicted pattern (pre-registered)

**Patterns that support the construct**

- P1 · Uniqueness. Zero `(run_id, dispatch_generation)` pairs with two terminal receipts of different `status`, in the ledger and under the concurrent settle × cancel × reclaim property test. Any pair with two receipts must be an acknowledged replay with identical `terminal_fingerprint`.
- P2 · Liveness. The leased zombie count is zero within W. The lease-less count stays flat at 57 until a receipted reconciliation pass runs; if it grows, a live writer path still creates lease-less `running` rows and E6 is wrong about scope.
- P3 · Receipt completeness. I5 stays at 100% once `execution_dead_letter` counts as a receipt. I6 reaches 100% for events written by a binary at or after `7b2b9f2a`; the current 0 of 2 predicts either a stale binary or the second emitter, and one rebuilt failing run decides which.
- P4 · Fidelity. I7 disagreements stay under 1% and sit in rows older than 2026-07-26; a post-guard disagreement is a defect, not noise.
- P5 · Discriminant. Task-completion rate and TSI move independently across releases (E23); refusal receipts rise while runs created stays zero during a provider outage (E24, E27).

**Patterns that kill it**

- K1 · One generation, two `execution_complete` events with different `status`, or a promotion that reports two rows: U is false and the DB guard is bypassable.
- K2 · I1 violations grow past the single 2026-07-30 row: a writer settles outside the helper and the "recorded once, completely" claim fails.
- K3 · I9 drift greater than zero without an authorized rebuild: the authoritative row was mutated outside the trigger and provenance is gone.
- K4 · I3 falls to zero while I7 disagreement rises and the cancelled share jumps: the zombie KPI was gamed by blanket cancel (E39).
- K5 · Task completion rises while `terminal_run_id` coverage stays at zero: "done" and "settled" are different constructs and TSI must not be sold as a completion signal.
- K6 · I6 reaches 100% but C3 does not fall: the reason field is filled with text that does not name a cause (the marker, or the agent's reply).

**Identity rules for agents**

- One `(run_id, dispatch_generation)` → at most one terminal; a replay is acknowledged, not re-settled.
- Receipt present ⇔ terminal recorded; the receipt names `status`, and `reason` whenever status ≠ success.
- `status ∈ {success, error, cancelled, waiting}` ⇔ `finished_at` set; `settlement_pending` ⇒ `task_id` set ∧ `finished_at` NULL.
- A canonical `success` on a linked task is not terminal until the exact run is promoted; `waiting` is a terminal handoff, not a pause; `deferred` is the only park.
- `cancelled` projects to `error` in snapshots (lossy by design) and must not be read back as a failure of the worker.

---

## G. Threats

| threat | how it shows up here | mitigation |
| --- | --- | --- |
| Underrepresentation | 383 success runs with no generation; 0 traces for cancelled; observational lanes excluded; `vendor_cli` receipts lack fields | report per lane and era; never pool eras |
| Construct-irrelevant difficulty | 123 of 126 recent native terminals fail for one provider-config reason | stratify by `payload->>'reason'`; exclude N4-caused errors from fidelity estimates |
| Leak between test and deployment | tests and production share trigger code, so a passing test is read as a live guarantee; the ledger contradicts the green test for `reason` | stamp `build_sha` into every receipt; gate on ledger probes, not suites |
| Rater / model drift | `run_failure_events` classifier v1, confidence 0.71 | version the classifier in the row (already) and never trend across versions |
| Flaky oracles | sqlx tests race on shared roles; dispatch-future stack overflow blames a random test | run settlement tests serially; keep the property test in its own binary |
| Proxy collapse | every indicator reads one Postgres; RLS blanking or a stale binary flips all cells together | one writer-independent probe per facet (I9, I11, I16) |
| Target gaming | E39, E40, E41 | count the marker as failure; require fingerprint and generation in receipts; audit the cancelled share |
| Distribution shift | new lanes (`zeron-desktop` reconciled by grant expiry, `news_digest`, subagents) settle through different paths | a lane joins the population only after it emits the same receipt shape |
| Temporal leakage | reconciliation receipts written at migration time judge older runs with later knowledge | `outcome_inferred = FALSE` is enforced by CHECK; keep it |

---

## H. Graph

Latents are rectangles, indicators ellipses, criteria diamonds, context hexagons.

```mermaid
flowchart LR
  subgraph TSIbox[Terminal Settlement Integrity of a dispatch generation]
    TSI[TSI]
    U[U · uniqueness]
    L[L · liveness]
    R[R · receipt completeness]
    F[F · disposition fidelity]
  end
  U -->|facet-of| TSI
  L -->|facet-of| TSI
  R -->|facet-of| TSI
  F -->|facet-of| TSI

  N1[N1 task completion]
  N2[N2 admission legitimacy]
  N3[N3 tool-authority compliance]
  N4[N4 provider availability]
  TSI -. discriminates .- N1
  N2 -->|precedes| TSI
  TSI -. discriminates .- N3
  N4 -->|contaminates| F

  I2([I2 duplicate-terminal tests]) --> U
  I9([I9 lifecycle replay drift]) --> U
  I3([I3 zombie census]) --> L
  I4([I4 reclaim and dead-letter receipts]) --> L
  I11([I11 five-loop crash probe]) --> L
  I5([I5 receipt-per-terminal join]) --> R
  I6([I6 reason retention]) --> R
  I1([I1 status-row invariants]) --> R
  I7([I7 trace-outcome agreement]) --> F
  I17([I17 failure classifier]) --> F
  I13([I13 refusal receipts]) --> N2
  I14([I14 tool cycle journal]) --> N3
  I15([I15 terminal binding and receipt chain]) --> N1

  C1{C1 human reconciliation}
  C2{C2 double settlement downstream}
  C3{C3 diagnosis cost of a failure}
  C4{C4 linked-close mismatch}
  L -->|predicts −| C1
  U -->|predicts −| C2
  R -->|predicts −| C3
  F -->|predicts −| C4

  X1{{X1 writer lane}}
  X2{{X2 schema era}}
  X3{{X3 deployed binary}}
  X1 -. moderates .-> I3
  X2 -. moderates .-> U
  X3 -. moderates .-> I6
  N4 -. contaminates .-> I13
```

---

## I. Scorecard (1–5)

| dimension | score | why |
| --- | --- | --- |
| Definitional sharpness | 4 | four facets, a named unit, and an invariant per facet; F still leans on "what happened" without a written observer contract |
| Neighbor separation | 4 | task completion, admission, provider availability separated with data; tool authority only argued |
| Indicator independence | 2 | status, snapshot, trace, and receipt share one transaction; only I9, I11, I16 are writer-independent |
| Criterion realism | 3 | C1 has 22 real receipts; C3 has one labelled incident; C2 and C4 have guards but no production join |
| Gaming resistance | 3 | append-only, hash-chained, generation-fenced writes resist tampering; the marker-as-reason and blanket-cancel games are open |
| Operational completeness | 3 | L has no mechanism for lease-less rows; R has a test but no ledger gate; U has no unit on 383 historical rows |
| Decision safety | 2 | the passing test and the live ledger disagree on `reason`; 57 zombies are invisible to the reclaimer; two receipt emitters with different shapes |

---

## J. Findings

| id | class | finding | fix |
| --- | --- | --- | --- |
| F-NOM-001 | hole | 57 `running` rows, all with `worker_lease_expires_at` NULL, 41 canonical `hsm` rows from 2026-05-02 to 2026-07-19; the reclaimer's predicate `worker_lease_expires_at <= NOW()` never matches NULL, so liveness has no mechanism for them; only 2 of 57 tasks saw any later event | run `company_reconcile_stale_canonical_running_agent_runs` as a receipted operator action (it ran once, at migration `20260729235950`), then add a lease-less census to market readiness with an expected value of 0 |
| F-NOM-002 | overclaim | `every_non_success_terminal_receipt_carries_a_reason` exists in the suite (not executed here), yet 0 of 180 non-success receipts in the ledger carry `reason`, including the 2 written on 2026-09-03 after the fix commit `7b2b9f2a` (2026-09-02 22:33) | stamp `build_sha` into receipts; gate on I6 over the ledger, not on the unit test; decide whether the second emitter ([execution_controller.rs:1836](../src/company_os/execution_controller.rs)) must call `native_terminal_receipt_reason` |
| F-NOM-003 | jangle | six things are called a receipt: `execution_complete` task event, `run_execution_events` row, hash-chained `company_terminal_receipts`, lifecycle classification receipts, terminal reconciliation receipts, prompt receipts; only one is hash-chained and only one carries `reason` | name them by guarantee in docs and code comments: *terminal receipt* (worker, same-tx), *settlement receipt* (task-level, chained), *reconciliation receipt* (human, append-only) |
| F-NOM-004 | jingle | `success` on 1,165 observational `worker-dispatch*` rows means "a mirror row finished"; on canonical rows it means a settled generation; any success rate over `agent_runs` mixes them | every aggregate filters `task_lifecycle_authority <> 'none'`; expose the filter in the console query, not in the reader's head |
| F-NOM-005 | jingle | "terminal" means `{done, closed, cancelled}` on tasks, `{waiting, success, error, cancelled}` on runs, `{done, closed}` on settlement receipts, and snapshots have no `cancelled` at all | one vocabulary table in `run_status.rs` and `task_state.rs` cross-referenced from the settlement docs; console labels chosen from it |
| F-NOM-006 | missing unit | 383 of 383 success runs on multi-success tasks predate `dispatch_generation`; U cannot be evaluated on them, and counting them as either passes or violations is wrong | exclude pre-2026-07-14 rows from every U statistic; report the exclusion count |
| F-NOM-007 | missing criterion | no production join proves zero double settlement downstream (C2); `company_verify_terminal_receipt_chain` exists but only the adversarial script calls it | add a readiness check: chain valid for every company, and `count(*) > 1` of terminal receipts per `(run_id, dispatch_generation)` equals 0 |
| F-NOM-008 | hole | `terminal ⇒ finished_at` is not a DB constraint; one `success` row (2026-07-30) has `finished_at` NULL | repair the row through a receipted reconciliation, then add `CHECK ((status IN (...terminal...)) = (finished_at IS NOT NULL))` on `agent_runs_stored` |
| F-NOM-009 | contamination | 40,861 `dispatch_refused` receipts from 3 tasks in 10 days, one reason (`host_model_authority_invalid`); the count is the auto-dispatch cadence | dedupe view by `(task_id, reason, hour)`; alarm on the deduped count and on the raw rate separately |
| F-NOM-010 | overclaim | the exact-run binding (`tasks.terminal_run_id`, `terminal_generation`) is the schema's strongest uniqueness guard and is populated on 0 of 791 terminal tasks; it exists only on the linked-Beads close path | either bind the run on the unlinked close path too, or stop describing task closure as run-settled |
| F-NOM-011 | contamination | 2 snapshots read `running` while the run is `error`; readers of `task_run_snapshots` see live work that is dead | reconcile snapshots from the lifecycle history; add I8 to the drift gate |
| F-NOM-012 | method gap | cancelled runs have no trace (0 of 63), so fidelity of `cancelled` is unmeasurable by I7 | use lifecycle events as the observer for cancel; require the cancel receipt to name `cancel_requested_by` |
| F-NOM-013 | irrelevant difficulty | native lane since 2026-08-01 is 123 error : 3 success with one provider-config cause | stratify every fidelity and reason statistic by refusal reason before reading it |

---

## K. Instrumentation backlog (cheapest first)

1. **Zombie census as a readiness check.** One SQL statement (I3, leased and lease-less separately). Falsifies E6's scope claim the first time a lease-less `running` row appears after the reconciliation pass.
2. **Reason-retention probe over the ledger with a build stamp.** Add `build_sha` to the terminal receipt payload; assert I6 = 100% for events after the stamp. Falsifies F-NOM-002's "stale binary" branch in one rebuilt failing run.
3. **`finished_at` CHECK after repair.** Falsifies I1 forever at write time.
4. **Per-generation receipt cardinality join.** `count(*) <= 1` of terminal receipts per `(run_id, dispatch_generation)` and `company_verify_terminal_receipt_chain` per company in market readiness. The cheapest production evidence for C2.
5. **Twin-observer disagreement list.** Lifecycle-event terminal snapshot vs trace outcome vs task-event status, emitted as rows, not a rate. The first post-guard disagreement is a defect to read, not a number to trend.
6. **Property test: settle × cancel × reclaim on one generation.** Extend `settlement_wins_over_concurrent_generic_telemetry` to three concurrent writers; assert one terminal and one receipt.
7. **Crash inside the settlement transaction.** Five-loop proof variant that kills the console between receipt insert and status update; assert atomicity from the lifecycle history.
8. **Refusal dedupe view.** Ships F-NOM-009 and makes I13 usable for N2.
9. **Human label set for C3.** Thirty error terminals, operator names the cause from the receipt alone; time and correctness recorded on the bead.
10. **Receipt-shape contract test for every emitter.** One test that loads each `execution_complete` writer and asserts the same required keys; kills the second-emitter branch of F-NOM-002.

---

## L. Use in gates

Decision safety is **2 of 5**, so the construct as a whole must not be a merge, ship, or autonomy gate.

What may be gated today, because each is an invariant with its own oracle:

- **U as a merge gate:** the duplicate-terminal tests (I2, I10) and the DB triggers (M5) are already contract tests; keep them blocking.
- **I9 (lifecycle drift) as a readiness gate:** already in `company-os-market-readiness.sh`; keep it.

What must stay dashboard or triage until the backlog lands:

- **L:** the zombie census is triage until the lease-less rows are reconciled and the census holds at zero for a full window.
- **R:** reason retention is a dashboard until I6 is measured over the ledger with a build stamp and holds at 100%.
- **F:** research only until a labelled set exists (C3) and cancel has an observer.

What TSI must not authorize even after the backlog: task completion decisions (N1), agent autonomy over successor-generation dispatch without a human (needs L and R at 100% for 14 days on the deployed binary), and any per-agent or per-model ranking (the unit is a generation in a lane, never an agent).
