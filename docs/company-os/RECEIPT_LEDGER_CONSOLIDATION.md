# Receipt Ledger Consolidation

Status: inventory complete. Batch 1 is in progress (see [Batch status](#batch-status)).
Owner: receipt-ledger audit lane, 2026-10-06. Base commit: `2369440e`.

Session 28 (Codex, 2026-10-04) proposed collapsing the "104 event/receipt
tables" into the governed ledger, `governance_events_stored`. Only one table
moved:

- `20261004030000__governance_receipt_family.sql` added a `family` column.
- `20261004040000__review_delivery_governance_receipts.sql` moved
  `company_review_delivery_receipts` into the ledger.

The second migration is the pattern every later move follows:

1. **Backfill.** Copy each old row into the ledger with
   `payload = to_jsonb(row) - id - company_id - created_at || {schema}`.
2. **Verify.** A `DO` block proves the backfill is lossless.
3. **Keep uniqueness.** Each old UNIQUE constraint becomes a unique partial
   index on the ledger.
4. **Guard.** A guard trigger re-states the old CHECK constraints and foreign
   keys.
5. **Project.** The old name becomes a view over `governance_events_stored`
   for existing readers.

This document classifies every candidate table and records the plan for the
tables that are left.

## Method

- **Candidates.** Every `CREATE TABLE` in `migrations/` whose name matches
  `_events`, `_receipts`, `_log`, `_audit`, `_ledger`, `_journal`, `_history`,
  `_outbox`, `_trail`, `_transitions` or `_attestations`. That gives 124
  tables, of 510 created tables in total.
  - Session 28's figure of 104 counted a narrower name set. The extra 20 are
    outboxes, journals and transition logs, which are classified here too so
    nothing is skipped silently.
  - `governance_events` is listed under its view name. The real table is
    `governance_events_stored`.
- **Writers and readers.** Found with `INSERT INTO <t>` and `FROM|JOIN <t>`
  across `src/ crates/ services/ scripts/ web/ tests/ research/ native/` at
  `2369440e`.
  - "Production" excludes files under `tests/`, `*_tests.rs`, `tests.rs`,
    fixtures and proof scripts.
  - Inline `#[cfg(test)]` modules inside production files are not separated
    out, so treat the counts as an upper bound.
  - "SQL fns in N migr." means plpgsql functions or triggers defined in N
    migrations also write the table.
- **Shape flags**, read from the DDL:
  - `aggver`: per-aggregate `aggregate_version`
  - `seq`: per-parent sequence
  - `hash`: digest or hash columns
  - `sig`: signatures
  - `snapshot`: whole-row snapshot
  - `NOCOMPANY`: no `company_id`
  - `FKIN:n`: the table is the target of foreign keys from n migrations
- **\*Live inserts.** `pg_stat_user_tables.n_tup_ins` on the operator database
  (5432, read-only), counted since the last stats reset.
  - Most tables read 0 because of that reset, so this is a lower bound on
    volume, not a measure of it.
  - Exact `count(*)` on 5432 was not run.

## Classes

- **A: safe to move.** Company-scoped, append-only receipts or logs.
  - Not a foreign-key target, not a stream that defines its own order, and not
    on a per-request hot path.
  - Every constraint the table enforces can be re-stated by a guard on the
    ledger.
- **B: must stay separate.** Each B table carries one or more reason codes:

| Code | Meaning |
|---|---|
| `LEDGER` | The ledger itself, or the journal hash-chain infrastructure around it. |
| `ES` | Event-sourced aggregate stream: the source of truth for a projection, written by the projection's own trigger in the same statement. <br>• Carries a per-aggregate `aggregate_version`, replay functions, checkpoints and snapshot-identity guards. <br>• Moving it rewrites the event-sourcing core for no gain. |
| `HOT` | Per-request hot path (every LLM, tool or memory call). The ledger's guard chain and journal enqueue would sit on that path. |
| `CHAIN` | Hash chain or signature whose validity depends on the row's own ordering, digest or record-time `created_at`. |
| `SEQ` | Per-parent `sequence` (UNIQUE parent+sequence) that defines stream order for readers. |
| `STATE` | Mutable state, outbox, lease or head row. Not a receipt. |
| `FKIN` | Target of foreign keys. A ledger family cannot be an FK target. |
| `PIN` | RESTRICT foreign keys pin `agent_runs` or `tasks`. A ledger row cannot carry that pin. |
| `SCOPE` | `company_id` is nullable or absent, or the row must outlive its company. The ledger requires `company_id` and cascades on company deletion. |
| `RETENTION` | Cascades with parent rows that a collector deletes, or is compacted. The ledger never deletes. |
| `PROJECTION` | Already a domain projection keyed by a governance receipt. |

- **C: dead.** No reader or writer outside `migrations/`. Dropped only with
  evidence from the grep.

## Counts

| Class | Tables |
|---|---|
| Moved earlier (20261004040000) | 1 |
| A, batch 1 (20261006040000, family `projection_repair`) | 4 |
| A, remaining | 6 |
| B, stays separate | 112 |
| C, dead | 1 |
| **Total inventoried** | **124** |

The A set is small for a structural reason. 44 of the 124 tables are
event-sourced aggregate streams (`ES`), and those *are* the governed
event-sourcing model, not duplicates of it. Most of the rest are outboxes,
signed or chained streams, or foreign-key targets. The duplication session 28
saw sits mostly in the stand-alone receipt tables. The projection-repair
family alone is four copies of the same receipt shape, with about 30 writers.

## Batch status

### Batch 1: `projection_repair` (migration `20261006040000`)

| Old relation | Ledger `action` | `subject_type` / `subject_id` |
|---|---|---|
| `company_projection_repair_receipts` | `projection_repair_receipt` | aggregate_kind / aggregate_id |
| `company_workflow_frame_projection_repair_receipts` | `workflow_frame_projection_repair_receipt` | `workflow_frame` / frame_id |
| `company_run_fork_projection_repair_receipts` | `run_fork_projection_repair_receipt` | aggregate_kind / aggregate_id |
| `company_tool_cycle_journal_head_repair_receipts` | `tool_cycle_journal_head_repair_receipt` | `tool_cycle_journal_head` / run_id |

**Writers.** About 30 hsm_admin-gated SECURITY DEFINER `company_rebuild_*`
functions, all with the same shape: a plain `INSERT` into the old relation,
then a read-back. None use `ON CONFLICT`, `RETURNING` or `%ROWTYPE`.

**The write path.** Each old name becomes a `security_invoker` view.
- An `INSTEAD OF INSERT` trigger on the view
  (`company_projection_repair_receipt_append`) writes the row into
  `governance_events_stored`. It is the only write path.
- The repair functions and their `_legacy_v17` copies stay byte-for-byte
  unchanged. Proof scripts compare those copies by md5.

**Guard** (`company_projection_repair_governance_guard`). It re-states:
- the old CHECKs and column types;
- the exact payload key set;
- the tool-cycle head foreign key, checked at insert time.

**Owner-only rule.** The guard also requires `current_user` to be the owner of
the ledger.
- Before the move, only the owner (the definer functions) could insert repair
  receipts.
- `hsm_company_runtime` holds INSERT on `governance_events`. Without the owner
  check it could forge a repair receipt.

**Aggregate-kind domain.** The guard derives it from
`company_event_schema_registry_kind_chk`.
- The event-sourcing migrations used to widen
  `company_projection_repair_receipts_kind_chk` in lockstep with that
  constraint.
- Future migrations that widen the domain must drop
  `('company_projection_repair_receipts', …)` from their constraint loop. The
  relation is a view now and has no constraint to rewrite.

**Uniqueness.** Each old UNIQUE becomes a unique partial index on
`(company_id, subject…, request_id)`. The index uses the same expressions as
the view columns, so the functions' read-back stays index-backed.

**Verification inside the migration.** Two `DO` blocks:
- a lossless backfill check, field by field, as in 040000;
- the moved rows, saved to a temp table before the `DROP`, must equal the new
  projection under `EXCEPT` in both directions.

**What is gained.** The receipts join the company journal hash chain
(`company_journal_tables` lists `governance_events_stored`). The four old
tables were never journaled.

**Lost on purpose.**
- The `ON DELETE CASCADE` from `company_tool_cycle_journal_heads` to its repair
  receipts. Heads are deleted only by company cascade, which the ledger
  already follows.
- Per-table RLS on the run-fork and frame receipts. The `security_invoker`
  views apply the ledger's own row-level policy instead.

## Remaining class A: exact plan

Each move is one migration and one commit, following batch 1 and 040000:
backfill, verifier, unique partial index, guard, projection view under the old
name, grants copied from the old table, a sqlx test that the receipt lands in
the ledger and the view returns it, and red/green proof. The list is in
priority order.

1. **`company_review_delivery_sync_events`** → family `review_delivery`, action
   `review_delivery_sync_event`. Completes the 040000 family.
   - Fields: `subject_type='review_delivery_batch'`,
     `subject_id=delivery_batch_id`, `actor=synchronized_by`.
   - Uniqueness: `UNIQUE(company_id, sync_claim_id, sync_claim_generation,
     finding_outcome_id)` becomes a partial index.
   - Guard: re-checks the three RESTRICT foreign keys (sync claim at its fence
     generation, batch connector identity, batch finding) as `EXISTS` lookups
     at insert time.
   - Old `review_delivery_sync_*` trigger: carry its validation into the guard.
   - Writer: switch `review_delivery_store.rs` (the claim-settle transaction) to
     `INSERT INTO governance_events … family='review_delivery'` in the same
     transaction.
   - SQL readers that use `%ROWTYPE` of this relation (migration
     `20260803200000`, the latest-event lookups) keep working against the view.
     Re-read their live bodies with `pg_get_functiondef` before relying on that.
   - The table is journaled. Delete its `company_journal_tables` row in the
     same migration; the journal trigger is dropped with the table.
2. **`company_beads_projection_reconciliation_events`** → family
   `beads_projection`, action `beads_projection_reconciliation`.
   - Fields: `subject_type='beads_reconciliation'`,
     `subject_id=reconciliation_id`.
   - Uniqueness: `UNIQUE(company_id, reconciliation_id, event_type)`.
   - Guard: re-states the revision, summary-size (32 KiB) and error-class
     CHECKs.
   - Writers: switch `bead_correlation.rs` and `flywheel_selector.rs`. Keep
     their `ON CONFLICT DO NOTHING` semantics with
     `ON CONFLICT … WHERE action=…` against the partial index.
   - Journaled: delete its registry row.
3. **`company_eval_instrument_log`** → family `quality_ratchet`, action
   `eval_instrument_changed`.
   - Writer: the dataset-hash trigger from migration `20260806150000`. Replace
     its `INSERT` with a ledger `INSERT`; the definer is the owner, so the
     owner-only guard pattern applies.
   - Reader: `quality_ratchet.rs` reads the view.
4. **`company_template_adoption_events`** → family `template_adoption`.
   - No production writer was found. The only writer is
     `tests/append_only_event_ledgers.rs`; the reader is `http_companies.rs`.
   - Confirm with the owner whether the writer was lost before moving. If it
     was, restoring it is a separate fix.
   - Journaled.
5. **`company_os_demo_events`** → family `investor_demo`.
   - Writers: the `company_os_demo_*` SQL functions in `20260903020000`. Use the
     batch 1 view-with-`INSTEAD OF` pattern so the functions stay unchanged.
   - Foreign keys: `trial_id` and `session_id` cascade with demo trials. The
     guard checks existence on insert. Trial deletion then leaves the
     receipts, which is acceptable for an audit trail but is a behaviour
     change to document.
   - Journaled.
6. **`company_threshold_crossing_events`** → family `resilience`, action
   `threshold_crossing`.
   - Uniqueness: `UNIQUE(company_id, idempotency_key)`.
   - Guard: finite-float, trimmed-text and time-order CHECKs.
     `observed_value` and `boundary_value` are stored as JSON numbers;
     NaN/Infinity are already refused.
   - `recorded_at` uses `transaction_timestamp()`. Keep that by projecting the
     ledger's `created_at`, and default the ledger insert to
     `transaction_timestamp()`.
   - Writers: three files in `company_resilience/`.
   - Lowest priority: resilience decisions read this table on their decision
     path. Measure before moving.

## Class C

`company_analytics_answer_receipts` has no reader or writer outside its own
migration (`20260812050000`). Checked with `git grep` over the whole tree at
`2369440e`, excluding `migrations/`; the only hit is the generated
`config/company-os-tenant-isolation-inventory.v1.json`. It has an FK to
`company_analytics_query_execution_receipts`, an immutable trigger and RLS.

Before dropping it:
- the migration must refuse when the table has rows;
- the tenant-isolation inventory must be regenerated in the same change, or
  `scripts/company-os-tenant-isolation-probe.mjs` will probe a missing table.

That inventory is already stale: generated at `20261003210000`, while the tree
head is `20261005010000`.

## Inventory

| Table | Class | Reason | Production writers | Production readers | Shape flags | Live inserts* |
|---|---|---|---|---|---|---|
| `company_projection_repair_receipts` | A1 | — | —; SQL fns in 26 migr. | — | aggver | 0 |
| `company_run_fork_projection_repair_receipts` | A1 | — | —; SQL fns in 3 migr. | — | aggver | 0 |
| `company_tool_cycle_journal_head_repair_receipts` | A1 | — | —; SQL fns in 1 migr. | — | — | 0 |
| `company_workflow_frame_projection_repair_receipts` | A1 | — | —; SQL fns in 1 migr. | — | aggver | 0 |
| `company_review_delivery_receipts` | DONE | — | — | review_delivery_store.rs | hash FKIN:1 | 0 |
| `company_beads_projection_reconciliation_events` | A | — | bead_correlation.rs, flywheel_selector.rs | bead_correlation.rs, flywheel_selector.rs | — | 0 |
| `company_eval_instrument_log` | A | — | —; SQL fns in 2 migr. | quality_ratchet.rs | hash | 0 |
| `company_os_demo_events` | A | — | —; SQL fns in 1 migr. | — | — | 0 |
| `company_review_delivery_sync_events` | A | — | review_delivery_store.rs | — | hash | 0 |
| `company_template_adoption_events` | A | — | — | http_companies.rs | — | 0 |
| `company_threshold_crossing_events` | A | — | commands.rs, records.rs, thresholds.rs | commands.rs, producers.rs, records.rs +1 | snapshot | 0 |
| `company_analytics_answer_receipts` | C | — | — | — | hash | 0 |
| `company_decision_episode_events` | B | CHAIN | decision_episode_store.rs | decision_episode_store.rs | seq hash FKIN:1 | 0 |
| `company_execution_state_transitions` | B | CHAIN | mod.rs | http.rs, mod.rs | hash FKIN:1 | 0 |
| `company_extension_effect_policy_events` | B | CHAIN | extension_policy.rs | — | seq hash | 0 |
| `company_extension_provider_policy_events` | B | CHAIN | extension_provider_authority.rs | — | seq hash | 0 |
| `company_extension_tenant_rollout_events` | B | CHAIN | extension_rollout.rs | extension_rollout.rs | seq hash | 0 |
| `company_ledger_checkpoints` | B | CHAIN | ledger_checkpoints.rs | company_journal.rs, ledger_checkpoints.rs | seq hash sig FKIN:1 | 4195 |
| `company_os_region_events` | B | CHAIN | region_runtime.rs | region_runtime.rs | seq hash | 0 |
| `company_passport_receipts` | B | CHAIN | http_company_passport.rs | http_company_passport.rs | seq hash NOCOMPANY | 0 |
| `hitl_override_events` | B | CHAIN,FKIN | thresholds.rs, hitl_scheduler.rs, subagent_delegation.rs | thresholds.rs, hitl_scheduler.rs, subagent_delegation.rs | FKIN:1 | 0 |
| `company_active_model_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_agent_channel_membership_events` | B | ES | —; SQL fns in 1 migr. | agent_channel.rs | aggver snapshot | 3 |
| `company_agent_events` | B | ES | —; SQL fns in 2 migr. | — | aggver snapshot | 1946 |
| `company_agent_squad_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_agent_squad_member_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_approval_request_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_authority_events` | B | ES | —; SQL fns in 2 migr. | — | aggver snapshot | 84405 |
| `company_automation_job_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_autonomy_policy_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_configuration_events` | B | ES | —; SQL fns in 4 migr. | attractor.rs, durable.rs | aggver snapshot | 0 |
| `company_connector_account_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 2214 |
| `company_connector_oauth_state_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_connector_session_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_context_policy_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_dri_assignment_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_external_record_events` | B | ES | —; SQL fns in 1 migr. | external_records.rs | aggver snapshot | 0 |
| `company_gateway_policy_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_goal_events` | B | ES | —; SQL fns in 3 migr. | — | aggver snapshot | 0 |
| `company_hitl_preference_events` | B | ES | —; SQL fns in 2 migr. | — | aggver snapshot | 0 |
| `company_memory_edge_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_memory_entry_events` | B | ES | —; SQL fns in 2 migr. | — | aggver snapshot | 0 |
| `company_process_instance_events` | B | ES | —; SQL fns in 1 migr. | process_instances.rs | aggver snapshot | 0 |
| `company_project_events` | B | ES | —; SQL fns in 3 migr. | — | aggver snapshot | 0 |
| `company_resilience_episode_events` | B | ES | —; SQL fns in 2 migr. | detector.rs, durable.rs | aggver snapshot | 0 |
| `company_resilience_response_events` | B | ES | commands.rs | commands.rs, records.rs | aggver | 0 |
| `company_review_annotation_events` | B | ES | —; SQL fns in 1 migr. | — | aggver hash snapshot | 0 |
| `company_routine_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_routine_run_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_run_fork_branch_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_run_fork_branch_execution_intent_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_run_fork_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_run_lifecycle_events` | B | ES | —; SQL fns in 4 migr. | company-os-run-dump.mjs, company-os-run-ledger-drift.sh, agent_runs.rs +1 | aggver snapshot | 45 |
| `company_runtime_daemon_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_shared_thread_session_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_task_context_events` | B | ES | —; SQL fns in 1 migr. | http_tasks.rs | aggver snapshot | 0 |
| `company_task_metadata_events` | B | ES | —; SQL fns in 3 migr. | http_tasks.rs, mod.rs | aggver | 0 |
| `company_task_operational_events` | B | ES | —; SQL fns in 1 migr. | http_tasks.rs | aggver snapshot | 0 |
| `company_task_run_snapshot_events` | B | ES | —; SQL fns in 1 migr. | http_tasks.rs | aggver snapshot | 0 |
| `company_task_state_events` | B | ES | —; SQL fns in 2 migr. | company_resilience.rs, http_tasks.rs | aggver | 0 |
| `company_tool_catalog_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_tool_execution_events` | B | ES | —; SQL fns in 1 migr. | action_bindings.rs | aggver snapshot FKIN:1 | 0 |
| `company_trigger_subscription_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_wait_condition_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_workflow_frame_events` | B | ES | —; SQL fns in 1 migr. | — | aggver snapshot | 0 |
| `company_analytics_query_execution_receipts` | B | FKIN | governed_analytics.rs, governed_analytics.rs | governed_analytics.rs | seq hash snapshot FKIN:1 | 0 |
| `company_human_preference_events` | B | FKIN | human_preferences.rs | human_preferences.rs | seq FKIN:1 | 0 |
| `company_resilience_response_action_receipts` | B | FKIN | commands.rs | records.rs | FKIN:1 | 0 |
| `company_review_policy_version_events` | B | FKIN | —; SQL fns in 2 migr. | — | FKIN:1 | 0 |
| `company_terminal_receipts` | B | FKIN | backfill.rs, evidence.rs; SQL fns in 2 migr. | authority.mjs, company_resilience.rs, paperclip_parity.rs +3 | seq hash FKIN:3 | 0 |
| `company_workflow_economics_run_events` | B | FKIN | backfill.rs, evidence.rs | backfill.rs, evidence.rs, human_effort.rs | hash FKIN:1 | 0 |
| `company_workflow_procurement_events` | B | FKIN | value_procurement.rs | value_procurement.rs | seq FKIN:1 | 0 |
| `company_workflow_review_effort_receipts` | B | FKIN | output_lineage.rs, human_effort.rs | output_lineage.rs, human_effort.rs | hash FKIN:1 | 0 |
| `company_workflow_value_events` | B | FKIN | output_lineage.rs, value_procurement.rs | output_lineage.rs | FKIN:2 | 0 |
| `run_failure_events` | B | FKIN | company_os_decision_learning_live_fixture.py; SQL fns in 2 migr. | http_companies.rs, http_worker.rs, observed_si_cycle.rs +6 | FKIN:3 | 0 |
| `run_feedback_events` | B | FKIN | —; SQL fns in 1 migr. | agent_runs.rs, feedback_learning.rs, company_resilience.rs | FKIN:1 | 0 |
| `company_memory_admission_receipts` | B | HOT | memory_arbitrator.rs | intelligence_operator.rs, memory_arbitrator.rs, store_promotion.rs | hash | 0 |
| `company_os_agent_file_lease_events` | B | HOT | agent_file_leases.rs, review_artifacts.rs, workspace_hashline.rs | admission_control.rs, agent_file_leases.rs, workspace_files.rs +1 | — | 0 |
| `company_trigger_delivery_log` | B | HOT | operator_notice.rs, trigger_check.rs, trigger_delivery.rs | connectors.rs, daemon_scheduler.rs, trigger_check.rs +1 | — | 7791 |
| `llm_gateway_events` | B | HOT | model_gateway.rs, run_story.rs, setup_readiness.rs; SQL fns in 3 migr. | company-os-run-dump.mjs, decision_calibration.rs, model_gateway.rs +3 | — | 0 |
| `run_execution_events` | B | HOT | company-os-quality-verdict-e2e.sh, execution_log.rs, run_execution_events.rs +3; SQL fns in 1 migr. | company-os-quality-verdict-e2e.sh, company-os-run-dump.mjs, agent_chat_completion.rs +18 | seq | 11 |
| `spend_events` | B | HOT | guardrail_contract.rs, admission_control.rs, agent_hooks.rs +8 | guardrail_contract.rs, company-os-run-dump.mjs, admission_control.rs +20 | FKIN:1 | 0 |
| `task_events` | B | HOT | agent_runs.rs, execution_log.rs, replanner.rs +2 | company-os-run-dump.mjs, company-os-terminal-settlement-integrity.sh, agent_runs.rs +27 | FKIN:1 | 0 |
| `agent_run_budget_events` | B | HOT,PIN | guardrail_contract.rs | guardrail_contract.rs | hash | 0 |
| `company_gateway_events` | B | HOT,RETENTION | gateway.rs | gateway.rs | — | 0 |
| `company_journal_entries` | B | LEDGER | —; SQL fns in 1 migr. | company_journal.rs | hash | 87681 |
| `company_journal_pending` | B | LEDGER | —; SQL fns in 2 migr. | company_journal.rs, external_records.rs | hash | 90838 |
| `company_journal_tables` | B | LEDGER | —; SQL fns in 6 migr. | — | NOCOMPANY | 0 |
| `governance_events` | B | LEDGER | dialogue_receipts.rs, task_admission.rs, company-os-mutation-receipt-coverage.mjs +107; SQL fns in 15 migr. | company-os-run-dump.mjs, acp_refusal_recorder.rs, admission_control.rs +108 | FKIN:11 | n/a |
| `company_agent_run_lifecycle_classification_receipts` | B | PIN | —; SQL fns in 2 migr. | — | — | 0 |
| `company_agent_run_terminal_reconciliation_receipts` | B | PIN | —; SQL fns in 1 migr. | — | — | 0 |
| `company_flywheel_exploration_kill_receipts` | B | PROJECTION | —; SQL fns in 1 migr. | — | seq | 0 |
| `agent_channel_moderation_events` | B | RETENTION | agent_channel.rs | agent_channel.rs | — | 0 |
| `company_surface_events` | B | RETENTION | surfaces.rs | surfaces.rs | — | n/a |
| `company_command_execution_receipts` | B | SCOPE | command_ledger.rs | command_ledger.rs, action_bindings.rs, command-ratchet.mjs | hash | 0 |
| `company_deletion_receipts` | B | SCOPE | http_companies.rs | — | — | 0 |
| `company_reputation_events` | B | SCOPE | reputation.rs, reputation_v1.rs | — | — | 0 |
| `company_workflow_transitions` | B | SCOPE | workflow_state.rs | workflow_state.rs | NOCOMPANY | 0 |
| `fleet_events` | B | SCOPE | fleet_telemetry.rs | fleet_telemetry.rs | NOCOMPANY | 0 |
| `human_access_events` | B | SCOPE | mod.rs | — | — | 4 |
| `company_agent_substrate_operation_events` | B | SEQ | agent_substrate_state.rs | agent_substrate_state.rs, mod.rs | seq | 0 |
| `company_analytics_query_approval_events` | B | SEQ | governed_analytics.rs | governed_analytics.rs, governed_analytics.rs | seq FKIN:1 | 0 |
| `company_business_reconciliation_events` | B | SEQ | enterprise_context.rs | enterprise_context.rs | seq snapshot | 0 |
| `company_dsh_capability_adaptation_events` | B | SEQ | dsh_adaptation_catalog.rs | — | seq | 0 |
| `company_extension_effect_events` | B | SEQ | —; SQL fns in 1 migr. | extension_effects.rs | seq | 0 |
| `company_extension_provider_authority_events` | B | SEQ | extension_provider_authority.rs | — | seq snapshot | 0 |
| `company_scenario_events` | B | SEQ | scenario_lab.rs | scenario_lab.rs | — | 0 |
| `company_vcs_broker_publication_events` | B | SEQ | —; SQL fns in 4 migr. | — | seq | 0 |
| `company_vcs_broker_workspace_clone_events` | B | SEQ | —; SQL fns in 4 migr. | — | seq | 0 |
| `company_vcs_rewind_events` | B | SEQ | vcs_workspace_ledger.rs; SQL fns in 1 migr. | vcs_workspace_ledger.rs | snapshot | 0 |
| `company_vcs_workspace_intent_events` | B | SEQ | vcs_workspace_ledger.rs; SQL fns in 1 migr. | vcs_backend.rs, vcs_workspace_ledger.rs | seq | 0 |
| `company_worker_environment_lease_events` | B | SEQ | —; SQL fns in 1 migr. | — | seq | 0 |
| `company_workflow_definition_promotion_events` | B | SEQ | shared_packages.rs, workflow_definitions.rs | dsh_adaptation_catalog.rs, shared_packages.rs, workflow_definitions.rs | seq | 0 |
| `company_bead_outbox_attempt_results` | B | STATE | admission_control.rs, runtime_mesh.rs, task_terminal_settlement.rs; SQL fns in 1 migr. | authority.mjs, bead_outbox.rs | hash NOCOMPANY | 0 |
| `company_bead_outbox_attempts` | B | STATE | admission_control.rs, runtime_mesh.rs, task_terminal_settlement.rs; SQL fns in 1 migr. | authority.mjs, bead_outbox.rs | NOCOMPANY FKIN:1 | 0 |
| `company_bead_outbox_events` | B | STATE | runtime_mesh.rs, task_terminal_settlement.rs; SQL fns in 3 migr. | authority.mjs, bead_outbox.rs, flywheel_dynamics.rs +1 | seq NOCOMPANY FKIN:1 | 0 |
| `company_bead_outbox_operations` | B | STATE | admission_control.rs, runtime_mesh.rs, task_terminal_settlement.rs; SQL fns in 2 migr. | admission_control.rs, bead_outbox.rs, claim_preparation.rs +12 | hash FKIN:6 | 0 |
| `company_gateway_outbox` | B | STATE | gateway.rs | gateway.rs, operator_notice.rs | — | 0 |
| `company_recovery_execution_outbox` | B | STATE | mod.rs, replanner.rs; SQL fns in 1 migr. | detector.rs, http_tasks.rs, mod.rs +2 | seq | 0 |
| `company_reputation_outbox` | B | STATE | —; SQL fns in 1 migr. | reputation_outbox.rs | hash | 0 |
| `company_tool_cycle_journal_heads` | B | STATE | agent_chat_queue.rs, output_lineage.rs, tool_cycle_journal.rs | tool_cycle_journal.rs, workflow_frame_operations.rs | FKIN:2 | 0 |
| `company_ttsr_session_events` | B | STATE | http.rs, worker.rs; SQL fns in 1 migr. | — | — | 0 |
| `dead_star_royalty_events` | B | STATE | dead_star.rs | dead_star.rs | — | 0 |
| `sentinel_policy_audit` | B | STATE | sentinel.rs | sentinel.rs | — | 0 |
