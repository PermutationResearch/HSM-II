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
| `src/company_os/http_api.rs` | 7,283 | Router assembly vs per-surface handler modules (Gate 5 path constants already extracted). Ratcheted 7,343 → 7,283 on 2026-07-25 by extracting the transactional scheduler claim/snapshot responsibility to `http_api/auto_dispatch.rs`. |
| `src/company_os/http_api/auto_dispatch.rs` | 254 | Transactional auto-dispatch admission, task snapshot, run creation, and receipt. Ceiling recorded at birth; the parent retains scheduling/orchestration. |
| `src/tools/company_os_tools.rs` | 6,735 | Per-domain tool modules behind the registry facade. (Rebaselined +247 on 2026-07-24: `CompanyWebRunTool` registry tool + its two scope/schema tests (`b02f866`), kept cohesive with the sibling company web/memory tools and their shared private auth/scope helpers — `apply_company_bearer`, `resolve_company_id_param`, `company_api_base`.) |
| `src/company_os/vcs_backend.rs` | 6,211 | Backend trait vs git/jj implementations. |
| `src/company_os/http_worker.rs` | 5,050 | Worker HTTP surface vs run-lifecycle orchestration (orchestrator already in `company-os-api`). Ratcheted 5,137 → 5,050 on 2026-07-25 by extracting server-attested external-agent dispatch. |
| `src/company_os/http_worker/external_dispatch.rs` | 238 | Server-resolved external company-agent identity, wake construction, budget gate, and focused dispatch tests. Ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics.rs` | 449 | Read-only 7/30-day selector exposure, concentration, outcome, frontier, stock, and flow projections. Exploration, scoring, and admission mutation remain hard-disabled. Ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics/outcome_attribution.rs` | 86 | Decision-to-applied-claim-to-exact-bead/task outcome attribution with non-overlapping claim windows. Extracted after independent review found task/time-only attribution could reuse or cross-attribute completions; ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics/tests.rs` | 569 | Slate atomicity/idempotency/immutability, sparse-rank, tenant, held-frontier, definitive-admission-flow, and censored-outcome regressions. Split at birth so evidence coverage cannot push the production module over 1,000 lines. |
| `src/company_os/flywheel_dynamics/tests/integrity.rs` | 249 | Case-normalization, concentration math, exact/censored attribution, non-reuse, and sanitized-error regressions extracted after independent review. Ceiling recorded at birth. |
| `src/company_os/flywheel_dynamics/tests/integrity/outcome_boundaries.rs` | 299 | Direct-claim window boundaries, settlement-time ordering, and run/task/outcome consistency regressions. Split after independent attribution review; ceiling recorded at birth. |
| `src/company_os/flywheel_selector/slate_integrity_tests.rs` | 223 | Concurrent slate sealing and decision-context binding regressions. Kept outside the existing selector module so integrity coverage does not expand its production responsibility; ceiling recorded at birth. |
| `src/company_os/execution_controller.rs` | 5,053 | Controller routes vs elicitation/settlement handlers. |
| `src/personal/enhanced_agent.rs` | 4,658 | Retire with `personal-enhanced-agent` migration instead of splitting. |
