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
| `ouroboros` | `src/ouroboros_compat/mod.rs` | 3 (`ouroboros_gate` binary, `coder_assistant/tools.rs`, `lib.rs` re-export) | module boundary only | Migrate the policy/risk-gate callers to Company OS governance surfaces, retire the `ouroboros_gate` binary per the binary catalog, then delete the module tree (1,071 LOC). |
| `coder-assistant-loop` | `src/coder_assistant/agent_loop.rs` | 5 (`main.rs`, `http_worker.rs`, `investigation_engine.rs`, `autocontext`, module glue) | module boundary only | Move tool/session callers onto the governed runtime adapter (Gate 4/5 path), then delete the loop; `coder_assistant/tools.rs` migrates with `ouroboros`. |
| `root-ollama-client` | `src/ollama_client.rs` | 33 (research/eval loops: autocontext, investigation engine, batch runner, TUI, …) | module boundary only | Give research callers an explicit research-owned adapter (or route through `hsm-agent-transport`); no product caller may remain; then delete. |
| `legacy-mysql-roodb` | `src/database.rs` | 12 (`crate::database` users: dspy, cass, gepa, snapshots, bins) | optional `mysql_async` behind default-on `legacy-roodb` feature; root lib builds with `--no-default-features` | Port remaining read/write paths to Postgres Company OS memory, flip `legacy-roodb` off by default, then remove before Gate 7. |
| `console-smol-code` | — | removed above | — | — |

## Migration-only (compatibility retained until callers move; delete in Gate 7)

| Id | Path | Callers (measured) | Migration decision |
|---|---|---|---|
| `company-rlm-repl` | `src/company_os/rlm_repl.rs` | 9 | Preserve governed execution evidence while migrating callers to the one runtime API. |
| `worker-provider-selection` | `src/company_os/rlm_repl.rs` | 9 (same file) | Fold OpenRouter/Ollama selection into the canonical transport adapter. |
| `personal-enhanced-agent` | `src/personal/enhanced_agent.rs` | 2 (`personal/mod.rs`, `eval/compounding.rs`) | Move live consumers behind the Company OS adapter, then retire the 4,658-LOC loop in Gate 7. |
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
| `src/company_os/vcs_broker.rs` | 11,651 | Security boundary — split only with broker-programme review; candidate seams: wire protocol / capability ledger / backend dispatch. |
| `src/tools/registry.rs` | 8,200 | Governed dispatch vs tool catalog vs policy/reputation seams. |
| `src/company_os/http_api.rs` | 7,281 | Router assembly vs per-surface handler modules (Gate 5 path constants already extracted). |
| `src/tools/company_os_tools.rs` | 6,488 | Per-domain tool modules behind the registry facade. |
| `src/company_os/vcs_backend.rs` | 6,211 | Backend trait vs git/jj implementations. |
| `src/company_os/http_worker.rs` | 5,137 | Worker HTTP surface vs run-lifecycle orchestration (orchestrator already in `company-os-api`). |
| `src/company_os/execution_controller.rs` | 5,053 | Controller routes vs elicitation/settlement handlers. |
| `src/personal/enhanced_agent.rs` | 4,658 | Retire with `personal-enhanced-agent` migration instead of splitting. |
