# Runtime Removal Ledger

Gate 6 (`hsm-th1.7`) authority for retiring superseded loops, stores, shims,
and experimental routes. Every non-canonical, non-adapter row of
`RUNTIME_INVENTORY.json` (decision `retire`, `migration-only`, or `research`)
is accounted for here. `scripts/runtime-removal-ledger-contract.mjs`
mechanically enforces coverage, keeps removed paths deleted, and keeps
canonical docs from referencing removed paths.

Caller counts are measured with the listed search token on 2026-07-22 and are
evidence for ordering the retirement work, not live state — re-measure before
deleting. Rollback for every executed removal is `git revert` of the recorded
removal commit; rows stay in the inventory with `status: "removed"` so the
contract can prove the path stays deleted.

## Removed (executed retirements)

| Id | Path | Evidence | Rollback |
|---|---|---|---|
| `console-smol-code` | `web/company-console/app/lib/agent-chat-smol-code.ts` | 0 importers (token `agent-chat-smol-code`); Console product-surface 32/32, runtime-boundary 4/4, `tsc --noEmit` clean after removal | `git revert` of the Gate 6 removal commit |
| `integrated-agent-binary` | `src/bin/integrated_agent.rs` | Legacy entrypoint (catalog target `legacy`); zero script/CI/doc-canonical references — only generated/historical maps. The `src/personal/integrated_agent.rs` library module is separate and retained. Catalog now 44 binaries; inventory + architecture contracts pass. | `git revert` of the Gate 6 removal commit |

## Retire (callers must migrate, then delete)

| Id | Path | Callers (measured) | Isolation today | Removal action |
|---|---|---|---|---|
| `ouroboros` | `src/ouroboros_compat/mod.rs` | 3 (`ouroboros_gate` binary, `coder_assistant/tools.rs`, `main.rs`) — corrected 2026-07-24: the `lib.rs` root re-export was already deleted in the `root_api_shim_isolation` slice (lib.rs now only `pub mod ouroboros_compat`), and `main.rs` is the real third caller (18 refs) | functional gate, NOT module-boundary-only: `main.rs` and `coder_assistant/tools.rs` run the full phase1–5 policy/risk/council/evidence/SLO gate, and `main.rs` exposes it as live `/api/ouroboros/{gate-audits,memory-events}` HTTP routes backed by the `ouroboros_gate_audits` + `ouroboros_memory_events` DB tables | Deletion is BLOCKED until the `main.rs` + `coder_assistant/tools.rs` gate logic (and its HTTP routes + DB tables) migrate to Company OS governance surfaces; the `ouroboros_gate` binary caller-retirement is Gate-7-scoped per the `root_api_shim_isolation` slice (tasks/todo.md). Then delete the module tree (1,071 LOC). Not a self-contained Gate-6 removal. |
| `coder-assistant-loop` | `src/coder_assistant/agent_loop.rs` | 5 (`main.rs`, `http_worker.rs`, `investigation_engine.rs`, `autocontext`, module glue) | module boundary only | Move tool/session callers onto the governed runtime adapter (Gate 4/5 path), then delete the loop; `coder_assistant/tools.rs` migrates with `ouroboros`. |
| `root-ollama-client` | `src/ollama_client.rs` | 33 (research/eval loops: autocontext, investigation engine, batch runner, TUI, …) | SDK isolated on 2026-07-25: `ollama-rs` is optional behind `ollama-provider`; historical Ollama/DSPy/optimize binaries require it; disabled direct/compat transports fail closed; provider-neutral model-env resolution moved to `model_config`; the default dependency gate proves the SDK absent. The root client remains as a transitional cloud/research facade. | Move remaining cloud/product callers to `hsm-agent-transport`, move research callers to an owning adapter crate, then delete the root facade. |
| `legacy-mysql-roodb` | `src/database.rs` | 12 (`crate::database` users: dspy, cass, gepa, snapshots, bins) | isolated on 2026-07-25: default features are empty and canonical `default-run` is `hsm_console`; the historical `hyper-stigmergy`, `hypergraphd`, and `hsm_gepa` binaries explicitly require `legacy-roodb` | Port or retire the remaining legacy read/write paths, then delete the feature and MySQL module before Gate 7 closes. |
| `console-smol-code` | — | removed above | — | — |

## Migration-only (compatibility retained until callers move; delete in Gate 7)

| Id | Path | Callers (measured) | Migration decision |
|---|---|---|---|
| `company-rlm-repl` | `src/company_os/rlm_repl.rs` | 9 | Preserve governed execution evidence while migrating callers to the one runtime API. |
| `worker-provider-selection` | `src/company_os/rlm_repl.rs` | 9 (same file) | Fold OpenRouter/Ollama selection into the canonical transport adapter. |
| `personal-enhanced-agent` | `src/personal/enhanced_agent.rs` | 19 source users outside the defining file. Eight canonical composition files still carry 39 direct `personal`/`EnhancedPersonalAgent` token edges (`hsm_console`, Console state, and six `company_os` modules); the rest are legacy binary/eval/personal-loop callers. Re-measured 2026-07-25 after the system-dynamics audit; the earlier count of 2 measured only immediate module imports and materially understated downstream use. | Migrate the eight canonical composition edges to `hsm-agent-core`/runtime/transport plus Company OS adapters, with a shrink-only runtime-inventory ratchet forbidding new files or edge growth. Keep legacy/eval callers isolated, then retire the 4,658-LOC loop in Gate 7. |
| `console-agent-chat` | `web/company-console/app/lib/agent-chat-server.ts` | 26 | Product orchestration only; provider/loop ownership already moved to the shared runtime API (Gate 4/5). |
| `root-llm-client` | `src/llm/client.rs` | 32 (`crate::llm` users) | Move product callers to `hsm-agent-transport` + Company OS gateway. |
| `console-provider-client` | `web/company-console/app/lib/agent-chat-provider.mjs` | 6 | Remove direct provider calls after Console fully uses the single runtime API. |
| `context-manifest` | `src/context_manifest.rs` | 5 | Retain compatibility until all callers use admitted context contracts. |
| `personal-prompt-assembly` | `src/personal/prompt_assembly.rs` | 2 | Extract reusable prompt inputs; retire loop-specific assembly with `personal-enhanced-agent`. |
| `console-stream-context` | `web/company-console/app/lib/agent-chat-stream-context.ts` | 3 | Limit to product projection after runtime context ownership moves server-side. |
| `company-postgres-compat` | `src/company_os` | 44 (root façade consumers) | Compatibility facades while remaining Postgres ledger modules move behind `company-os-core`/`company-os-api` contracts. |
| `root-agent-core` | `src/agent_core/mod.rs` | 4 (`crate::agent_core` users) | Move callers to `hsm-agent-core`, delete the root duplicate in Gate 7. |
| `pi-ai` | `src/pi_ai_compat/mod.rs` | 3 | Isolate JS-style compatibility from the canonical provider transport. |
| `dialogue-migration` | `src/company_os/dialogue_migration.rs` | 2 | Delete after canonical dialogue-store cutover evidence. |
| `rlm-tools-bridge` | `src/company_os/rlm_tools_bridge.rs` | 6 | Fold into the strict tool/execution adapters. |

## Reclassified (migration completed; row is now an adapter)

| Id | Path | Evidence |
|---|---|---|
| `console-skill-route` | `web/company-console/app/api/skill-run/route.ts` | Verified 2026-07-22: the route delegates to the shared `dispatchSkillToWorker`, which executes via `POST /api/company/tasks/:id/execute-worker` through `companyOsServerFetch` (the canonical Company OS worker/runtime API shared with operator chat); the route file contains no provider client, executor URL, or loop ownership. Inventory decision flipped `migration-only` → `adapter`. |

## Research (isolated, never the product runtime)

| Id | Path | Isolation |
|---|---|---|
| `autocontext-loop` | `src/autocontext/agent_loop.rs` | Eval/research loop; never advertised as the product runtime. |
| `ladybug-native` | `src/persistence/ladybug_native.rs` | Optional, non-default, behind the `lbug` feature. |
| `python-meta-harness` | `scripts/meta-harness/meta_harness.py` | Eval-only producer; promotion remains explicit. |
| `research-crate` | `research/hsm-research/src/lib.rs` | Research ownership crate while root compatibility shrinks. |

## Oversized-module decomposition targets

Gate 6's second half. Budget: a runtime module should own one responsibility;
the contract script records the baseline so growth fails loudly. Split work
happens in later slices; rows here are the measured 2026-07-22 baseline.

| Path | LOC | Split direction |
|---|---|---|
| `src/main.rs` | 15,106 | Legacy multi-binary main; shrink via A8 binary consolidation, not in-place growth. (Rebaselined +10 on 2026-07-23: the Gate 6 root-API isolation rewired its ouroboros imports to module paths, post-rustfmt — no behavior change.) |
| `src/company_os/vcs_broker.rs` | 11,504 | Security boundary — split only with broker-programme review; remaining candidate seams: request/client/server transport, capability ledger, backend dispatch. (Split on 2026-07-25: the y5x copy-on-write clone lifecycle moved to `vcs_broker/workspace_clone.rs`, taking the file from 12,990 to 11,661. The first closed wire-protocol sub-seam then moved the typed response schema + validation to `vcs_broker/wire_protocol.rs`, ratcheting the parent down another 157 lines with unchanged public paths. Request encoding, bounded framing, client/server transport, and one-shot descriptor handoff remain the next wire slices.) |
| `src/company_os/vcs_broker/workspace_clone.rs` | 1,363 | Governed CoW workspace clones, extracted from `vcs_broker.rs` on 2026-07-25. Ceiling recorded at birth so the new module cannot repeat the growth that breached its parent. |
| `src/company_os/vcs_broker/wire_protocol.rs` | 163 | Typed path-free broker response schema + validation. Born as the closed first wire-protocol sub-seam; request/client/server transport will move here only when each dependency boundary is mechanically closed. |
| `crates/hsm-api-contract/src/control_plane/wire.rs` | 639 | Pure `company_os.control.v2` wire types and bounds. Extracted at the protocol's pre-live hardening boundary; concrete HTTP, SQL, product, and provider concerns remain forbidden. Ceiling recorded at birth. |
| `crates/hsm-api-contract/src/control_plane/validation.rs` | 688 | Pure request/result/authority/offer/provenance validation for `company_os.control.v2`. Split from the wire schema so lifecycle safety checks remain independently auditable. Ceiling recorded at birth. |
| `crates/hsm-api-contract/src/control_plane/tests/protocol.rs` | 577 | Query, offer, provenance, scope, and wire-shape conformance tests. Test ceiling recorded at birth so protocol coverage cannot silently become another oversized module. |
| `crates/hsm-api-contract/src/control_plane/tests/outcomes.rs` | 529 | Command, effect, settlement, reason, idempotency, and adversarial-bound conformance tests. Test ceiling recorded at birth. |
| `src/tools/registry.rs` | 8,200 | Governed dispatch vs tool catalog vs policy/reputation seams. |
| `src/company_os/http_api.rs` | 6,754 | Router assembly vs per-surface handler modules (Gate 5 path constants already extracted). Ratcheted 7,343 → 7,283 on 2026-07-25 by extracting transactional scheduler claim/snapshot responsibility, then 7,283 → 6,754 after moving scheduler regressions out; the only new parent hook drains durable trace-derivation jobs. |
| `src/company_os/http_api/auto_dispatch.rs` | 116 | Transactional auto-dispatch admission, task snapshot, run creation, and receipt. Ratcheted from 254 after extracting the complete PostgreSQL regression module and moving the shared capacity fence into `company_capacity.rs`; the parent retains scheduling/orchestration. |
| `src/company_os/http_api/auto_dispatch/tests.rs` | 193 | External-claim settlement, task-snapshot locking, and company-capacity serialization regressions. Exact formatted test ceiling recorded at birth. |
| `src/company_os/http_api/background_scheduler_regression_tests.rs` | 608 | PostgreSQL regression coverage for scheduler admission, terminal settlement, stale-run recovery, and goal completion. Rebaselined +5 while correcting linked-success assertions to require `settlement_pending` with no finish time; production behavior remains in the parent and `auto_dispatch.rs`. |
| `src/tools/company_os_tools.rs` | 6,735 | Per-domain tool modules behind the registry facade. (Rebaselined +247 on 2026-07-24: `CompanyWebRunTool` registry tool + its two scope/schema tests (`b02f866`), kept cohesive with the sibling company web/memory tools and their shared private auth/scope helpers — `apply_company_bearer`, `resolve_company_id_param`, `company_api_base`.) |
| `src/company_os/vcs_backend.rs` | 6,211 | Backend trait vs git/jj implementations. |
| `src/company_os/http_worker.rs` | 3,578 | Worker HTTP surface vs run-lifecycle orchestration (orchestrator already in `company-os-api`). Ratcheted 5,137 → 5,050 on 2026-07-25 by extracting server-attested external-agent dispatch, then 5,050 → 3,597 after the focused lifecycle/test seams landed. The final telemetry creation policy moved into `telemetry_snapshot.rs`; +6 lines now route fresh native starts through the shared company-capacity fence. |
| `src/company_os/http_worker/external_dispatch.rs` | 238 | Server-resolved external company-agent identity, wake construction, budget gate, and focused dispatch tests. Ceiling recorded at birth. |
| `src/company_os/http_worker/telemetry_snapshot.rs` | 88 | Task-lock-first snapshot lookup/creation policy. Refuses absent-snapshot recreation for terminal tasks, task-bound runs, or caller-supplied run/status/generation expectations. Ceiling recorded at birth. |
| `src/company_os/http_worker/tests.rs` | 1,786 | Native-worker lifecycle, receipt, lease, recovery, and terminal-settlement regression suite. The final settlement-race and tenant-boundary suites are split into child modules; the one-line increase is only `snapshot_tenant_regression_tests` module wiring. The one legacy personal-agent recovery integration stays in the parent test module so the extraction does not create a new canonical dependency edge. |
| `src/company_os/http_worker/tests/settlement_projection_regression_tests.rs` | 236 | Exact snapshot identity, task-first telemetry serialization, pending trace publication, and SFT-withholding regressions extracted after independent security review found settlement TOCTOU and result-publication gaps. Ceiling recorded at birth. |
| `src/company_os/http_worker/tests/snapshot_tenant_regression_tests.rs` | 113 | Migration-order, composite-FK, and adversarial foreign-snapshot non-disclosure/non-mutation regressions. Ratcheted to the formatted test after consuming the transaction result explicitly. |
| `src/company_os/agent_runs.rs` | 1,587 | Governed agent-run create/read/update and public projection. Rebaselined for task-first/run-second feedback serialization and exact task-identity revalidation; the deferred-learning implementation and proofs remain extracted below. |
| `src/company_os/agent_runs/feedback_learning.rs` | 64 | Transactional consumption of the original persisted blocker only after authoritative run publication, with idempotent failure-event derivation. Ceiling recorded at birth. |
| `src/company_os/agent_runs/tests/pending_feedback_tests.rs` | 93 | Regression proving one blocker post persists while `settlement_pending` and the original event derives learning after publication without a second post. Ratcheted to the formatted review repair. |
| `src/company_os/external_adapter.rs` | 4,894 | External wake transport, callback/reconciliation, exact run receipts, and task lifecycle integration. Rebaselined +21 to make fresh task-bound wakes explicitly follow task → shared capacity policy → agent lock order; this closes the cross-lane slot race without hiding the authority order in transport code. The next real seam remains transport delivery vs callback/reconciliation state machines. |
| `src/company_os/external_adapter/snapshot_lane.rs` | 39 | Task-lock-scoped external-lane snapshot invalidation shared by admission and completion, extracted at birth so lane-transition policy cannot grow the oversized adapter parent. |
| `src/company_os/external_adapter/tests/test_support.rs` | 90 | Canonical prepared→executing→applied external-claim fixture plus shared receipt-failure fault injectors. The helper grew while moving those test-only DDL helpers out of the oversized parent, which shrank from 4,853 to 4,825 lines. |
| `src/company_os/external_adapter/tests/cross_lane_snapshot_regression_tests.rs` | 150 | Admission reset, late native telemetry refusal, pre-upgrade replay cleanup, terminal cleanup, and post-`close_pending` recreation refusal across native/external lanes. Ratcheted to the formatted review-hardening suite. |
| `src/company_os/task_terminal_settlement.rs` | 1,550 | Canonical linked-task terminal proof and explicit break-glass transaction. Rebaselined +13 for ordinary and break-glass publication hooks that atomically consume deferred blocker feedback; the behavioral proof is extracted below. |
| `src/company_os/task_terminal_settlement/tests/break_glass_security_regression_tests.rs` | 226 | Immutable-principal break-glass authorization, exact replay, redaction, and cascade regressions extracted so security coverage cannot force growth in the canonical settlement authority module. Ratcheted to the formatted child after review. |
| `src/company_os/task_terminal_settlement/tests/break_glass_replay_regression_tests.rs` | 115 | Exact break-glass replay binding across reopened terminal generations. Ratcheted to the formatted child after review. |
| `src/company_os/task_terminal_settlement/tests/outbox_evidence_regression_tests.rs` | 110 | Immutable outbox evidence and company-cascade regression extracted from the settlement authority so its storage-integrity proof remains independently ratcheted. Ceiling recorded at birth. |
| `src/company_os/task_terminal_settlement/tests/feedback_derivation_regression_tests.rs` | 84 | End-to-end proof that settlement derives the original pending human blocker exactly once without requiring a second feedback post. Ceiling recorded at birth. |
| `src/company_os/task_terminal_settlement/tests/terminal_link_reopen_race_regression_tests.rs` | 428 | Deterministic task-row-lock race proof plus atomic run/snapshot/trace promotion and rollback coverage. Rebaselined +33 after independent security review required durable pending traces to promote and roll back with the exact terminal run; the canonical settlement authority is ratcheted to 1,537 lines. |
| `src/company_os/task_terminal_settlement/tests/trace_derivation_reconciliation_tests.rs` | 409 | Both trace/settlement publication orders, transactional queue rollback, dual-reconciler exclusion, forced mid-derivation rollback/backoff/retry, and exactly-once skill/rerun/context derivation coverage. Ratcheted to the formatted retry-proof child. |
| `src/company_os/task_terminal_settlement/tests/stale_close_reopen_regression_tests.rs` | 165 | Generic close-pending reopen refusal plus explicit break-glass retirement and stale prior-run close rejection. Extracted at birth so the canonical settlement authority shrinks while preserving the reopened-generation proof. |
| `src/company_os/http_tasks.rs` | 5,112 | Historical task HTTP surface. Recorded at the exact formatted size after generic close-pending escape was fenced; the focused state-transition regression is extracted below and future lifecycle work must continue splitting handlers. |
| `src/company_os/http_tasks/governance_adoption_tests/close_pending_state_regression_tests.rs` | 128 | API/database refusal coverage for generic close-pending escapes plus mismatched-snapshot entry refusal. Ratcheted to the formatted migration-safety child. |
| `src/company_os/run_execution_events.rs` | 1,237 | Run-event append/list authority and sequence handling. Recorded after the list path became a single snapshot-consistent run-status/event query with deterministic settlement-read race coverage. |
| `src/company_os/trace_skill_promotion.rs` | 2,023 | Trace-skill proposal, governed rerun, and verification surface. Rebaselined +3 for focused deletion-regression module wiring and the task/company deletion test helpers; production verification behavior remains extracted below. |
| `src/company_os/trace_skill_promotion/dispatch_fence_tests.rs` | 420 | Reused/unstarted dispatch refusal, claim release receipts, tenant/public-trace list fences, and exact rerun verification adversarial coverage. Ceiling recorded at birth. |
| `src/company_os/trace_skill_promotion/deletion_regression_tests.rs` | 102 | Verified-rerun task deletion and company-cascade regressions proving nulled identities retire the complete verification tuple. Ceiling recorded at birth. |
| `src/company_os/context_map_promotion.rs` | 303 | Governance-gated context-map proposal listing and verification. Recorded after same-company public-source-trace and superseded-memory fencing; focused regressions remain in the child module. |
| `src/company_os/context_map_promotion/pending_source_trace_tests.rs` | 220 | Pending source trace list/approve refusal, permitted rejection, and cross-tenant superseded-memory non-disclosure/non-mutation coverage. Ratcheted to the formatted security child. |
| `src/company_os/trace_store.rs` | 623 | Durable trace persistence and trusted internal retrieval. Recorded after pending-publication derivation moved to the durable queue and model-facing step retrieval gained an explicit company-scoped query. |
| `src/lcm/recall_tools.rs` | 559 | LCM recall/search tool definitions. Recorded after trace recall gained immutable server-supplied tenant scope and a two-company disclosure regression while preserving the legacy unscoped factory API without registering trace recall. |
| `src/company_os/http_api/background_scheduler_settlement_projection_tests.rs` | 14 | Static regression proving auto-dispatch never writes an unredacted SFT capture while external close is pending. Split at birth so the scheduler regression module remains at its existing 608-line ceiling. |
| `src/company_os/trace_derivation_reconciler.rs` | 382 | Durable tenant-bound trace publication queue consumer with frozen policy reconstruction, typed steps, atomic projections, retry backoff, and `SKIP LOCKED` concurrency. Ceiling recorded at birth. |
| `src/company_os/self_improvement.rs` | 3,260 | Historical self-improvement surface. The failure-event writer now exposes a caller-owned transaction form so run publication and deferred blocker derivation commit atomically; future growth must split classification, proposal, replay, and effectiveness responsibilities. |
| `src/company_os/paperclip_parity.rs` | 1,656 | Historical parity-route aggregation. Recorded at its exact formatted size after the unified receipt projection was made settlement-aware; future product-surface work must extract handlers instead of growing the parent. |
| `src/company_os/paperclip_parity/receipts_tests.rs` | 148 | Unified receipt pending-payload masking and ordinary-run visibility control. Split at birth so the historical parity-route parent does not absorb database-backed regressions. |
| `src/company_os/flywheel_dynamics.rs` | 449 | Read-only 7/30-day selector exposure, concentration, outcome, frontier, stock, and flow projections. Exploration, scoring, and admission mutation remain hard-disabled. Ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics/outcome_attribution.rs` | 86 | Decision-to-applied-claim-to-exact-bead/task outcome attribution with non-overlapping claim windows. Extracted after independent review found task/time-only attribution could reuse or cross-attribute completions; ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics/tests.rs` | 569 | Slate atomicity/idempotency/immutability, sparse-rank, tenant, held-frontier, definitive-admission-flow, and censored-outcome regressions. Split at birth so evidence coverage cannot push the production module over 1,000 lines. |
| `src/company_os/flywheel_dynamics/tests/integrity.rs` | 249 | Case-normalization, concentration math, exact/censored attribution, non-reuse, and sanitized-error regressions extracted after independent review. Ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics/tests/integrity/outcome_boundaries.rs` | 299 | Direct-claim window boundaries, settlement-time ordering, and run/task/outcome consistency regressions. Split after independent attribution review; ceiling recorded at birth. |
| `src/company_os/flywheel_selector.rs` | 1,876 | Selector recommendations, decision recording, evidence intake, and HTTP adapters. Rebaselined after extracting selector-neutral transactional claim preparation and its four PostgreSQL regression suites; the final identity hardening binds offers to immutable company-agent IDs rather than display names or credentials. Future claim-authority growth belongs in the focused modules below. |
| `src/company_os/company_capacity.rs` | 75 | One task-first, policy-row-serialized capacity snapshot shared by claim offers, auto-dispatch, native workers, and task-bound external wakes. Counts only canonical lifecycle lanes and excludes explicitly observational runs. Exact ceiling recorded at birth. |
| `src/company_os/claim_preparation.rs` | 613 | Selector-neutral transactional claim preparation, hard admission checks, immutable principal binding, exact success/refusal replay, and optional decision provenance. Ratcheted down after capacity authority moved into the shared fence. |
| `src/company_os/flywheel_selector/claim_preparation_tests.rs` | 941 | Guided/direct claim equivalence, selector independence, immutable-principal rename replay, hard-refusal, idempotency, and concurrency regressions extracted from the selector parent. Exact formatted test ceiling includes the company-agent token-kind collision regression. |
| `src/company_os/flywheel_selector/slate_integrity_tests.rs` | 223 | Concurrent slate sealing and decision-context binding regressions. Kept outside the existing selector module so integrity coverage does not expand its production responsibility; ceiling recorded at birth. |
| `src/company_os/execution_controller.rs` | 5,053 | Controller routes vs elicitation/settlement handlers. |
| `src/personal/enhanced_agent.rs` | 4,658 | Retire with `personal-enhanced-agent` migration instead of splitting. |
