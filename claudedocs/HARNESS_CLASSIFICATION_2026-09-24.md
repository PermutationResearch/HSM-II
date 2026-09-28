# Company OS harness vs not: file classification (2026-09-24)

**Scope:** 874 files, all opened, 0 UNKNOWN. **Result:** 140 files are Company OS harness, 90 are tests of harness code, and 644 are not harness. **Actions:** 817 keep, 27 move, 30 delete. Read-only audit: no builds, tests, or repo edits were run.

Full per-file table (section A): [HARNESS_CLASSIFICATION_2026-09-24_INVENTORY.md](HARNESS_CLASSIFICATION_2026-09-24_INVENTORY.md) (TSV: `HARNESS_CLASSIFICATION_2026-09-24_INVENTORY.tsv`).

## 0. Scope, method, and corrections

**Directory mapping.** The spec names `hsmii/`, `HSM-II/`, `company-os/`, `harness/`, `scripts/`, `skills/`, `prompts/`, and `desktop/Zeron`. In this repo only `scripts/` and `skills/` exist under those names. `company-os` is a single untracked file, and the others are absent. Each name was mapped to the code that plays that role:

| spec dir | mapped to | files | H (non-test) | H tests | N |
|---|---|---|---|---|---|
| `company-os/` | `company-os` | 1 | 1 | 0 | 0 |
| `scripts/` | `scripts/` | 474 | 30 | 68 | 376 |
| `skills/` | `skills/` | 124 | 22 | 0 | 102 |
| `harness/` | `src/harness/` + loop crates | 127 | 60 | 16 | 51 |
| `harness/` | `services/{claude,agent-chat}-harness`, `config/company_os_harness` | 47 | 0 | 0 | 47 |
| `prompts/` | prompt modules, `.memoire`, `AGENTS.md`/`CLAUDE.md` | 10 | 3 | 0 | 7 |
| `HSM-II/`, `hsmii/` | HSM-II eval / meta-harness | 59 | 0 | 0 | 59 |
| `desktop/Zeron` | `external/company-os-desktop/{apps/zeron,crates/harness}` | 32 | 24 | 6 | 2 |

**Method.**
1. **Spine.** The open path and the loop were traced by hand; this is section B.
2. **Caller graph.** A regex caller graph over 5,808 tracked and untracked text files computed each file's referrers and walked script reachability from the launch chain, with comment lines excluded. It was checked against known positives (up.sh, agentchat.sh, the outbox worker, the desktop installer) before use. A separate module-reachability pass covered `src/harness`, seeded from `src/company_os`, `src/console`, `crates/company-os-*`, and `src/tools`.
3. **Classification.** Seven Sonnet classifiers opened every file in their slice and assigned classes, citing callers.
4. **Re-verification.** The claims that drive a verdict were then re-checked against source.

**Corrections applied after re-verification (91 rows).** Each one flips a classifier verdict:
- **39 skill files: delete → keep.** `skills/evm-token-due-diligence/**` and `skills/private-corpus-recall/**` are not duplicates. `.claude/skills/<slug>` (and `.agents/skills/private-corpus-recall`) are git symlinks (mode 120000) to `../../skills/<slug>`, so the classifier's `diff -rq` compared each file with itself. Deleting them would break the dev-agent skills.
- **14 `services/claude-harness` files: H4 → N9 (move).** The classifier treated `execution_controller.rs:979` as a live consumer. In fact the task route returns **410 GONE** for `claude_harness|ax_harness` (`src/company_os/execution_controller.rs:1377`), `dispatch_harness_backend` (`:1415`) has zero callers, the Console imports only a *type* (`web/company-console/app/lib/canonical-worker-dispatch.ts:9`), and `agent-chat-continual-stack.ts` has zero importers.
- **8 `services/agent-chat-harness` files: H12 → N1.** `HSM_AGENT_CHAT_HARNESS_URL` has zero readers in `src/`, `crates/`, and `web/company-console/app`. The service is an outbound regression client of the Console (`runner.ts:392`).
- **9 smoke/gate scripts: H* → N7.** These are the strict IFF cases: not on the open path, and nothing written at runtime.
- **`scripts/meta-harness/meta_harness.py`: N2 → H12 (COND).** The classifier missed a caller: Console `POST /api/eval-run` spawns it (`web/company-console/app/api/eval-run/route.ts:111,138`). Its 7 local imports are marked COND (transitive).
- **13 N3/N7 modules under `src/harness`: keep → move**, with destinations (P1).

**Known limits.**
- Reachability is grep/regex-based. Rust callers were read, not compiled. Examples of regex false positives the audit caught and discarded: `eval::` matching inside `retrieval::`, and help/echo text in up.sh counted as calls.
- The desktop fork is a separate git repo, audited at `external/company-os-desktop` HEAD `40eea21`.
- Deleting anything in P2 still needs a `cargo check` in CI, which was not run here: this 16 GiB box thrashes on root builds.

## B. Harness map

```text
H11 OPEN PATH (default: HSM_EXECUTION_BACKEND=native, scripts/company-os-up.sh:498)
  ./company-os  [UNTRACKED, working tree only]  -> bash scripts/company-os
     up|web  -> scripts/company-os-agentchat.sh:48 STACK_COMMAND -> :317 bash scripts/company-os-up.sh
     desktop -> scripts/company-os-desktop.sh [UNTRACKED; verb exists only in the uncommitted scripts/company-os] -> Zeron app
                (apps/zeron/src/main.rs builds/spawns/health-checks hsm_console; company_os_supervisor.rs)
  company-os-up.sh -> docker postgres (inline :635-652 | company_os_postgres_local.sh :659,:710)
                   -> cargo build --bin hsm_console + supervise (:1187-1350, restart loop :1482)
                   -> web/company-console Next (:1636)
                   -> beads outbox worker --watch (:1422) -> br-governed.mjs          [H8 writes ledger]
                   -> sync-br-bv-company-os.mjs (:1386)                            [H5, COND]
                   -> beads-verification-gates.mjs drift (:1562)                   [H10]
                   -> meta-harness/ensure_venv.sh (:377) for Console /api/eval-run [H11 -> H12 COND]
                   opt-in only: services/claude-harness (:1069), services/executor (:1072-1079),
                                services/agent-chat-harness (:1080)
        |
        v
H1 LOOP  POST /api/company/companies/:id/agent-chat  (src/company_os/http_companies.rs:100)
  run_admitted_agent_chat (:4922) -> run_admitted_agent_chat_inner (:4970)
  -> crate::tools::ToolRegistry + register_all_tools (src/tools/mod.rs:1364)        [H3, H10 via registry.rs]
  -> hsm_agent_tools::Tools facade (RegistryBackedToolFacade)                        [H3]
  -> hsm_agent_transport::ProviderTurnExecutor                                       [H1]
       .system_prompt(PromptPrefix::agent_chat())  prompt_prefix.rs:20 (:5419)       [H2]
       .microcompaction / .deferred_compaction / .spill_store                        [H7]
       .tool_journal / .detach_host(DurableDetachHost)                               [H4/H6]
  -> hsm_agent_runtime::RuntimeSession(Console).run_turn_with_cancel (:5458)         [H1]
  worker path: http_worker.rs prompt_program::protected_worker_prompt (~:5469)
               + DB skill block build_worker_skill_instruction_block (:3869)         [H2]
        |
        v
H3 tools / H4 exec / H5 plan  ->  H6 session / H7 context / H8 memory (Postgres; pgvector via company_memory_hybrid.rs)
```

**Note:** only 24 of the 66 `src/harness` modules are on this path (see N3/N7/N9 below). The prod loop lives in `crates/hsm-agent-{runtime,transport,context,tools}` and `src/company_os`, not in `src/harness`.

Files per H class (non-test; `[Y]` default path, `[COND]` opt-in). Test files are counted but not listed.

**H1 Loop** (17 files, +9 tests)

- `crates/hsm-agent-runtime/Cargo.toml` [Y]: Manifest for the prod runtime crate (RuntimeSession).
- `crates/hsm-agent-runtime/README.md` [Y]: Crate documentation, not code.
- `crates/hsm-agent-runtime/src/lib.rs` [Y]: Core surface-neutral runtime session driving every AgentChat/worker turn.
- `crates/hsm-agent-transport/Cargo.toml` [Y]: Manifest for the prod transport crate (ProviderTurnExecutor).
- `crates/hsm-agent-transport/src/attempt.rs` [Y]: Core provider-attempt wire types used directly by the prod executor builder.
- `crates/hsm-agent-transport/src/executor.rs` [Y]: The Tower-stack TurnExecutor built and run for every AgentChat/worker turn.
- `crates/hsm-agent-transport/src/lib.rs` [Y]: Crate root re-exporting the prod transport stack API.
- `crates/hsm-agent-transport/src/retry.rs` [Y]: Capability-gated retry wrapped around every provider attempt in prod.
- `crates/hsm-agent-transport/src/route.rs` [COND]: Provider ordering/reversion used by LlmClient, which backs the native WORKER path, not the direct AgentChat HttpChatService.
- `crates/hsm-agent-transport/src/tool_loop.rs` [Y]: Repeated/oscillating tool-call loop guard used inside the prod executor's tool loop.
- `src/harness/adaptive_context.rs` [Y]: Role-based context filtering run inside the preflight every real tool call goes through.
- `src/harness/docker_bash.rs` [Y]: Default docker-run bash isolation for the registered BashTool.
- `src/harness/mod.rs` [Y]: Harness module root; mixes prod submodules (H1/H3/H9/H10/H12) with dead scaffolds (N9).
- `src/harness/owned_process.rs` [Y]: Bounded-output subprocess runner used internally by the prod docker_bash isolation path.
- `src/harness/posix_sandbox.rs` [Y]: Host-level bash isolation fallback used by the registered BashTool.
- `src/harness/srt_sandbox.rs` [Y]: Anthropic Sandbox Runtime wrapper used by the registered Read/Write/Bash/file tools.
- `src/harness/thread_workspace.rs` [Y]: Per-thread FS-isolation roots resolved on every file/shell tool call.

**H2 Prompt** (13 files, +1 tests)

- `skills/web-clone/SKILL.md` [COND]: Only repo skill with a real default/opt-in COS seed path; reaches the worker system prompt once an operator promotes+trusts the imported row
- `skills/web-clone/references/assessment.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/complex-playbooks.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/deliverables.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/design-dna.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/effect-extraction.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/marbles-case.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/reverse-engineering.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `skills/web-clone/references/static-mirror.md` [COND]: Progressive-disclosure reference the promoted worker reads on demand via ReadTool, not loaded into the base system prompt
- `src/harness/agent_capabilities.rs` [Y]: Baseline coding-agent contract text used composing an agent prompt; harness_reach.tsv wrongly marked this unreachable -- CORRECTION.
- `src/company_os/governed_prompt.rs` [Y]: SECOND SYSTEM PROMPT: layered Constitution/Company/Agent/WorkMode/Role/Task/Experiment compiler feeding the separate Company-Runtime chat-completions
- `src/company_os/prompt_prefix.rs` [Y]: THE single literal AGENT_CHAT_SYSTEM_PROMPT const used by the AgentChat NDJSON turn executor (SPINE H1/H2) and inherited hot by subagent children.
- `src/company_os/prompt_receipts.rs` [Y]: Shared receipt/audit layer instrumenting all three live prompt paths: AgentChat NDJSON loop, the Runtime chat-completions endpoint, and http_worker.

**H3 Tools** (26 files, +20 tests)

- `scripts/company-os-mcp-server.sh` [COND]: MCP-server launcher used only when an external MCP client (Claude/Codex/desktop) connects.
- `scripts/company-os-persona-sidecar-dependencies.mjs` [Y]: Live production tool: the model can invoke company_persona_sidecar_status any turn, which shells out to this script. Genuinely on the H1/H3 open path,
- `crates/hsm-agent-tools/Cargo.toml` [Y]: Manifest for the prod tool-registry crate.
- `crates/hsm-agent-tools/src/execution.rs` [Y]: Tool result type used by the facade wrapping ToolRegistry for hsm_agent_transport.
- `crates/hsm-agent-tools/src/lib.rs` [Y]: Facade the prod builder wraps ToolRegistry into before handing tools to ProviderTurnExecutor.
- `crates/hsm-agent-tools/src/mcp_config.rs` [Y]: MCP server config type used by the mounted MCP registry / executor-bridge routes.
- `crates/hsm-agent-tools/src/mcp_protocol.rs` [Y]: Sans-IO MCP protocol core backing the mounted MCP registry/executor-bridge routes.
- `crates/hsm-agent-tools/src/skills.rs` [Y]: Skill descriptor catalog backing the mounted skill_library scan (SPINE H2).
- `crates/hsm-agent-tools/src/tool_policy.rs` [Y]: Policy-decision vocabulary used throughout the prod tool registry.
- `crates/hsm-agent-tools/src/tool_search.rs` [Y]: BM25 deferred-tool catalog used inside ProviderTurnExecutor for every turn's tool_search gating.
- `crates/hsm-agent-tools/src/web_search_wire.rs` [Y]: Wire format for the registered WebSearchTool/web_run tool family.
- `external/company-os-desktop/crates/harness/Cargo.toml` [Y]: This path dependency alone rejects "vendored/untouched" for the crate as a whole; it is compiled against Company OS's own capability crate.
- `external/company-os-desktop/crates/harness/src/acp/cursor.rs` [Y]: Cursor ACP adapter config; existed pre-fork but modified since (not vendor-untouched).
- `external/company-os-desktop/crates/harness/src/acp/mod.rs` [Y]: Shared ACP JSON-RPC protocol runtime for every agent; hosts the company-os-specific desktop_control submodule.
- `external/company-os-desktop/crates/harness/src/acp/normalize.rs` [Y]: Generic ACP protocol normalization, fork-modified since the merge base (not vendor-untouched).
- `external/company-os-desktop/crates/harness/src/claude/catalog.rs` [Y]: Claude model catalog; fork-modified (rejects pure-vendor N8 for this file).
- `external/company-os-desktop/crates/harness/src/claude/mod.rs` [Y]: Trivial re-export shim, unmodified since the fork point, but wraps the fork-modified catalog.rs — not a substantive vendored module on its own.
- `external/company-os-desktop/crates/harness/src/codex/catalog.rs` [Y]: Codex model catalog; fork-modified (rejects pure-vendor N8 for this file).
- `external/company-os-desktop/crates/harness/src/codex/mod.rs` [Y]: Trivial re-export shim, same pattern as claude/mod.rs.
- `external/company-os-desktop/crates/harness/src/governed_catalog.rs` [Y]: Model-catalog seam for governed harness compositions; fork-original, Company-OS-receipt-aware.
- `external/company-os-desktop/crates/harness/src/jsonrpc.rs` [Y]: JSON-RPC transport underlying acp/mod.rs; fork-modified for the company-os lane.
- `external/company-os-desktop/crates/harness/src/lib.rs` [Y]: Crate root: Harness trait + AcpHarness dispatch table wiring every submodule below.
- `external/company-os-desktop/crates/harness/src/omp_catalog.rs` [Y]: Reads OMP's local sqlite model cache for the desktop's governed model picker; fork-original.
- `external/company-os-desktop/crates/harness/src/runtime_policy.rs` [Y]: Harness execution-lane/provider-readiness policy; fork-original and deeply Company-OS-coupled.
- `external/company-os-desktop/crates/harness/src/shell_env.rs` [Y]: Resolves agent CLIs via the login shell's PATH; fork-touched, not vendor-untouched.
- `external/company-os-desktop/crates/harness/src/skills.rs` [Y]: Separate, parallel skill-discovery mechanism from src/company_os/skill_library.rs — not the same scanner, fork-original.

**H4 Exec/REPL** (14 files, +4 tests)

- `skills/web-clone/scripts/asset-harvest.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/audit-clone.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/compare-recon.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/dna-scaffold.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/init-clone.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/interaction-probe.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/lib/playwright-loader.mjs` [COND]: Transitive helper loaded by the invoked scripts, never called directly by COS Rust code
- `skills/web-clone/scripts/mirror-site.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/network-capture.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/recon-site.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/route-crawl.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/sourcemap-hunt.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `skills/web-clone/scripts/visual-diff.mjs` [COND]: Helper script the promoted worker runs via BashTool; not executed by Company OS Rust code directly
- `crates/hsm-agent-transport/src/detach.rs` [Y]: Detached tool-call host contract wired into every AgentChat turn's detach_host.

**H5 IL/Plan** (1 files, +1 tests)

- `scripts/sync-br-bv-company-os.mjs` [COND]: Projects the beads (br/bv) issue ledger into Company OS; runs by default only when a control-plane binding file exists.

**H6 Session/state** (1 files, +2 tests)

- `crates/hsm-agent-runtime/src/resume.rs` [Y]: Persisted tool-cycle checkpoint/resume types for durable-cursor handling.

**H7 Cache/context** (10 files, +7 tests)

- `crates/hsm-agent-context/Cargo.toml` [Y]: Manifest for the compaction/context crate wired into http_companies.rs.
- `crates/hsm-agent-context/src/deferred.rs` [Y]: Deferred/trajectory-grounded compaction built into every live turn's deferred_compaction lane.
- `crates/hsm-agent-context/src/estimate.rs` [Y]: Token estimation used internally by the prod ContextManager/DeferredCompactor.
- `crates/hsm-agent-context/src/lib.rs` [Y]: Crate root re-exporting the prod compaction/context API.
- `crates/hsm-agent-context/src/manager.rs` [Y]: Core context manager; ContextConfig/MicrocompactionPolicy built into every AgentChat turn.
- `crates/hsm-agent-context/src/projection.rs` [Y]: Observation-projection logic invoked from the prod ContextManager::project.
- `crates/hsm-agent-context/src/semantic_gate.rs` [Y]: Binds compaction to the LCM semantic-quality gate; installed on every live guardrail contract.
- `crates/hsm-agent-context/src/semantic_quality.rs` [Y]: Marker inventory/quality scorer used by the prod compaction gate and deferred compactor.
- `crates/hsm-agent-context/src/transcript.rs` [Y]: Base transcript-item type threaded through the prod context manager and compactor.
- `crates/hsm-agent-transport/src/spill.rs` [Y]: Bounded tool-result preview/spill contract wired into every AgentChat turn.

**H8 Memory-SoR** (5 files, +6 tests)

- `scripts/br-governed.mjs` [Y]: Governed br wrapper invoked by the default-on beads outbox worker.
- `scripts/company-os-beads-outbox-worker.mjs` [Y]: Default-on worker draining the beads outbox into the company_os API/ledger.
- `scripts/memory-rerank-bridge.py` [COND]: Bridges HSM memory rerank calls to llama.cpp/LM Studio; started by up.sh only under an opt-in flag.
- `src/harness/cache_aware_ordering.rs` [Y]: Cache-friendly evidence reordering used by the real pgvector-backed memory search.
- `src/harness/context_repo.rs` [Y]: Per-thread disk context-repo layout backing the mounted context_repo route.

**H9 Subagents** (7 files, +5 tests)

- `scripts/company-os-acp` [COND]: Opt-in ACP server-mode launcher; not part of default `company-os up`.
- `scripts/company-os-external-runner.mjs` [COND]: External-adapter CLI; on-path only via the opt-in external-runner verb.
- `src/harness/anti_sycophancy.rs` [Y]: Self-critique loop wired into the console surface.
- `src/harness/beads_ledger.rs` [Y]: Beads triage ledger built live inside the registered company_beads_insight tool; CORRECTION to harness_reach.tsv (was marked unreachable).
- `src/harness/beads_viewer.rs` [Y]: Graph triage/priority viewer built live in the same registered tool; CORRECTION to harness_reach.tsv (was 0 refs).
- `src/harness/council_socratic.rs` [Y]: Multi-role Socratic council loop wired into the console surface.
- `src/harness/lh_contract.rs` [Y]: Lead/subagent gateway envelope threaded through the AgentChat, worker, and RLM tool-bridge prod paths.

**H10 Guard/approve** (15 files, +17 tests)

- `scripts/beads-verification-gates.mjs` [Y]: Default-on beads-drift gate recorder at boot when bv+baseline present.
- `src/harness/approval.rs` [Y]: Human-approval gate on the real tool-call path; persists to a local JSON file (fs::write, approval.rs:69), not Postgres.
- `src/harness/control_plane.rs` [Y]: Config backing ApprovalService; harness_reach.tsv's src/bin/* referrers are spurious (no control_plane hits there) -- CORRECTION: real referrer is app
- `src/harness/deontic_policies.rs` [Y]: Formal deontic-policy engine evaluated on every tool call's preflight.
- `src/harness/executable_memory.rs` [Y]: Executable memory-rule engine evaluated on every tool call's preflight.
- `src/harness/ledger.rs` [Y]: In-memory task-state ledger held per registry instance; never persisted to disk or DB (no fs/sqlx writes found in ledger.rs).
- `src/harness/permissions.rs` [Y]: TinyContainer per-call permission enforcement run on every tool call's preflight.
- `src/harness/purity.rs` [Y]: Type-level sandbox-purity check run on every tool call's preflight.
- `src/harness/redact.rs` [Y]: Secret redaction applied to tool params/results and LLM client logs on the prod path.
- `src/harness/seb.rs` [Y]: Sovereign Execution Broker certificate checks enforced live on tool calls (verify_tool/verify_filesystem_target/verify_network_destination/record_muta
- `src/harness/tool_checkpoint.rs` [Y]: JSONL tool-step checkpoints written on the real tool-call path; lands in a workspace file, not Postgres.
- `src/harness/tool_program.rs` [Y]: Effect-tracked tool-program preflight executed on every tool call.
- `external/company-os-desktop/apps/zeron/src/computer_control_cli.rs` [Y]: macOS permission bootstrap for the gated desktop-control tools exposed by the harness.
- `external/company-os-desktop/crates/harness/src/acp/desktop_control.rs` [Y]: Fork-original gate for two Company-OS desktop-control tools by MCP server identity.
- `external/company-os-desktop/crates/harness/src/company_auth.rs` [Y]: Desktop-held company-principal token validation and model-fallback logic; fork-original, deeply Company-OS-coupled.

**H11 Open-path** (24 files, +16 tests)

- `scripts/agentchat` [Y]: Thin alias entry point onto the H11 launch chain.
- `scripts/company-os` [Y]: Company OS product-command implementation; canonical launch-chain root.
- `scripts/company-os-agentchat.sh` [Y]: Friendly launcher; SPINE H11 step 2-3, defaults to company-os-up.sh.
- `scripts/company-os-desktop-mcp-server.sh` [COND]: Desktop MCP entrypoint; runs only when an MCP client connects to the desktop.
- `scripts/company-os-desktop.sh` [Y]: Desktop verb launcher; untracked but wired as the default DESKTOP_LAUNCHER.
- `scripts/company-os-local-auth.sh` [Y]: Establishes the local API bearer during every company-os-up.sh boot.
- `scripts/company-os-native-codex-env.sh` [COND]: On path only for codex execution backend.
- `scripts/company-os-native-doctor.mjs` [COND]: Validates codex command tuple/executor before admitting API when codex backend selected.
- `scripts/company-os-pack` [COND]: Real CLI verb of the launcher; compatibility wrapper around company-os-pack-cli.
- `scripts/company-os-resolve-codex-bin.mjs` [COND]: Only reached transitively when native-codex-env.sh is sourced.
- `scripts/company-os-run-capability-keygen.mjs` [Y]: Generates the run-capability signing keypair on every default `company-os-up.sh` start.
- `scripts/company-os-up.sh` [Y]: The Company OS launch orchestrator itself: docker/native postgres, hsm_console build+supervise, console dev server, beads-outbox worker, sync-br-bv, o
- `scripts/company_os_postgres_local.sh` [COND]: Real fallback path in up.sh's default DB bootstrap when Docker is missing/skipped.
- `scripts/install-company-os-desktop-app.sh` [COND]: Builds/installs the Zeron desktop app; on path only via `company-os desktop`, not default `up`.
- `scripts/meta-harness/ensure_venv.sh` [Y]: Prepares .venv-meta-harness on every up.sh run so console's /api/eval-run route can later shell into meta_harness.py.
- `scripts/ollama-prewarm.sh` [COND]: Real up.sh invocation, but only on the Ollama chat-provider lane.
- `scripts/provider-broker-implementation` [Y]: The real Zeron-desktop provider broker (2638 lines, no .sh extension) — genuinely on the desktop open path though it looks like a stray harness script
- `company-os` [Y]: Untracked root launcher; execs scripts/company-os per SPINE H11 point 1.
- `external/company-os-desktop/apps/zeron/Cargo.toml` [Y]: Binary manifest for the rebranded Zeron desktop app ("company-os-desktop").
- `external/company-os-desktop/apps/zeron/src/auth_cli.rs` [Y]: Desktop app's own WorkOS session auth CLI, not Company OS backend authentication.
- `external/company-os-desktop/apps/zeron/src/company_os_supervisor.rs` [Y]: Pure state machine for Company OS stack ownership/health (Attached/SourceLauncher/PackagedService); owns no process itself.
- `external/company-os-desktop/apps/zeron/src/daemon.rs` [Y]: Service lifecycle (systemd/launchd) for the desktop app itself, not the Company OS Rust backend.
- `external/company-os-desktop/apps/zeron/src/main.rs` [Y]: Strongest desktop-to-Company-OS wiring in the fork: directly builds, spawns, and health-checks the hsm_console binary.
- `external/company-os-desktop/apps/zeron/src/update_cli.rs` [Y]: Generic self-update checker; not Company-OS-backend specific beyond the app's rebranded name.

**H12 Trace/eval-prod** (7 files, +2 tests)

- `scripts/meta-harness/meta_harness.py` [COND]: Classifier missed the Console caller. Spawned by a product route, so harness by the IFF rule, but its evidence lands in Supabase, not COS.
- `scripts/trace-router/ab-smoke.sh` [COND]: Writes real (inert) trace-router candidates into a live Company OS via HTTP; manually run against an already-up stack.
- `scripts/trace-router/nightly-train-activate.sh` [COND]: Nightly export->train->propose pipeline against the live trace-router API; not on the automatic launch chain.
- `scripts/trace-router/smoke.sh` [COND]: Smoke variant of export->train->governed inert proposal->route preview against a live stack.
- `crates/hsm-agent-runtime/src/diagnostics.rs` [Y]: Advisory invariant/projection pass run on every observed turn's event vector.
- `src/harness/canary_detection.rs` [Y]: Eval-regression canary struct held on the live tool registry and fed real EvalRun records.
- `src/harness/lh_trace.rs` [Y]: tracing spans and policy-result recording emitted on every real tool call.

## C. Not harness (N1–N10)

### N1 HSM-II inner eval (82)

- **Why it looks related:** Uses the words harness, runner, and eval pack; some of it drives the live stack or reuses `hsm_agent_runtime` types.
- **Why it isn't on the COS path:** `src/eval` is called only by `src/bin/hsm_*.rs` and `src/trace2skill/from_eval.rs`, and the only consumer of the latter is `src/bin/hsm_trace2skill.rs`. `src/eval/runner.rs:160` tags itself `RuntimeSurface::Eval` and never builds the prod `RuntimeSession`. APEX/Harbor are external benches. `services/agent-chat-harness` is a client that nothing in COS calls.

<details><summary>82 files</summary>

- `scripts/apex-claude-sdk-run.sh`: External Harbor/APEX benchmark runner, unrelated to the prod harness.
- `scripts/apex-external-runner.mjs`: Harbor eval client of the COND external-adapter lane, not itself on the chain.
- `scripts/apex-external-runner.test.mjs`: Tests file scripts/apex-external-runner.mjs.
- `scripts/apex-world-port-overlay.yaml`: Harbor compose overlay publishing the APEX world container's MCP port.
- `scripts/apex-world-qemu-timeout-overlay.yaml`: Harbor compose overlay for QEMU-emulated world warm-up timeout.
- `scripts/apex-world-timeout-sitecustomize.py`: Harbor world-container Python sitecustomize hook.
- `scripts/apex_claude_sdk_agent.py`: Harbor APEX agent implementation using the local Claude Agent SDK.
- `scripts/apex_deterministic_verifier.py`: Harbor/APEX task verifier fixture, used offline of the benchmark cache.
- `scripts/apex_matched_benchmark.py`: Harbor benchmark comparison reporter (Company OS vs direct APEX).
- `scripts/apex_prepare_task.py`: Harbor task-fixture preparer for the deterministic verifier.
- `scripts/claude_proxy.mjs`: Dev proxy feeding the separate Rust eval harness, not prod AgentChat.
- `scripts/company-os-benchmark.py`: Standalone benchmark-manifest runner, not wired to CI or the chain.
- `scripts/compare_bench.py`:
- `scripts/compare_hsm_native_results.py`:
- `scripts/eval_memory_ablation.sh`: Per-domain memory ablation sweep for the HSM-II eval harness.
- `scripts/hashline-edit-format-benchmark.sh`: Regenerates docs/EDIT_FORMAT_BENCHMARK.md tables for hsm-hashline.
- `scripts/lm-eval-company-os.sh`: Thin wrapper around EleutherAI lm-evaluation-harness for offline model-gate benchmarking.
- `scripts/meta-harness/belief_state.py`: Beta-Bernoulli logging model for meta-harness NDJSON turn scoring; not production control (own docstring).
- `scripts/meta-harness/company_os_code_tools.py`: HTTP bridge letting a meta-harness CodeAgent turn call the SAME rlm-tools registry as prod hsm_native_worker; still eval-side.
- `scripts/meta-harness/company_os_prm_score.py`: Heuristic PRM-style scorer for rollout shard JSON (M5); offline, no API calls.
- `scripts/meta-harness/company_os_training_dry_run.py`: Validates M5 shard JSON and reports token budget; no upload, no training call.
- `scripts/meta-harness/company_os_training_export.py`: Exports company_os_turns.jsonl into PRM/SFT rollout shard JSON files; offline only.
- `scripts/meta-harness/embed_longmemeval.py`: Offline Ollama-embeds the LongMemEval corpus for the Rust benchmark harness; standalone.
- `scripts/meta-harness/eval_release_gate.py`: Deterministic fixed-budget release gate for eval matrices; validation_broker remains authority (own docstring).
- `scripts/meta-harness/evaluate_turn.py`: Runs one operator turn through the live agent-chat harness and returns a scored result; central inner-eval driver.
- `scripts/meta-harness/failure_taxonomy.py`: Classifies why a KPI scored low from evaluate_turn+kpi_verifier output.
- `scripts/meta-harness/kpi_verifier.py`: Post-execution KPI scorer against live Company OS API state; called from evaluate_turn.py, not launch chain.
- `scripts/meta-harness/migrations/001_eval_tables.sql`: Supabase schema for meta-harness eval persistence; not part of repo sqlx migrations.
- `scripts/meta-harness/pack_loader.py`: Loads/validates company eval-pack YAML for meta_harness.py.
- `scripts/meta-harness/persist.py`: Optional Supabase persistence for eval results; no-op when unconfigured.
- `scripts/meta-harness/smol_code_turn.py`: Smolagents-style CodeAgent turn executor for meta-harness, local-model friendly.
- `scripts/meta-harness/test_company_os_code_tools.py`: Unit tests for company_os_code_tools allowlist + skill-slug guard.
- `scripts/meta-harness/test_eval_release_gate.py`: Public-CLI contract tests for the fixed-budget eval release gate.
- `scripts/meta-harness/test_evaluate_turn_ax.py`: Unit tests for meta-harness Ax /run-ax NDJSON mapping and scoring.
- `scripts/meta-harness/test_evaluate_turn_worker_boundary.py`: Tests for Company OS worker telemetry boundary scoring.
- `scripts/meta-harness/test_judge_economics.py`: Judge-economics tests: evidence must survive the runner without fake zeros.
- `scripts/meta-harness/test_kpi_verifier_judge.py`: LLM-as-judge scorer tests: fail-closed, pinned, cached, gated, using a fake judge.
- `scripts/meta-harness/test_pack_loader.py`: Tests for pack_loader normalization/safety.
- `scripts/run_hsm_native.sh`: Stigmergic-memory benchmark wrapper around a native eval binary.
- `scripts/run_regression_stack.sh`: Runs hsm-native-eval then hsm-longmemeval Rust benchmarks in sequence.
- `scripts/smoke_e2e.sh`: Offline (+optional LLM) smoke covering build, synthetic eval artifacts, Trace2Skill import/merge, personal_agent bootstrap.
- `scripts/test-pdf-extract.sh`: Live check comparing pdftotext baseline vs Rust pdf_text + optional OCR on a repo PDF.
- `scripts/test_apex_matched_benchmark.py`: Unit tests for apex_deterministic_verifier / apex_matched_benchmark grading helpers.
- `scripts/trace-router/train_router.py`: Offline trainer producing a policy JSON later POSTed by the .sh scripts; itself makes no live calls.
- `scripts/verified-task-run-alpha-pack-smoke.mjs`: Smoke-validates the verified-task-run alpha pack's required task categories.
- `skills/explain/evals/routing.json`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/gepa-optimize-anything/evals/rubric.md`: Eval rubric consumed by the skill's own offline optimizer, not a COS eval
- `skills/gepa-optimize-anything/evals/rubrics/agent.md`: Domain rubric for the skill's self-optimizer
- `skills/gepa-optimize-anything/evals/rubrics/prompt.md`: Domain rubric for the skill's self-optimizer
- `skills/gepa-optimize-anything/evals/rubrics/skill.md`: Domain rubric for optimizing SKILL.md files themselves
- `services/agent-chat-harness/README.md`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/package.json`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/src/dialogue-ingest.test.ts`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/src/host-model-binding.ts`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/src/index.ts`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/src/runner.ts`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/src/server.ts`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `services/agent-chat-harness/src/types.ts`: Regression client of the prod Console path; nothing in COS calls it. Name collides with web/company-console/app/lib/agent-chat-harness.ts.
- `src/bin/hsm_eval.rs`: "hsm-eval" CLI comparing HSM-II vs vanilla-LLM baseline; standalone binary, not on the launch chain.
- `src/bin/hsm_hil_eval.rs`: HiL eval hitting the live agent-chat endpoint as an HTTP client, scoring only; not on the COS launch chain.
- `src/bin/hsm_longmemeval.rs`: LongMemEval inner-eval CLI (HSM vs baseline); referenced only by its agent-chat sibling binary.
- `src/bin/hsm_longmemeval_agent_chat.rs`: LongMemEval replayed as an external HTTP client against agent-chat; measures the product, not on its request path.
- `src/bin/hsm_native_eval.rs`: Runs built-in HSM-native benchmark suites, baseline vs HSM; standalone CLI.
- `src/eval/autoreason.rs`: Adversarial-critique/Borda-judge refinement loop for eval research; single standalone-bin consumer.
- `src/eval/calibration.rs`: Optional gold-label rubric calibration for hsm-eval; science tooling only.
- `src/eval/compounding.rs`: Multi-epoch compounding benchmark on a persistent HsmRunner; research metric, not runtime code.
- `src/eval/full_blend_bench.rs`: Benchmark measuring the prod retrieval path's quality from outside; does not sit on the request-assembly path itself.
- `src/eval/hsm_native_metrics.rs`: Scoring functions for the Stigmergic Memory Benchmark; eval-only.
- `src/eval/hsm_native_tasks.rs`: Built-in native-eval task/session fixtures; test-data module.
- `src/eval/hybrid_retrieval.rs`: Standalone FTS5+vector comparable retriever built for benchmarking, not the prod retrieval path.
- `src/eval/judges.rs`: Deterministic/semantic turn-rubric judges for the eval harness scoring pipeline.
- `src/eval/longmemeval_bench.rs`: Pooled-corpus LongMemEval retrieval benchmark arms; research/eval only.
- `src/eval/longmemeval_quick_match.rs`: Local heuristic answer-matching scorer for the LongMemEval CLIs.
- `src/eval/memory_graph.rs`: Bipartite entity/fact memory-graph model for eval memory snapshots; standalone-bin consumers only.
- `src/eval/memory_graph_sqlite.rs`: SQLite DDL/upserts for the eval-only bipartite memory-graph export.
- `src/eval/metrics.rs`: Core metrics/scoring types for the comparative eval harness.
- `src/eval/mod.rs`: Top-level eval module root; answers (a) - no company_os/console caller found anywhere.
- `src/eval/runner.rs`: Separate HsmRunner/BaselineRunner types; shares only generic RuntimeSurface/HarnessRuntime library types with prod, no call into company_os.
- `src/eval/runtime_adapter.rs`: Private eval-only TurnExecutor impl; shares the trait from hsm-agent-core with prod but no code path connects them.
- `src/eval/suites.rs`: Named/weighted eval-suite resolution for the eval CLIs.
- `src/eval/tasks.rs`: The 20-task fixture suite for the HSM-II vs baseline comparison.
- `src/eval/trace.rs`: Per-turn trace record types (retrieval ranks, skill pick) for eval output, not prod telemetry.

</details>

### N2 HSM-II meta-harness (47)

- **Why it looks related:** Files are named `company_os_*`, write runtime-policy/trace-router deltas, and live beside the product scripts.
- **Why it isn't on the COS path:** Run by `scripts/company-os-harness.sh:103` or by hand. `src/bin/hsm_meta_harness.rs` is never launched by the chain. The promoters write prod state only with an explicit `--post`/`--activate` plus a bearer token (see D). The exception is `meta_harness.py`, which is H12 because `/api/eval-run` spawns it.

<details><summary>47 files</summary>

- `scripts/claude-harness-parity-audit.sh`: Parity audit for the opt-in HSM_CLAUDE_HARNESS sidecar (up.sh:1065).
- `scripts/company-os-agent-chat-meta-harness-smoke.sh`: Meta-harness smoke; requires the non-chain company-os-harness.sh stack.
- `scripts/company-os-browser-harness-marker.mjs`: Verifies a captured browser-harness DOM snapshot; needs an external Browser-harness run.
- `scripts/company-os-harness-fil-one-archive.sh`: Archival step for the non-chain meta/continual-harness (company-os-harness.sh).
- `scripts/company-os-harness.sh`: Separate scored eval harness that LAUNCHES company-os-up.sh itself; name easily confused with the launch chain.
- `scripts/company-os-meta-harness-ax.sh`: Ax-only meta-harness experiment variant of the non-chain harness.
- `scripts/company_os_harbor_codex.py`: Harbor (3rd-party eval harness) adapter for a Codex provider; HSM-II eval tooling, separate from Company OS runtime.
- `scripts/company_os_harbor_codex_test.py`:
- `scripts/ensure-harbor-litellm-deps.sh`:
- `scripts/harbor-claude-code-openrouter.sh`: HSM-II Harbor eval-harness runner (claude-code agent via OpenRouter).
- `scripts/harbor-ollama.sh`:
- `scripts/harbor-openrouter-free.sh`:
- `scripts/harbor-workshop-rerun.sh`:
- `scripts/harbor_codex_sdk.py`:
- `scripts/harbor_codex_sdk_driver.mjs`: Hardcodes /opt/codex-sdk/node_modules path; runs inside the Harbor sandbox container.
- `scripts/harbor_codex_sdk_test.py`:
- `scripts/lib/company-os-unified-harness.sh`: Canonical env-profile library for the HSM-II eval harness entry, separate from the prod `company-os` launcher.
- `scripts/meta-harness/company_os_delta_apply.py`: Continual-Harness M2 delta applier; output policy JSON is read by live agent-chat, script itself is a manual CLI.
- `scripts/meta-harness/company_os_llm_refiner.py`: LLM refiner (mock or OpenRouter) turning refiner-pass deltas into filled patch proposals; review-only.
- `scripts/meta-harness/company_os_overlay_from_delta.py`: Applies a filled delta as a task-local reversible overlay via a live API POST; manual CLI.
- `scripts/meta-harness/company_os_promote_delta.py`: Promotion-gate CLI; can write a real governance event to prod DB but only via explicit manual flag+bearer.
- `scripts/meta-harness/company_os_promote_runtime_policy.py`: Promotes an eval winner to RuntimePolicyDelta via live API; manual CLI gated by --post+bearer.
- `scripts/meta-harness/company_os_promote_trace_router.py`: Promotes trained trace-router policy into trace_router_deltas via live API; manual, gated flags.
- `scripts/meta-harness/company_os_refiner_pass.py`: Company OS side of the Continual-Harness refiner pipeline; review-only artifacts.
- `scripts/meta-harness/company_os_task_overlay.py`: Applies/clears a task-local harness overlay via live API POST; manual CLI only.
- `scripts/meta-harness/flash_evolve_eval.py`: FlashEvolve-style bounded-parallel eval-stage overlap for meta_harness.py.
- `scripts/meta-harness/gepa_task_prompt_optimizer.py`: GEPA-style task-prompt optimizer feeding meta_harness.py overrides; manual CLI.
- `scripts/meta-harness/harness_delta_filled.py`: Validation schema for filled harness-delta artifacts shared by refiner and delta-apply scripts.
- `scripts/meta-harness/preflight_ollama.py`: Meta-harness preflight reusing ollama-prewarm.sh before a live run.
- `scripts/meta-harness/preflight_stack.py`: Verifies Company OS + agent-chat runtime reachable before a live meta-harness run.
- `scripts/meta-harness/proposer.py`: GEPA-style proposer turning failure taxonomy into harness-mutation candidates.
- `scripts/meta-harness/requirements.txt`: Python deps (pyyaml/httpx/jsonschema, optional smolagents) for the meta-harness venv.
- `scripts/meta-harness/runtime_policy_research.py`: Artifact-only RuntimePolicyDelta research tool; cannot post/approve/activate itself (own docstring).
- `scripts/meta-harness/test_company_os_delta_apply.py`: Tests for company_os_delta_apply.py.
- `scripts/meta-harness/test_company_os_llm_refiner.py`: Tests for company_os_llm_refiner.py and harness_delta_filled validation.
- `scripts/meta-harness/test_company_os_overlay_from_delta.py`: Tests for overlay markdown extraction from filled deltas.
- `scripts/meta-harness/test_company_os_promote_and_m5.py`: Tests for promotion-ledger write and M5 export/score/dry-run.
- `scripts/meta-harness/test_company_os_refiner_pass.py`: Tests for Company OS agent-chat refiner artifact generation.
- `scripts/meta-harness/test_flash_evolve_eval.py`: Tests for flash_evolve_eval bounded parallel runner.
- `scripts/meta-harness/test_gepa_task_prompt_optimizer.py`: Unit tests for GEPA task prompt optimizer proxy fitness + override loading.
- `scripts/meta-harness/test_runtime_policy_research.py`: Behavior tests for governed runtime-mechanism research artifacts.
- `scripts/refiner-hsm-eval-smoke.sh`: Runs hsm-eval (real LLM) then refiner-jsonl-pass.py on its turns_hsm.jsonl output.
- `scripts/refiner-jsonl-pass.py`: Continual-Harness-style offline refiner gate on hsm-eval/meta-harness turns_hsm.jsonl; deterministic, no LLM calls.
- `scripts/run_company_eval.sh`: Turnkey wrapper running an eval-pack YAML through meta_harness.py (via pack_loader.py at runtime).
- `scripts/test_refiner_jsonl_pass.py`: Unit + integration checks for refiner-jsonl-pass.py.
- `config/hsm_harness.example.json`: Example knob file matching hsm_meta_harness's HsmRunnerConfig candidate format, not the (nonexistent) promoted default.
- `src/bin/hsm_meta_harness.rs`: Meta-harness knob search + pareto frontier + promote-to-file; promoted output is an N4 island nothing else reads.

</details>

### N3 HSM-II outer loop (20)

- **Why it looks related:** `src/harness/{runtime,events,store,types}.rs` are named like the prod runtime. The SQLite run archive and proposer sit in `src/eval`.
- **Why it isn't on the COS path:** `HarnessRuntime`'s only callers are `src/eval/runner.rs:178,1409` and `src/bin/hsm_cc_orchestrate.rs:101`; there are zero in `src/company_os`. `auto-harness-hsm` is a vendored outer loop that benchmarks against an external yc-bench checkout.

<details><summary>20 files</summary>

- `scripts/nemotron-sglang-eval-matrix.sh`: Outer-loop matrix over SGLang decoding modes; each iteration runs the separate HSM-II harness smoke, not company-os-up.sh.
- `scripts/run-meta-harness-ollama-8.sh`: Full 8-task meta-harness outer-loop run against local Ollama Qwen3.5-4B.
- `scripts/run-meta-harness-then-harbor-ollama.sh`: Outer-loop chain: meta-harness 8-task run then Harbor eval gate.
- `src/harness/events.rs`: P1: move to src/eval/harness_runtime/. Trace envelope for the HSM-II-only HarnessRuntime (src/eval, hsm_cc_orchestrate), not Company OS.
- `src/harness/runtime.rs`: P1: move to src/eval/harness_runtime/ (HSM-II HarnessRuntime). HSM-II-only turn-lifecycle JSONL logger; a different type from prod hsm_agent
- `src/harness/store.rs`: P1: move to src/eval/harness_runtime/. JSONL event-log backing for the HSM-II-only HarnessRuntime, not Company OS.
- `src/harness/types.rs`: P1: move to src/eval/harness_runtime/. Core types for the non-prod HarnessRuntime; unused outside its own tests.
- `external_integrations/auto-harness-hsm/README_HSM.md`: HSM-specific fork doc for the outer-loop yc-bench/company-portfolio benchmarking; external to COS.
- `external_integrations/auto-harness-hsm/benchmark.py`: Outer-loop benchmark dispatcher; adapted with a yc_hsm backend branch for HSM company sims.
- `external_integrations/auto-harness-hsm/gating.py`: Two-step gate (eval-suite pass rate + full benchmark) driving promotion in the vendored outer loop.
- `external_integrations/auto-harness-hsm/list_worst_turns.py`: Debug tool listing worst-scoring turns from yc_hsm aggregate results.
- `external_integrations/auto-harness-hsm/prepare.py`: Workspace/baseline bootstrap; branches into a yc_hsm-specific setup path.
- `external_integrations/auto-harness-hsm/record.py`: Appends one outer-loop iteration result to results.tsv after a gated commit.
- `external_integrations/auto-harness-hsm/run_yc_bench_all_seeds.sh`: Drives an external yc-bench checkout per seed for HSM market-company simulation rollouts.
- `external_integrations/auto-harness-hsm/summarize_yc_bench_market_grid.py`: Aggregates all HSM marketplace-company yc-bench rollouts into a portfolio summary line.
- `external_integrations/auto-harness-hsm/ychsm_benchmark_runner.py`: Custom BenchmarkRunner mapping yc-bench rollout JSON to task rewards for one HSM market config.
- `src/eval/artifacts.rs`: Self-described outer-loop artifact/run-index writer; only consumed inside src/eval and src/bin/hsm_*.
- `src/eval/external.rs`: Subprocess hook for external TB2/SWE-style graders, used only by the outer-loop binary hsm_outer_loop.
- `src/eval/proposer.rs`: Builds coding-agent proposer context (harness files + past SQLite runs) for the outer loop only.
- `src/eval/run_store.rs`: SQLite run archive backing the outer loop's query/dedupe/FTS over past runs.

</details>

### N4 Promoted-config island (3)

- **Why it looks related:** Directory named `company_os_harness` holding an `active-policy` file.
- **Why it isn't on the COS path:** No reader in `src/` or `crates/` (grep `company_os_harness`). The only use is `scripts/company-os-release-digest.mjs:10`, which digests the example file. The same island pattern holds for `config/hsm_harness.default.json`, which does not exist on disk; `hsm_meta_harness.rs:22` promotes into it and nothing reads it.

- `config/company_os_harness/active-policy.example.json`: Config island; hsm_console doctor probes presence only, never loads/applies prompt_addendum or patches to a live prompt.
- `config/company_os_harness/history/.gitkeep`: Git placeholder keeping the empty history/ directory tracked.
- `config/company_os_harness/policies/.gitkeep`: Git placeholder keeping the empty policies/ directory tracked.

### N5 Product UI (6)

- **Why it looks related:** Product-facing surfaces: marketing and template contracts, plus desktop adapters compiled into Zeron.
- **Why it isn't on the COS path:** No request assembly. `compatible.rs` self-describes as outside the Company OS integration. `mock.rs` is a demo harness (it is compiled into the shipped binary; see D).

- `scripts/company-os-freeflow-vocab.sh`: Manual export of dictation vocabulary for the FreeFlow product integration.
- `scripts/company-os-paperclip-parity-contract.test.mjs`: Validates productized Paperclip parity surfaces (marketplace page, http_api.rs).
- `scripts/company-os-task-templates.test.mjs`: Contract for config/company-os-task-templates.v1.json and generated marketing pages.
- `scripts/workflow-recipe-registry.test.mjs`: Tests presence of named workflow-recipe slugs (implement-reviewed, debug-until-green, etc.) in the console's recipe registry.
- `external/company-os-desktop/crates/harness/src/compatible.rs`: Fork-authored desktop feature explicitly scoped OUTSIDE Company OS integration — not harness plumbing for Company OS itself.
- `external/company-os-desktop/crates/harness/src/mock.rs`: Scripted demo/dev harness for engine and UI testing/demos; compiled into the real binary but functionally unrelated to Company OS business l

### N6 Company wiki (107)

- **Why it looks related:** SKILL.md playbooks, templates, and AGENTS.md: text that looks like prompts.
- **Why it isn't on the COS path:** `skill_library.rs:73-90` lists skills for the UI only. `register_skill_md_tools` is called only by `src/personal/enhanced_agent.rs:724` and a diagnostics function (`runtime_composition.rs:497`), never by the prod `register_all_tools`. Skill text reaches a worker prompt only through promoted, trusted, enabled `company_skills` rows (`http_worker.rs:3521-3536`), and only `web-clone` is seeded (`http_companies.rs:2755-2856`). Root `AGENTS.md`/`CLAUDE.md` are read by dev agents, not by COS.

<details><summary>107 files</summary>

- `scripts/build_company_os_business_review.py`: One-off investor/business-review pptx builder.
- `scripts/company-os-cost-model.mjs`: Business/infra cost-model calculator, not runtime code.
- `scripts/company-os-cost-model.test.mjs`: Tests file scripts/company-os-cost-model.mjs.
- `scripts/company-os-execution-harness-contract.test.mjs`: Doc/config contract for the human execution-harness rubric (not a runtime harness).
- `scripts/company-os-harness-atlas.test.mjs`: Tests the public marketing "harness atlas" comparison page data.
- `scripts/company-os-onboarding-docs.test.mjs`: Validates docs/QUICKSTART.md and install.sh --help stay in sync.
- `scripts/company-os-service-objectives.test.mjs`: Validates config/company-os-service-objectives.v1.json against docs/OPERATIONAL_OWNERS.md.
- `scripts/company-os-status-routing-contract.test.mjs`: Asserts a section exists in skills/company-os-closed-loops/SKILL.md.
- `skills/browser-verification-loop/SKILL.md`: Mined corpus guidance surfaced to coding agents via quality-pack MCP; not seeded into company_skills
- `skills/codex-loop/AGENTS.md`: Dev-facing orchestration notes for Claude Code/Codex running this repo's Codex Loop; no COS import path
- `skills/codex-loop/LICENSE`: License text for the skill package, not read by any COS code path
- `skills/codex-loop/SKILL.md`: Skill for a coding agent (Claude Code/Codex) orchestrating PRD stories in this repo; never imported into company_skills
- `skills/codex-loop/agents/openai.yaml`: Alt-model config for the skill's own subagent, not read by COS runtime
- `skills/codex-loop/parallel-subagent-prompt.md`: Prompt template used by Claude Code/Codex itself when running codex-loop, not COS AgentChat
- `skills/codex-loop/prd.example.json`: Sample data for authors of a prd.json, never read by COS
- `skills/codex-loop/subagent-prompt.md`: Prompt template used by the coding agent itself, not injected into a COS request
- `skills/colgrep-company-os/SKILL.md`: Dev-agent guide for zvec-grep/ColGREP workspace search; not imported into company_skills or any prompt
- `skills/company-os-attune/SKILL.md`: Dev/operator guide for building Attune CDP-injection sidecar service; the real service code never reads this SKILL.md
- `skills/company-os-attune/references/ATTUNEMENT_API.md`: API reference doc for developers building attunements, not read by the runtime
- `skills/company-os-closed-loops/SKILL.md`: Operator playbook for running/repairing Company OS itself; capability_refs tag is metadata, not a body-injection trigger for this slug
- `skills/context-engineering/context-compression/SKILL.md`: Generic context-engineering authoring guide for a coding agent; no COS seed/import path names this slug
- `skills/context-engineering/context-degradation/SKILL.md`: Generic context-engineering authoring guide for a coding agent; no COS seed/import path names this slug
- `skills/context-engineering/harness-engineering/SKILL.md`: Generic context-engineering authoring guide for a coding agent; no COS seed/import path names this slug
- `skills/context-engineering/tool-design/SKILL.md`: Generic context-engineering authoring guide for a coding agent; no COS seed/import path names this slug
- `skills/document-parsing-company-os/SKILL.md`: Operator/dev doc describing an existing COS ingest pipeline; the doc itself is never fed into a prompt
- `skills/document-sandbox-company-os/SKILL.md`: Operator/dev doc describing executor-sandbox document extraction; not imported into company_skills
- `skills/edit-to-preview-workflow/SKILL.md`: Frontend-verification guidance surfaced through the read-only quality-pack MCP report, not injected into a COS AgentChat/worker prompt
- `skills/evm-token-due-diligence/SKILL.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/package.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/attribution.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/deep-investigations.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/examples.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/launch-platforms.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/output-standard.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/risk-surfaces.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/robinhood-chain.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/target-packet.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/references/uniswap-v3-v4.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/scripts/lib/evm.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/scripts/lib/keccak.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/scripts/lib/logs.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/scripts/rpc-pin.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/scripts/validate-manifest.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/evm-lib.test.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-conflicting-identity.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-fake-pin.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-fork-unverified.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-malformed-address.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-pass-without-evidence.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-placeholder-pin.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-same-symbol-other-chain.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-unbounded-language.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-unknown-as-pass.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-unpinned-scope-chain.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-unresolved-with-value.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/reject-wrong-target-report.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/report-unbounded.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/report-valid.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/report-wrong-target.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/fixtures/valid.json`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/keccak.test.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/logs.test.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/rpc-pin.test.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/evm-token-due-diligence/tests/validate-manifest.test.mjs`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/explain/LICENSE`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/SKILL.md`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/agents/openai.yaml`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/references/check-in.md`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/references/grounding.md`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/references/intake.md`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/references/rendering.md`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/explain/scripts/validate_artifact.py`: No real reference to skills/explain found anywhere; all refgraph hits are coincidental matches on the word "explain"
- `skills/gepa-optimize-anything/ARCHITECTURE.md`: Design doc for the skill's own self-optimization loop; unrelated to src/optimize_anything (a separate historical Ollama research module, har
- `skills/gepa-optimize-anything/SKILL.md`: Generic GEPA prompt/skill optimizer skill; cited only as manual-fallback text in a COS error response, not injected into any agent prompt
- `skills/llm-tool-skill-reasoning/SKILL.md`: Meta-guide for coding agents on tool-vs-skill selection; describes skills_list/skill_md_read (personal-agent only, see src/personal/enhanced
- `skills/luna-sol-dual-model/SKILL.md`: Routing convention for a human/dev agent's own Codex session (Luna/Sol models); no COS code path reads it
- `skills/modern-web-guidance/SKILL.md`: Content-contract-tested authoring guide; the console test proves the doc's wording, it does not import the doc into any request
- `skills/para-memory-files/SKILL.md`: PARA-method memory convention for a coding agent's own note-taking; not the COS memory subsystem (company_memory_* tools)
- `skills/para-memory-files/references/schemas.md`: Schema reference for the PARA skill's own files, not read by COS
- `skills/predict-rlm/SKILL.md`: Guide for building a Python predict-rlm agent; standalone dev tool, no COS import path
- `skills/predict-rlm/references/TEMPLATES.md`: Template reference for the skill's own authors
- `skills/private-corpus-recall/SKILL.md`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/private-corpus-recall/scripts/search.sh`: Not a duplicate: diff -rq followed the symlink. Dev-agent skill; listable via skill_library.rs, never injected into a COS prompt.
- `skills/research-experiment-loop/SKILL.md`: ML research/eval-loop guide for a coding agent working in this repo; not the COS eval runner (src/eval/runner.rs is a separate, unrelated sy
- `skills/research-experiment-loop/references/EXPERIMENT_SPEC_CHECKLIST.md`: Checklist reference for the skill's own authors
- `skills/resume-beads-work/SKILL.md`: Beads-ledger resumption playbook for a coding agent (uses br/bv CLI); not part of the Company OS AgentChat/worker path
- `skills/resume-beads-work/agents/openai.yaml`: Alt-model config for the skill's own subagent
- `skills/skillopt-skillclaw/SKILL.md`: Meta-skill teaching how to use COS's real trace-to-skill promotion mechanism; describes it, is not injected by it
- `skills/unslop/SKILL.md`: Generic anti-AI-tell writing-style skill; unrelated to Company OS runtime
- `skills/web-clone/LICENSE`: License text for the skill package; not read by the bootstrap code
- `skills/web-clone/agents/openai.yaml`: Alt-model config for the skill's own subagent, unused by COS bootstrap
- `skills/workflow-council-debate-and-gate/SKILL.md`: Standalone dev-workflow playbook for a coding agent; no seed/import code names this slug anywhere
- `skills/workflow-debug-until-green/SKILL.md`: Standalone dev-workflow playbook for a coding agent; no seed/import code names this slug anywhere
- `skills/workflow-implement-reviewed/SKILL.md`: Standalone dev-workflow playbook for a coding agent; no seed/import code names this slug anywhere
- `skills/workflow-migration-with-approval/SKILL.md`: Standalone dev-workflow playbook for a coding agent; no seed/import code names this slug anywhere
- `skills/workflow-parallel-ticket-fleet/SKILL.md`: Standalone dev-workflow playbook for a coding agent; no seed/import code names this slug anywhere
- `skills/workflow-research-plan-implement/SKILL.md`: Standalone dev-workflow playbook for a coding agent; no seed/import code names this slug anywhere
- `AGENTS.md`: Root coding-agent instructions for Claude Code/Codex; imported by skills/company-os-closed-loops/SKILL.md as a doc pointer only (refgraph).
- `CLAUDE.md`: Claude Code entrypoint doc for developers; developer-facing only, not part of any prod prompt.
- `templates/hsmii/AGENTS.coowner_manager.example.md`: Example AGENTS.md snippet for the standalone personal-agent (HSMII_HOME) product, not Company OS.
- `templates/hsmii/operations.example.yaml`: Descriptive example ops config; file's own comment says no loader consumes it yet.
- `templates/hsmii/policy.example.yaml`: Example operator policy for the src/personal CLI agent's prompt assembly, a separate product from Company OS.
- `templates/hsmii/prompt_routes.example.yaml`: Example keyword-routed persona config for the personal-agent CLI, copied manually by an operator.
- `templates/hsmii/skills/README.md`: Setup doc for the personal-agent's Agent-Skills folders; a distinct root from the COS-scanned skill roots.
- `templates/hsmii/skills/company-artifact-design/SKILL.md`: Portable example seed for the company-expression-pack feature; checked by a doc-consistency test, never loaded by the runtime.
- `templates/hsmii/skills/company-artifact-design/assets/company-brand.css`: Example brand CSS shipped as the portable seed's foundation asset; test-fixture reference only.
- `templates/hsmii/skills/plan/SKILL.md`: Generic example "plan" skill referenced only by the repo's instruction-line-budget linter, not by any runtime skill loader.

</details>

### N7 Infra glue (270)

- **Why it looks related:** Named `company-os-*`, and many hit the live stack (smokes, readiness gates, CI).
- **Why it isn't on the COS path:** None is launched by `company-os` or written to at runtime. `company-os-market-readiness.sh` is referenced only by `AGENTS.md`. Nine `src/harness` modules serve only dev binaries (`hsm_cc_orchestrate`, `hsm_a2a_adapter`, `personal_agent`, bench).

<details><summary>270 files</summary>

- `scripts/agent-chat-endpoint-check.sh`: Live endpoint gate invoked only by the non-chain market-readiness script.
- `scripts/agent-os-milestone1-smoke.sh`: Manual Agent OS M1 smoke; not wired into any harness or CI.
- `scripts/agent-red-squigglies.sh`: Dev post-edit lint hook, not part of the AgentChat runtime.
- `scripts/agent-red-squigglies.test.mjs`: Tests file scripts/agent-red-squigglies.sh.
- `scripts/aggregate_task_trail_telemetry.py`: Standalone telemetry aggregator script; no caller found.
- `scripts/architecture-coverage.test.mjs`: CI-only architecture-map coverage test.
- `scripts/architecture-extraction-contract.test.mjs`: Repo-structure contract test; no CI wiring found in this sweep.
- `scripts/architecture-sync.mjs`: Pure architecture-map generator; dev/CI tool, also used by console predev hook.
- `scripts/beads-ranking-consistency.test.mjs`: Tests the beads-ranking-consistency dev tool.
- `scripts/bootstrap.sh`: Parallel design-partner bootstrap path; duplicates company-os-up.sh startup logic.
- `scripts/br-bv-tldraw-generator.test.mjs`: Tests the br/bv tldraw map generator (dev visualization tool).
- `scripts/cargo-reliable.sh`: Dev/CI cargo wrapper; not part of the AgentChat request path.
- `scripts/cargo-reliable.test.sh`: Tests file scripts/cargo-reliable.sh.
- `scripts/check-committed-tree-compiles.sh`: CI-only committed-tree compile gate.
- `scripts/check-committed-tree-starts.sh`: CI-only committed-tree startup gate.
- `scripts/check-http-api-line-budget.sh`: CI line-budget ratchet on http_api.rs.
- `scripts/check-http-api-line-budget.test.mjs`: Tests file scripts/check-http-api-line-budget.sh.
- `scripts/check-lease-hot-eligibility.sh`: CI migration ratchet protecting HOT-update eligibility.
- `scripts/check-memory-arbitrator-writes.sh`: Memory-arbitrator bypass ratchet; no CI wiring found in this sweep.
- `scripts/check-pinned-reads.sh`: CI pinned-read (symlink-swap) ratchet.
- `scripts/check-pinned-reads.test.mjs`: Tests file scripts/check-pinned-reads.sh.
- `scripts/check-run-status-authority.sh`: CI run-status terminality ratchet.
- `scripts/check-scheduled-workflow-liveness.mjs`: CI cron-liveness alarm for scheduled workflows.
- `scripts/check-scheduled-workflow-liveness.test.mjs`: Tests file scripts/check-scheduled-workflow-liveness.mjs.
- `scripts/check-skill-catalog.mjs`: CI dedup-skill-catalog gate over skills/.agents/.claude roots.
- `scripts/check-skill-catalog.test.mjs`: Tests file scripts/check-skill-catalog.mjs.
- `scripts/check-sqlx-bind-arity.mjs`: CI sqlx bind-arity gate.
- `scripts/check-sqlx-bind-arity.test.mjs`: Tests file scripts/check-sqlx-bind-arity.mjs.
- `scripts/check-task-state-authority.sh`: CI raw task-state-writer high-water-mark ratchet.
- `scripts/check-vendored-nanocodex.sh`: CI vendored-tree drift gate (third_party/nanocodex).
- `scripts/check_company_drift.py`: Manual drift checker for installed Paperclip company packs.
- `scripts/colgrep-company-workspace.sh`: Manual operator CLI for the workspace ColGREP search API.
- `scripts/command-architecture.mjs`: CI command-registry architecture-doc generator.
- `scripts/command-architecture.test.mjs`: Tests file scripts/command-architecture.mjs.
- `scripts/command-ratchet.mjs`: CI command-registry migration-ceiling ratchet.
- `scripts/command-ratchet.test.mjs`: Tests file scripts/command-ratchet.mjs.
- `scripts/company-os-asupersync-runtime-check.mjs`: CI compile-check for the opt-in asupersync-runtime feature.
- `scripts/company-os-backup-restore-test.sh`: Manual live backup/restore drill; not CI-wired.
- `scripts/company-os-browser-smoke.mjs`: Playwright console smoke invoked only by the non-chain market-readiness gate.
- `scripts/company-os-capability-graph.mjs`: Advisory source-derived capability-graph generator; not authoritative.
- `scripts/company-os-capability-graph.test.mjs`: Tests file scripts/company-os-capability-graph.mjs.
- `scripts/company-os-capability-proof.mjs`: Doc/capability cross-reference proof generator, dev tool only.
- `scripts/company-os-capability-proof.test.mjs`: Tests file scripts/company-os-capability-proof.mjs.
- `scripts/company-os-ci-coverage-contract.test.mjs`: Tests that company-os.yml path filters stay complete.
- `scripts/company-os-command-bootstrap.sh`: Sourced by typed command wrappers (broker/binding resolver), not the default up.sh chain.
- `scripts/company-os-command-bootstrap.test.mjs`: Tests file scripts/company-os-command-bootstrap.sh.
- `scripts/company-os-credential-boundary-proof.sh`: CI proof against an installed secured Compose stack.
- `scripts/company-os-data-lifecycle.test.mjs`: Data-lifecycle inventory doc contract, unapproved status per its own assertion.
- `scripts/company-os-database.test.sh`: Contract/parity proof for typed database command wrappers.
- `scripts/company-os-desktop-arm64-release-candidate.mjs`: Desktop release-candidate verifier, release tooling only.
- `scripts/company-os-desktop-arm64-release-candidate.test.mjs`: Tests file scripts/company-os-desktop-arm64-release-candidate.mjs.
- `scripts/company-os-desktop-capability-gate.mjs`: Doc-manifest validator for release-supported capability status.
- `scripts/company-os-desktop-download-artifact.sh`: Desktop dmg build+publish pipeline for the marketing download page.
- `scripts/company-os-desktop-download-artifact.test.mjs`: Tests file 102 (assertion-only, no execution).
- `scripts/company-os-desktop-lifecycle-smoke.mjs`: Full desktop clean-machine lifecycle smoke (install through purge), release tooling.
- `scripts/company-os-desktop-lifecycle-smoke.sh`: Thin shell wrapper for scripts/company-os-desktop-lifecycle-smoke.mjs.
- `scripts/company-os-desktop-lifecycle-smoke.test.mjs`: Tests file scripts/company-os-desktop-lifecycle-smoke.mjs.
- `scripts/company-os-desktop-live-smoke.mjs`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H11. Manual live smoke of the desktop MCP observe/computer too
- `scripts/company-os-desktop-release-evidence.test.mjs`: Tests files scripts/company-os-desktop-sbom.mjs and release-manifest.mjs together.
- `scripts/company-os-desktop-release-manifest.mjs`: Binds candidate+lifecycle+SBOM+source into one release manifest.
- `scripts/company-os-desktop-sbom.mjs`: CycloneDX SBOM builder for the desktop app.
- `scripts/company-os-desktop-schema-proof.sql`: SQL fixture proving the desktop-frame/ui-snapshot schema, not runtime code.
- `scripts/company-os-diagnostics.mjs`: CI diagnostic-report normalizer (cargo/ty/benchmark), dev tooling only.
- `scripts/company-os-diagnostics.test.mjs`: Tests file scripts/company-os-diagnostics.mjs's adapter library.
- `scripts/company-os-dist-sync.sh`: Builds/pushes the public install repo; separate from the runtime chain.
- `scripts/company-os-e2e-smoke.sh`: Manual curl e2e smoke; can auto-start company-os-up.sh but isn't invoked by it.
- `scripts/company-os-execution-contracts.mjs`: CLI for the canonical execution-contract evidence suite; manual/dev use.
- `scripts/company-os-execution-contracts.test.mjs`: Tests file scripts/company-os-execution-contracts.mjs's reporter/runner library.
- `scripts/company-os-execution-profile-smoke.sh`: Manual smoke for Auto/harness/fallback execution-profile routing.
- `scripts/company-os-first-run-check.sh`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H11. CI first-run contract against a fresh install.sh-produced
- `scripts/company-os-free-model-smoke.sh`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H4. Manual free-model E2E smoke of the execute-worker RLM REPL
- `scripts/company-os-governed-action-qualification.mjs`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H10. Manual CLI evaluating governed-action qualification invar
- `scripts/company-os-harness-constitution.mjs`: CI instruction-line-ceiling gate for AGENTS.md/SKILL.md files.
- `scripts/company-os-harness-constitution.test.mjs`: Tests file scripts/company-os-harness-constitution.mjs.
- `scripts/company-os-import-orchestra-skills.sh`: One-off operator tool importing a third-party skill pack via curl.
- `scripts/company-os-infra-contracts.sh`: CI static infra/contract checks incl. content-greps of company-os-up.sh/agentchat.sh.
- `scripts/company-os-isolated-release-lane-contract.test.mjs`: Contract test for the isolated release-lane URL-construction recipe.
- `scripts/company-os-live-checks.mjs`: Manual read-only live-credential probe tool, side-effect gated.
- `scripts/company-os-market-readiness.sh`: Operator-run market-readiness gate; not part of the runtime chain.
- `scripts/company-os-maturity-attestation.mjs`: Ed25519 dual-signer attestation library for maturity-gate evidence.
- `scripts/company-os-maturity-report.mjs`: Maturity-gate report generator invoked only by the non-chain readiness gate.
- `scripts/company-os-maturity-report.test.mjs`: Tests file scripts/company-os-maturity-report.mjs.
- `scripts/company-os-multitenant-stress.sh`: Manual bounded multi-tenant stress/isolation proof; not CI-wired.
- `scripts/company-os-mutation-auth-inventory.mjs`: Static route-guard audit; CI gate only, never spawned by up.sh or the dispatcher.
- `scripts/company-os-mutation-receipt-coverage.mjs`: Static receipt-writer coverage audit; CI gate only.
- `scripts/company-os-new-operator-smoke.sh`: New-operator proof script; manual, not on default launch chain.
- `scripts/company-os-oauth-contract-tests.py`: Extracts connector_oauth.rs session_core into an isolated Cargo manifest to test in isolation; manual.
- `scripts/company-os-omp-codex-causal.test.sh`: Manual causal-chain verification; runs cargo test -p zeron-harness in external/company-os-desktop.
- `scripts/company-os-papercuts-schema.test.sh`:
- `scripts/company-os-pgrust-proof.mjs`:
- `scripts/company-os-policy-conflict-proof.mjs`:
- `scripts/company-os-pool-capacity-check.sh`:
- `scripts/company-os-postgres-pitr-drill.sh`: Manual PITR drill runbook (docs/company-os/POSTGRES_PITR_PLAN.md); matches memory note 'no retained base backup'.
- `scripts/company-os-postgres-wal-archiving.sh`:
- `scripts/company-os-production-proofs.test.mjs`:
- `scripts/company-os-provider-broker`: Desktop harness Default-impl (external/company-os-desktop/crates/harness/src/acp/desktop_control.rs:123) references installed path /opt/comp
- `scripts/company-os-provider-evidence-recorder`:
- `scripts/company-os-quality-verdict-e2e.sh`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H12.
- `scripts/company-os-reason-code-catalog.mjs`:
- `scripts/company-os-reason-code-catalog.test.mjs`:
- `scripts/company-os-reflex-openrouter-smoke.sh`: Smoke doc says 'after console up' -- manual, not auto-run by any skill-loading mechanism.
- `scripts/company-os-release-admission.mjs`:
- `scripts/company-os-release-digest.mjs`:
- `scripts/company-os-release-lane-proof.sh`:
- `scripts/company-os-release-lane-provision.sh`:
- `scripts/company-os-release-lane-provision.test.mjs`:
- `scripts/company-os-release-spine-contract.test.mjs`:
- `scripts/company-os-resolve-binding.sh`:
- `scripts/company-os-rtk-contract.test.mjs`: Checks infrastructure/docker/Dockerfile pins an RTK binary by checksum.
- `scripts/company-os-run-admission-audit.mjs`:
- `scripts/company-os-run-ledger-drift-contract.test.mjs`:
- `scripts/company-os-run-ledger-drift.sh`:
- `scripts/company-os-runtime-grants-check.mjs`: LIVE-database assertion but only run manually/CI, not by up.sh.
- `scripts/company-os-sacred-loops-guard.test.sh`:
- `scripts/company-os-sacred-loops.sh`:
- `scripts/company-os-sigint-smoke.mjs`: Spawns target/debug/hsm_console directly to test SIGINT handling; CI/manual only, not part of up.sh.
- `scripts/company-os-supply-chain-gate.mjs`:
- `scripts/company-os-supply-chain-gate.test.mjs`:
- `scripts/company-os-tenant-isolation-inventory.mjs`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H10. Live-DB schema inventory tool; run manually/by other prob
- `scripts/company-os-tenant-isolation-probe.mjs`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H10. Adversarial DB-layer tenant isolation probe; manual.
- `scripts/company-os-terminal-settlement-integrity-contract.test.mjs`: Subject matches memory note on terminal-settlement lease-less zombies.
- `scripts/company-os-terminal-settlement-integrity.sh`:
- `scripts/company-os-truth.sh`: Prints/validates config/company-os-truth.json manifest.
- `scripts/company-os-ttsr-schema.test.sh`:
- `scripts/company-os-worker-read-smoke.sh`:
- `scripts/company-os-workflow-pinning.test.mjs`: Meta-CI check that all workflow `uses:` refs are pinned by SHA.
- `scripts/company-os-write-ownership-contract.test.mjs`:
- `scripts/company-skill-functional-fixture-runner.mjs`: Functional fixture harness for skills; not itself directly run in the named CI steps we found.
- `scripts/company_os_backup.sh`:
- `scripts/company_os_postgres.sh`: Standalone manual docker-compose wrapper; duplicate logic of up.sh's own postgres bootstrap (see company_os_postgres_local.sh for the actual
- `scripts/company_os_restore.sh`:
- `scripts/company_os_vector_optimizer.py`: Offline vector-index tuning tool; explicitly does NOT treat the vector store as source of record -- PostgreSQL stays authoritative.
- `scripts/complexity-signal.mjs`:
- `scripts/context_benchmark.sh`: Benchmarks context-assembly quality; CI regression gate, does not feed back into the running prod harness.
- `scripts/demo_multi_agent.sh`: Manual demo script for hsm-council-demo / A2A delegation dry-run.
- `scripts/dependency-boundaries.mjs`:
- `scripts/dependency-boundaries.test.mjs`:
- `scripts/dependency-dag.test.mjs`: Tests scripts/lib/dependency-dag.mjs (beads readiness DAG library).
- `scripts/document-parse-smoke.sh`:
- `scripts/dsh-adaptation-catalog.test.mjs`: Validates config/dsh-company-os-adaptations.v1.json against a pinned source commit.
- `scripts/env-example-contract.test.mjs`:
- `scripts/eval_scheduler.sh`: Optional per-company eval cron dispatcher; opt-in only, off by default.
- `scripts/event-stream-anchor-store.mjs`: Operator-owned file-backed anchor store for exported event-stream heads; not invoked automatically.
- `scripts/execution-contracts/catalog.mjs`:
- `scripts/execution-contracts/input-inventory.mjs`:
- `scripts/execution-contracts/runner.mjs`:
- `scripts/execution-contracts/streaming-baseline.mjs`:
- `scripts/extract_claude_code_from_npm.sh`: Vendoring/extraction tool; pinned version 2.1.88 matches the 'unpublished claude-code 2.1.88' harness note.
- `scripts/fixtures/governed-contractor-sink.mjs`: Test fixture HTTP sink for governed-contractor tests.
- `scripts/generate-architecture-md.sh`: Manual regeneration of ARCHITECTURE.generated.md from hsm_archviz.
- `scripts/generate-audit-inventory.mjs`:
- `scripts/generate-br-bv-decision-envelope.mjs`: br/bv beads tooling.
- `scripts/generate-br-bv-tldraw-payload.mjs`:
- `scripts/generate-persona-evidence-pack.mjs`:
- `scripts/gestion-velora-knowledge.mjs`: Offline knowledge-prep CLI for one customer pack (Gestion Velora); output used as TEST fixture data only, not loaded at runtime.
- `scripts/gestion-velora-knowledge.test.mjs`:
- `scripts/gestion-velora-lighthouse.mjs`:
- `scripts/gestion-velora-lighthouse.test.mjs`:
- `scripts/handbook-approval-race.test.mjs`:
- `scripts/handbook-proposals-postgres.test.mjs`:
- `scripts/handbook-publication-admission-race.test.mjs`:
- `scripts/hang-triage.sh`: Operator runbook: process+DB hang evidence capture; matches memory note on macOS `sample` shim.
- `scripts/hermes-hsm-parity-audit.mjs`: Audits config/hermes-hsm-parity.v1.json ledger against source-only adapter-lifecycle reports.
- `scripts/hermes-hsm-parity-audit.test.mjs`:
- `scripts/hsm-agent-browser-gate.sh`: Gates the standalone hsm_agent-web wasm-bindgen build; script's own comments say this is separate from the Company OS/runtime inventory.
- `scripts/hsm-agent-minimal-gate.sh`: Gates a standalone target/release/hsm_agent binary, explicitly separate from Company OS.
- `scripts/hsm-agent-minimal-measure.sh`:
- `scripts/hsm-agent-minimal-regression.sh`:
- `scripts/hsm-agent-wasi-http-gate.sh`:
- `scripts/hsm-agent-wasm-fetch-gate.sh`:
- `scripts/hsm-extension-conformance.mjs`: Extension-SDK (PLUGIN_RING) contract checks; manual/local only, not wired into CI.
- `scripts/hsm-extension-full-conformance.sh`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H3.
- `scripts/hsm-extension-full-conformance.test.mjs`:
- `scripts/hsm-vcs-broker-adversarial-macos.sh`:
- `scripts/hsm-vcs-broker-installed-status-macos.sh`: Manual macOS root diagnostic for the VCS-broker LaunchDaemon; not invoked by company-os-up.sh.
- `scripts/import_qwen9b.sh`: Manual one-off model download/import into Ollama; no repo caller.
- `scripts/import_qwen_q3km.sh`: Manual one-off Ollama model import (35B Q3_K_M); no repo caller.
- `scripts/imported-hermes-skill-proof.mjs`: CI proof that imported Hermes skills' functional fixtures pass; separate from live company_skills DB promotion (SPINE H2).
- `scripts/install-document-parsers.sh`: Manual dependency installer for document ingest (OfficeMD/LiteParse).
- `scripts/install-hsm-agent.sh`: Prebuilt hsm_agent release installer used by release-verification CI only.
- `scripts/install-hsm-vcs-broker-macos.sh`: Strict IFF rule: not on the open path, writes nothing at runtime; it verifies H10. Manual sudo installer for the VCS-broker LaunchDaemon tha
- `scripts/install-sensitive-dsl-validators.sh`: CI-only installer for terraform/helm/kustomize/kubeconform/checkmake.
- `scripts/kb-builder-via-srt.sh`: Manual sandboxed (srt) wrapper to run kb_builder; no repo caller found.
- `scripts/lib/company-os-diagnostic-adapters.mjs`: Formats linter/typecheck output for the agent-facing post-edit drift guard; dev tooling only.
- `scripts/lib/dependency-dag.mjs`: Tarjan SCC/dependency-graph helper for beads (br/bv) tooling.
- `scripts/lib/retirement-clock.mjs`: Deadline-ratchet helper for the runtime-inventory CI governance gate.
- `scripts/lint_markdown.py`: Repo-wide Markdown hygiene linter; CI/manual only.
- `scripts/lint_markdown.test.py`: Unit tests for lint_markdown.py title/fence rules.
- `scripts/markdown_unlabeled_fence_allowlist.txt`: Baseline allowlist data consumed only by lint_markdown.py.
- `scripts/nanocodex-parity-eval.sh`: Parity/security-regression gate pinning a vendored nanocodex reference commit.
- `scripts/nemotron-sglang-smoke.sh`: Connectivity smoke test against a local SGLang OpenAI-compatible endpoint.
- `scripts/nemotron-sglang-up.sh`: Manual Docker starter for the SGLang model server; unlike vllm-up.sh, not even hinted at by up.sh.
- `scripts/observability-dashboards-bootstrap.sh`: One-shot local-dev OpenSearch Dashboards setup for the Agent Traces workspace/dataset.
- `scripts/observability-opensearch-bootstrap.sh`: Installs the OpenSearch index template/alias prod spans would land in; setup-only.
- `scripts/ollama-pull-chat-model.sh`: up.sh never runs this script; only echoes the command name as operator guidance (regex referrer was a false positive).
- `scripts/open-br-bv-tldraw.sh`: Manual dev viewer that opens the tldraw offline app with a generated br/bv ledger payload.
- `scripts/operator-routing-parity-fixture.mjs`: Dev fixture generator keeping TS operator-routing heuristics and their Rust port byte-identical; not run at request time.
- `scripts/overeasy_experiment/README.md`: Documents the opt-in Overeasy remote-sandbox feasibility experiment; explicitly no production coupling.
- `scripts/overeasy_experiment/experiment.py`: Local validator for the Overeasy experiment's 20-case pack; simulation results marked not_evidence.
- `scripts/overeasy_experiment/modal_app.py`: Opt-in Modal remote runner; no Company OS/VCS-broker credential, returns content-addressed evidence only.
- `scripts/overeasy_experiment/requirements.txt`: Single pinned dependency for the Overeasy experiment.
- `scripts/overeasy_experiment/scenarios.json`: Pinned overeasy release/sha256 + Modal app config + scenario list for the experiment.
- `scripts/overeasy_experiment/test_experiment.py`: Contract tests for the bounded Overeasy experiment scripts.
- `scripts/package-companyos-bundle.sh`: Builds a signed portable Company OS device bundle for release CI; needs COMPANYOS_SIGNING_KEY.
- `scripts/patch_brand_growth.py`: One-off content author for company-pack agent/skill files; feeds the real paperclip-import HTTP path but isn't itself invoked by it.
- `scripts/patch_canonicalize.py`: Rewrites VISION.md/CEO AGENTS.md to a canonical format for the paperclipai company-pack library.
- `scripts/patch_company_packs.py`: Injects YC-bench survival heuristics into the paperclipai company-pack library (sentinel-gated, re-runnable).
- `scripts/patch_mechanical_rules.py`: Adds mechanical IF/THEN decision rules to the same company-pack library.
- `scripts/pdf-ocr-smoke.sh`: Smoke-checks Poppler/Tesseract toolchain then runs the Rust pdf_text unit tests.
- `scripts/pgrust-pilot/queries.sql`: Named analytics SQL (workflow economics/failures/approval delays) for a pgrust pilot companion script.
- `scripts/pgrust-proof/authority.mjs`: Adversarial tenant-isolation proof against a throwaway Postgres fixture, not the live runtime DB.
- `scripts/pgrust-proof/io.mjs`: docker-compose exec/IO helper for the pgrust-proof suite.
- `scripts/pgrust-proof/primitives.mjs`: Concurrency-proof primitives (barrier/race) for the pgrust-proof suite.
- `scripts/pgvector-sweep.sh`: Read-only benchmark sweeping ivfflat/HNSW configs on a copy of company_memory_entries_stored.
- `scripts/plugin-ring-contract.test.mjs`: Static contract test that plugin-ring families are the only thing between the core HTTP chain and a family module.
- `scripts/product-spine-contract.mjs`: Mechanically enforces docs/company-os/PRODUCT_SPINE.json against src/lib.rs feature gates and canonical binaries.
- `scripts/product-spine-contract.test.mjs`: Self-proof for product-spine-contract.mjs via fixture trees that must fail each rule.
- `scripts/reality-proof-ledger-contract.mjs`: Enforces docs/company-os/REALITY_PROOF_LEDGER.md accounts for every REALITY_PROOF_INVENTORY.json row.
- `scripts/run_bench.py`: Builds and runs the deterministic company-os-workflow-benchmark binary; CI perf gate.
- `scripts/runtime-inventory-contract.mjs`: Enforces RUNTIME_INVENTORY.json decisions/retirement deadlines against actual repo files (the "quality ratchet" gate).
- `scripts/runtime-inventory-contract.test.mjs`: Self-proof for the retirement-deadline ratchet in runtime-inventory-contract.mjs.
- `scripts/runtime-removal-ledger-contract.mjs`: Enforces RUNTIME_REMOVAL_LEDGER.md accounts for every superseded/retired runtime row.
- `scripts/runtime-worktree-baseline.mjs`: git-status baseline diff tool for shared-tree hazard detection.
- `scripts/rust-complexity-signal.mjs`: Pre-commit complexity budget check over staged .rs files via cargo-reliable.sh.
- `scripts/rustc-low-memory-test-link.sh`: rustc wrapper disabling compact-unwind synthesis to keep the monolithic test binary linkable on low-memory macOS builders.
- `scripts/security-endpoint-telemetry-contract.test.mjs`: Docs contract test asserting endpoint-telemetry lanes are documented opt-in, not a default dependency.
- `scripts/security-endpoint-telemetry-smoke.sh`: Detects optional endpoint-security tools and writes a local evidence marker JSON; installs/changes nothing.
- `scripts/security-windows-endpoint-telemetry-smoke.ps1`: Windows PowerShell counterpart of the endpoint-telemetry smoke detector.
- `scripts/shared-tree-doctor.mjs`: Cross-session shared-checkout hazard detector; AGENTS.md tells agents to run it manually, it is not launch-chain code.
- `scripts/shared-tree-doctor.test.mjs`: Self-proof suite that builds broken fixture trees and demands the doctor catch them.
- `scripts/srt-smoke-destructive.sh`: Proves the `srt` sandbox blocks writes outside allowWrite; security regression proof for the tool used by kb-builder-via-srt.sh.
- `scripts/statica-native-parity-contract.test.mjs`: Asserts a "Statica-native" board/dead-star route family is mounted and schema-backed; CI contract, not launch chain.
- `scripts/sync-dsh-adaptation-catalog.mjs`: One-off generator syncing an external awesome-dsh-plugin README (pinned commit) into a config catalog the runtime later reads.
- `scripts/test_company_os_benchmark.py`: Unit tests for scripts/company-os-benchmark.py + compare_bench.py runner/comparator.
- `scripts/update_company_packs.py`: Staleness checker/fetcher for the same paperclip company-pack library the live import HTTP route consumes.
- `scripts/update_company_packs.sh`: One-line delegate to update_company_packs.py.
- `scripts/validate-ai-corpus-dataset-readiness.mjs`: Validates an AI-training-corpus readiness manifest against required governance gates (privacy, dedup, contamination).
- `scripts/validate-ai-corpus-dataset-readiness.test.mjs`: Confirms the current corpus manifest is honestly not-ready and performs no export.
- `scripts/validate-graphql.cjs`: Generic GraphQL SDL/schema validator utility.
- `scripts/validate-sensitive-dsls.mjs`: Runs terraform/helm/kustomize/kubeconform/checkmake over sensitive DSL files in CI.
- `scripts/validate-sensitive-dsls.test.mjs`: Fixture-based tests for validate-sensitive-dsls.mjs.
- `scripts/verify-beads-ranking-consistency.mjs`: Beads ranking/doctor consistency verifier; AGENTS.md tells agents to run it, it is not launch-chain code.
- `scripts/verify-codex-company-os-config.py`: Fails closed when the local Codex CLI config.toml would weaken HSM-II's authority boundary; manual/CI check.
- `scripts/verify-codex-company-os-injection.mjs`: Spawns the real ChatGPT desktop `codex app-server` binary to test MCP injection wiring; local integration check.
- `scripts/verify-extracted-harnesses.sh`: Verifies the optional claude-harness/agent-chat-harness sidecars build; those sidecars are opt-in on up.sh (HSM_CLAUDE_HARNESS=1 etc.) but t
- `scripts/vllm-profile.mjs`: Compiles a vLLM launch profile (flags/capabilities) consumed by vllm-up.sh.
- `scripts/vllm-profile.test.mjs`: Unit tests for compileVllmProfile() defaults/roles.
- `scripts/vllm-smoke.sh`: Smoke-checks a running vLLM endpoint's role/health.
- `scripts/vllm-up.sh`: Not actually invoked by up.sh (regex referrer was a false positive, same pattern as ollama-pull-chat-model.sh).
- `scripts/webauthn-browser-proof.mjs`: Disposable Playwright/CDP virtual-authenticator proof for the console's WebAuthn human-approval ceremony; mocks the HTTP layer.
- `skills/gepa-optimize-anything/extension.manifest.json`: Manifest describing the skill's own packaging, not registered as a COS tool/extension
- `skills/gepa-optimize-anything/scripts/artifact_io.py`: Python helper library for the skill's offline optimizer
- `skills/gepa-optimize-anything/scripts/persist_results.py`: Python helper for the skill's own optimizer output
- `skills/gepa-optimize-anything/scripts/run_local.py`: Main optimizer entrypoint the skill tells a human/dev agent to run manually
- `skills/gepa-optimize-anything/scripts/run_remote.py`: Remote-mode optimizer entrypoint, manual dev use only
- `skills/gepa-optimize-anything/scripts/self_optimize.sh`: Dev bootstrap script; not invoked by any CI workflow or COS code path
- `skills/gepa-optimize-anything/tests/integration_test.py`: secondary=test; manual verification script, not wired into CI or COS
- `src/harness/cc_orchestrator.rs`: P1: move to module owned by src/bin/hsm_cc_orchestrate.rs. Multi-agent orchestrator backing a standalone dev binary, not the AgentChat HTTP
- `src/harness/context_tier.rs`: P1: move to src/personal/ (personal_agent only). Tiered context budgets used only by the separate personal_agent binary.
- `src/harness/coordinator.rs`: P1: move to with cc_orchestrator (hsm_cc_orchestrate). Delegation-tracing helper used only by the non-prod cc_orchestrator dev tool.
- `src/harness/migrations.rs`: P1: move to module owned by src/bin/hsm_a2a_adapter.rs. Runtime-artifact migration runner used only by the separate hsm_a2a_adapter binary.
- `src/harness/resume.rs`: P1: move to dev-binary module (name collides with crates/hsm-agent-runtime/src/resume.rs). Cross-runtime resume-token map used only by separ
- `src/harness/runtime_baseline.rs`: P1: move to src/bench/ (promotion-gate benchmark). Tokio-executor benchmark harness for a promotion-gate comparison binary, not the AgentCha
- `src/harness/runtime_candidate.rs`: P1: move to src/bench/ (feature-gated candidate runtime). Evidence runner for a removable candidate runtime; feature-gated, not in the defau
- `src/harness/scheduler.rs`: P1: move to module owned by src/bin/hsm_a2a_adapter.rs. Lease-dedup scheduler used only by the separate hsm_a2a_adapter binary.
- `src/harness/session_persist.rs`: P1: move to src/api/ (appliance binaries). JSONL session-event persistence used only by the non-Company-OS appliance API binaries.
- `services/agent-chat-harness/package-lock.json`: Dependency lockfile only.
- `services/agent-chat-harness/tsconfig.json`: Build config only.
- `services/claude-harness/package-lock.json`: Dependency lockfile only.
- `services/claude-harness/tsconfig.json`: Build config only.

</details>

### N8 Vendor SDK untouched (33)

- **Why it looks related:** They sit inside a harness service directory.
- **Why it isn't on the COS path:** `services/claude-harness/.claude/skills/ax-*` is the `@ax-llm/ax` 21.0.9 skill bundle, and `skill_library.rs` scans only the repo-root `.claude/skills`. Neither `.memoire/*` copy has any reader. `auto-harness-hsm` packaging is upstream boilerplate.

<details><summary>33 files</summary>

- `services/claude-harness/.claude/skills/ax-agent-memory-skills/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc bundled with the npm package; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-agent-observability/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-agent-optimize/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-agent-rlm/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-agent/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-ai/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-audio/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-flow/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-gen/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-gepa/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-learn/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-llm/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.claude/skills/ax-signature/SKILL.md`: Vendored @ax-llm/ax authoring-skill doc; not scanned by Company OS skill_library.
- `services/claude-harness/.memoire/AGENTS.md`: Auto-generated memoire scaffold copy; no runtime code reads this path.
- `services/claude-harness/.memoire/HEARTBEAT.md`: Auto-generated memoire scaffold copy (refgraph's src/personal/enhanced_agent.rs "referrer" is a filename-only regex false lead, per SPINE ca
- `services/claude-harness/.memoire/SOUL.md`: Auto-generated memoire scaffold copy; personal_agent's SOUL.md read is from its own ~/.hsmii profile home, not here.
- `services/claude-harness/.memoire/TOOLS.md`: Auto-generated memoire scaffold copy; unreferenced by runtime code.
- `services/claude-harness/.memoire/project.json`: Auto-generated JS-project-scanner artifact, irrelevant to this Rust-based Company OS.
- `.memoire/AGENTS.md`: Root instance of the same vendored memoire scaffold found under services/claude-harness/.memoire (byte-identical to that copy).
- `.memoire/HEARTBEAT.md`: Auto-generated memoire scaffold; unreferenced by runtime code.
- `.memoire/SOUL.md`: Auto-generated memoire scaffold; unreferenced by runtime code.
- `.memoire/TOOLS.md`: Auto-generated memoire scaffold; unreferenced by runtime code.
- `.memoire/project.json`: Auto-generated JS-project-scanner artifact, irrelevant to this Rust-based Company OS.
- `external_integrations/auto-harness-hsm/.env.example`: Vendor tau2 env template, unmodified for the HSM/yc_hsm backend.
- `external_integrations/auto-harness-hsm/.gitignore`: Standard vendor gitignore for the vendored auto-harness python project.
- `external_integrations/auto-harness-hsm/Dockerfile`: Vendor Docker image build for tau2 sim; unmodified for HSM wiring.
- `external_integrations/auto-harness-hsm/LICENSE`: Unmodified upstream vendor license (NeoSigma auto-harness repo).
- `external_integrations/auto-harness-hsm/PROGRAM.md`: Vendor agent-loop instructions doc; zero HSM/yc-bench mentions, unmodified.
- `external_integrations/auto-harness-hsm/README.md`: Upstream vendor README describing the generic Tau3 benchmark loop.
- `external_integrations/auto-harness-hsm/agent/agent.py`: Vendor tau2 agent-under-optimization; unmodified for the HSM/yc_hsm backend.
- `external_integrations/auto-harness-hsm/docker-compose.yml`: Vendor compose file for local tau2 runs; unmodified for HSM.
- `external_integrations/auto-harness-hsm/experiment_config.yaml.template`: Generic tau-bench config template; the real HSM run config is config/external_yc_bench_seed*.json per README_HSM.md.
- `external_integrations/auto-harness-hsm/pyproject.toml`: Vendor Python package manifest; unmodified dependency set.

</details>

### N9 Dead/duplicate (61)

- **Why it looks related:** Live in `src/harness`, the loop crates, and a launched service.
- **Why it isn't on the COS path:** 26 `src/harness` modules have zero non-test callers. claude-harness is launched but refused (410). The session-kernel is unwired WIP (keep; `session_kernel/tool.rs` is being modified in the working tree). The deprecated script aliases name their replacements.

<details><summary>61 files</summary>

- `scripts/adapter-lifecycle-conformance.mjs`: Proof generator with no CI or launch-chain referrer found; verify before deleting.
- `scripts/adapter-lifecycle-conformance.test.mjs`: Tests file 1; nothing in .github/workflows runs it.
- `scripts/agent-chat-capability-matrix-check.sh`: Manual live capability-matrix smoke; unreferenced anywhere else.
- `scripts/company-os-meta-harness-ideal.sh`: Self-declared deprecated alias; superseded by scripts/company-os-harness.sh.
- `scripts/company-os-ollama-eval-up.sh`: Explicitly deprecated alias, superseded by scripts/company-os-harness.sh.
- `scripts/lib/hsm_intel_context.py`: Console->Python intel-context bridge is wired but dead: never called from the real agent-chat dispatch path.
- `scripts/meta-harness/test_hsm_intel_context.py`: Unit tests for hsm_intel_context.py's offline snapshot path; the module itself is unwired dead code (see lib/hsm_intel_context.py).
- `scripts/portable_base64.sh`: Orphaned utility with no callers repo-wide; only docs audit files mention it.
- `skills/gepa-optimize-anything/tests/unit_tests.rs`: secondary=test; dead test file — unreachable by cargo test despite importing real crate types; not a proven duplicate so action=keep, not de
- `crates/hsm-agent-runtime/src/session_kernel/aggregate.rs`: WIP replayable session-kernel adapter; not wired into run_admitted_agent_chat_inner yet.
- `crates/hsm-agent-runtime/src/session_kernel/capability.rs`: Same unwired session-kernel subsystem (product-spine WIP).
- `crates/hsm-agent-runtime/src/session_kernel/director.rs`: Same unwired session-kernel subsystem.
- `crates/hsm-agent-runtime/src/session_kernel/job.rs`: Same unwired session-kernel subsystem.
- `crates/hsm-agent-runtime/src/session_kernel/mod.rs`: Declares the unwired session-kernel submodules.
- `crates/hsm-agent-runtime/src/session_kernel/projection.rs`: Same unwired session-kernel subsystem.
- `crates/hsm-agent-runtime/src/session_kernel/tool.rs`: Same unwired session-kernel subsystem.
- `crates/hsm-agent-runtime/src/session_kernel/transcript.rs`: Same unwired session-kernel subsystem.
- `crates/hsm-agent-tools/src/code_mode.rs`: Governed code-mode protocol; company_os code_mode_* files exist but are never invoked from any router/tool (WIP).
- `crates/hsm-agent-tools/src/mcp_host.rs`: Sans-I/O MCP host scaffold; company_os MCP wiring uses mcp_protocol/mcp_config directly instead.
- `crates/hsm-agent-transport/src/model.rs`: Declared provider-neutral model seam; nothing implements or calls it -- executor.rs uses tower::Service instead.
- `crates/hsm-agent-transport/src/replay.rs`: Keyless replay provider for the separate hsm-agent-cli/ACP tooling, not the Company OS HTTP path.
- `src/harness/calendar.rs`: Google Calendar connector scaffold; never instantiated outside its own file.
- `src/harness/communication_drafting.rs`: Email/Slack drafting scaffold; never called.
- `src/harness/correction_detection.rs`: User-correction pattern detector; never called.
- `src/harness/data_comparison.rs`: SQL result comparison scaffold; never called (only an outgoing reference to result_verifier).
- `src/harness/deeplink.rs`: Deep-link parser re-exported from harness/mod.rs but never invoked.
- `src/harness/document_creation.rs`: Google Docs/PowerPoint generation scaffold; never called.
- `src/harness/easy_connectors.rs`: One-config-file connector onboarding scaffold; never called.
- `src/harness/email_management.rs`: Gmail API integration scaffold; never called.
- `src/harness/eval_grader.rs`: Standalone SQL/agent-output grader; never called.
- `src/harness/evidence_accumulation.rs`: Per-worker evidence accumulator scaffold; never called.
- `src/harness/experiment_gate.rs`: Experiment-to-field mapping store; never called.
- `src/harness/external_integrations.rs`: Slack/GoogleDocs/Notion connector framework; never called.
- `src/harness/fluidvoice.rs`: FluidVoice bridge scaffold; the real FreeFlow/voice integration (config/FREEFLOW_COMPANY_OS.md) does not go through this file.
- `src/harness/learning_extraction.rs`: Conversation-learning extractor; never called.
- `src/harness/memory_scoping.rs`: Global/personal/contextual memory-scoping store; never called -- not the prod memory system of record (that is pgvector via company_memory_h
- `src/harness/notebook_report.rs`: Jupyter notebook/report generator; never called.
- `src/harness/proactive_clarification.rs`: Ambiguous-query clarification detector; never called.
- `src/harness/query_patterns.rs`: Historical-query pattern extractor; never called.
- `src/harness/result_verifier.rs`: Query/tool-result verifier; only consumers are dead sibling modules -- no live path.
- `src/harness/self_correction.rs`: Self-correction retry loop; never called.
- `src/harness/sql_parser.rs`: Explicitly deprecated lexical SQL scanner; not used for authorization or parsing on the prod path.
- `src/harness/step_counter.rs`: Explicit step-count limiter; never called.
- `src/harness/table_lineage.rs`: Table lineage graph; never called.
- `src/harness/table_understanding.rs`: Pipeline-code table-meaning extractor; never called.
- `src/harness/task_state_prompt.rs`: Renders ledger.rs TaskState into a prompt block; the renderer itself is never called even though TaskState is live.
- `src/harness/unified_memory.rs`: \"Single source of truth\" memory store claim; never constructed anywhere live -- not the prod memory system of record.
- `services/claude-harness/README.md`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/package.json`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/ax_runner.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/chat_completions.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/company_runner.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/execution_events.test.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/execution_events.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/index.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/runner.test.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/runner.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/server.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/session_bridge.test.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/session_bridge.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.
- `services/claude-harness/src/types.ts`: Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling.

</details>

### N10 Research memory (15)

- **Why it looks related:** Memory, corpus, and decision-learning names.
- **Why it isn't on the COS path:** They write private corpora, an Agent-Me workspace, or research fixtures, never the COS event log. `research/hsm-research` is a metadata crate with no dependents.

- `scripts/agent_me_memory_bridge.py`: Writes to a separate Agent-Me workspace, not the Company OS DB/ledger.
- `scripts/ai_conversation_corpus.py`: Private AI-conversation redaction tool, explicitly not Company OS memory.
- `scripts/ai_corpus_semantic_index.py`: Private corpus SQLite index; explicitly isolated from Company OS memory.
- `scripts/company-os-cass-memory-check.mjs`: Health-checks the external cass_memory_system CLI, not Company OS memory.
- `scripts/company-os-cass-memory-promotion.mjs`: Evidence-generation bridge from the cass CLI; not a runtime memory writer.
- `scripts/company-os-pgrust-pilot.mjs`:
- `scripts/company_os_decision_learning_benchmark.py`: Decision-learning research pipeline; not part of Company OS runtime request path.
- `scripts/company_os_decision_learning_claims.py`:
- `scripts/company_os_decision_learning_live_fixture.py`: Seeds a disposable fixture company via the live HTTP API for a controlled synthetic proof; not on the default request path.
- `scripts/company_os_decision_learning_pilot.py`:
- `scripts/company_os_decision_learning_replay.py`:
- `scripts/company_os_decision_story_export.py`:
- `scripts/company_os_override_researcher.py`:
- `research/hsm-research/Cargo.toml`: Standalone metadata crate; a workspace member but not a dependency of any other crate.
- `research/hsm-research/src/lib.rs`: Research-module ownership/migration-status metadata registry; consumed only by its own crate/test.

## D. Lie / mix risks

**D1. An eval runner shares names with the prod runner.** There is no shared call path, but four name collisions invite confusion:
- **`HarnessRuntime` vs the prod loop.** `src/harness/runtime.rs` defines `HarnessRuntime`, an HSM-II JSONL turn logger that sits in `src/harness/` beside 24 prod modules. Its callers are `src/eval/runner.rs:178,1409` and `src/bin/hsm_cc_orchestrate.rs:101`; there are none in `src/company_os`. Prod runs `hsm_agent_runtime::RuntimeSession` (`http_companies.rs:5458`).
- **Two `resume.rs`.** `src/harness/resume.rs` serves dev binaries; prod uses `crates/hsm-agent-runtime/src/resume.rs`.
- **`scripts/company-os-harness.sh`** is a scored eval harness. It launches `company-os-up.sh` itself (`:80`), then runs `meta_harness.py` (`:103`), and is CI-wired (`.github/workflows/company-os.yml:362`). By name, it looks like the product launcher.
- **Two "agent-chat harness" modules.** `services/agent-chat-harness` (a regression client) and `web/company-console/app/lib/agent-chat-harness.ts` (`AgentChatTurnHarness`, imported by `WorkspaceRightRail.tsx:85`) are different things with the same name.

**D1a. A status surface says a lane is active that nothing uses. (FIXED 2026-09-24, see P0-3.)**
- up.sh starts `services/claude-harness` (`:1069`) and makes it **required** under `HSM_EXECUTION_BACKEND=claude` (`:504-508`).
- `runtime_console.rs:72-76` reports "Claude/Ax sidecar lane is active".
- Yet hsm_console refuses that backend with 410 (`execution_controller.rs:1377`), and nothing else calls the service. The service's own README (`:3-6`) agrees it must not settle tasks. So the status surface is the one that's wrong, and claude mode blocks startup on a sidecar that does nothing.

**D2. Two system prompts: in fact three prompt assemblies on the prod path.**
1. **AgentChat:** the const `AGENT_CHAT_SYSTEM_PROMPT` (`src/company_os/prompt_prefix.rs:20`) → `http_companies.rs:5419`; children reuse it (`subagent_delegation.rs:950`).
2. **Runtime chat completions:** `POST …/runtime/v1/chat/completions` (`http_companies.rs:258`) requires exactly one caller-owned system "Constitution" (`http_companies.rs:441-459`). `governed_prompt.rs` layers Company/Agent/Task text onto it when a runtime policy is active (`runtime_policy_apply.rs:54`).
3. **Native worker:** `prompt_program::protected_worker_prompt` (`http_worker.rs:~5469`), plus the DB skill block (`http_worker.rs:3869`).

`prompt_prefix.rs:5-7` says "the executor prepends one fixed system prompt every turn". That holds for AgentChat only. `prompt_receipts.rs` records all three, so they are observable rather than hidden. Root `AGENTS.md`/`CLAUDE.md` are **not** prepended to any COS request.

**D3. Vector store treated as system of record: not found on the prod path. A different SoR risk was found.**
- Prod memory is pgvector `memory_chunks` in the Company OS Postgres, via `src/company_os/company_memory_hybrid.rs`. It uses `harness::cache_aware_ordering` only to reorder results (`:569-594`).
- `src/harness/unified_memory.rs` calls itself a "single source of truth" but is never constructed (N9), and `memory_scoping.rs` is never called (N9).
- `scripts/company_os_vector_optimizer.py` states that Postgres stays authoritative.
- **Risk found instead: file-backed approvals on the tool path.** The prod registry calls `crate::harness::ApprovalService::from_env()` (`src/tools/registry.rs:3201`), and its store is a JSON file (`src/harness/approval.rs:58-70`, `fs::read_to_string`/`fs::write(store_path)`), not the COS event log. `tool_checkpoint.rs` writes JSONL into the thread workspace, and `ledger.rs` `TaskState` is in-memory.
- **Eval evidence bypasses COS.** Results from the Console's `/api/eval-run` go to Supabase (`scripts/meta-harness/persist.py:5,78-85`), not COS.

**D4. company-os-up.sh not called by company-os: false on the default path, but the path has holes.**
- **The call exists.** `./company-os` → `scripts/company-os:8,34` → `scripts/company-os-agentchat.sh:48` (the `STACK_COMMAND` default) → `:317 bash "$STACK_COMMAND"`.
- **Untracked launch files (corrected 2026-09-24).** `./company-os` and `scripts/company-os-desktop.sh` are untracked, but HEAD is consistent: `HEAD:scripts/company-os` has no `desktop` verb. The verb, both files, and `scripts/company-os-launcher.test.sh` form one uncommitted change set in the shared working tree (modified `scripts/company-os`, `scripts/company-os-agentchat.sh`; files dated 2026-09-22). Its own test passes (`bash scripts/company-os-launcher.test.sh` → `Company OS public launcher: PASS`). A fresh clone therefore does not exec a missing file; the change set simply has not been committed.
- **Parallel entry points.** `scripts/company-os-harness.sh:80` (eval) starts up.sh itself, and `scripts/bootstrap.sh` provisions Postgres (`:55`, via `company_os_postgres.sh`) and builds hsm_console (`:96`) independently of up.sh.
- **Postgres logic is duplicated.** up.sh names `company_os_postgres.sh` only in help/echo text (`:73`, `:1617`) and starts Postgres inline (`:635-652`).

**D5. HSM config JSON that nobody loads: confirmed.**
- `config/hsm_harness.default.json` **does not exist**. `src/bin/hsm_meta_harness.rs:22` (`DEFAULT_PROMOTE_TO`) promotes into it, and `:381` reads `HSM_META_HARNESS_CONFIG`. `grep -rln hsm_harness` over `src crates services scripts web config` returns only that binary and `config/hsm_harness.example.json`.
- `config/company_os_harness/active-policy.example.json` is the same pattern (N4).

**D6. Other open-path surprises.**
- **Hidden H3.** `src/tools/company_os_tools.rs:292` spawns `scripts/company-os-persona-sidecar-dependencies.mjs` from a tool registered unconditionally (`src/tools/mod.rs:1471`). A `scripts/` file is live tool code.
- **Open-path script with no extension.** `scripts/provider-broker-implementation` is executed by `crates/company-os-provider-broker-cli/src/main.rs:3` (`IMPLEMENTATION_RELATIVE_PATH`).
- **N2 directory on the default path.** up.sh sources `scripts/meta-harness/ensure_venv.sh` unconditionally (`:377`).
- **Mock in the shipped binary: deliberate (corrected 2026-09-24).** Zeron's `crates/harness/src/mock.rs` compiles into the product on purpose. `crates/engine/src/registry.rs:324-335` registers it in the production registry ("hidden from production pickers"), and `crates/ui/src/pickers.rs:3470-3477` offers it only when `COMPANY_OS_DESKTOP_HARNESS` or `ZERON_HARNESS` is `mock`. It stays N5; no change is needed.
- **N2 → prod bridges.** `company_os_promote_runtime_policy.py:160`, `company_os_promote_delta.py:52`, `company_os_promote_trace_router.py:52,95,106`, and `company_os_task_overlay.py:49` change the governed prompt layers and routing that prod sees. They are manual and bearer-gated, and they are the only writers from the meta-harness into prod.
- **Unwired session-kernel.** `src/company_os/session_kernel.rs` is declared (`mod.rs:88`) with zero callers, and `crates/hsm-agent-runtime/src/session_kernel/*` is not reached by `run_admitted_agent_chat_inner`.

## E. Actions

### P0: open-path files not classified H11/H1, and open-path integrity

24 non-test files on the default path are classified outside H11/H1. Of these, 16 H3, 2 H8, 4 H10 are correct: the launch chain starts ledger writers (`company-os-beads-outbox-worker.mjs` → `br-governed.mjs`), the drift gate (`beads-verification-gates.mjs`), a tool-spawned script (`company-os-persona-sidecar-dependencies.mjs`), and the Zeron ACP/auth harness crate. The 2 N-class files the Zeron binary compiles in are deliberate (see D6), so there is no P0 class mismatch left:

| path | class | caller proof |
|---|---|---|
| `external/company-os-desktop/crates/harness/src/compatible.rs` | N5 | file did not exist at the upstream merge-base (fork-original), but own docstring: "These adapters are deliberately outside the Company OS ACP boundary. They never receive |
| `external/company-os-desktop/crates/harness/src/mock.rs` | N5 | `pub mod mock;` in lib.rs is NOT cfg(test)-gated, so it compiles into the shipped binary; behavior is selected entirely at runtime via ZERON_MOCK_QUESTION/DELAY_MS/REPEAT |

P0 fixes and their status (2026-09-24):
1. **Track the entrypoints: premise corrected, no code change.** HEAD is consistent (see D4). What remains is an uncommitted launcher change set (`company-os`, `scripts/company-os`, `scripts/company-os-agentchat.sh`, `scripts/company-os-desktop.sh`, `scripts/company-os-launcher.test.sh`) whose own test passes. Committing it is the owner's decision.
2. **Gate `mock.rs`: not needed.** It ships deliberately and the rationale is recorded (see D6).
3. **False Claude/Ax status: FIXED.** `runtime_console.rs` now reports `claude_ax` as `retired`, with the same refusal text as the 410 (new shared const `execution_controller::LEGACY_HARNESS_REFUSAL`), and a unit test pins it. `up.sh` no longer forces or requires the sidecar in claude mode; an explicit `HSM_CLAUDE_HARNESS=1` still starts it. `RuntimeConsolePanel.tsx` colors `retired` like `off`. `claude-harness-parity-audit.sh` and `docs/company-os/extracted-company-harness.md` were updated to match. The Rust part is uncompiled (5 GiB free disk), so CI must run `cargo test --lib runtime_console`.
4. **Eval evidence location: LABELED.** The Quality page and the `/api/eval-run` stream now say that scores are stored outside Company OS and are not governed quality verdicts. `web/company-console/scripts/trust-verdict-surface-contract.test.mjs` gained a test that failed before the change and passes after. Routing scores into `company_eval_runs` remains open as a follow-up.

### P1: move N* out of harness locations

27 rows. `src/harness` has no `company-os/harness/` equivalent, so these are the modules and services that sit among prod harness code:

| path | class | destination / action |
|---|---|---|
| `src/harness/cc_orchestrator.rs` | N7 | P1: move to module owned by src/bin/hsm_cc_orchestrate.rs. Multi-agent orchestrator backing a standalone dev binary, not the AgentChat HTTP path. |
| `src/harness/context_tier.rs` | N7 | P1: move to src/personal/ (personal_agent only). Tiered context budgets used only by the separate personal_agent binary. |
| `src/harness/coordinator.rs` | N7 | P1: move to with cc_orchestrator (hsm_cc_orchestrate). Delegation-tracing helper used only by the non-prod cc_orchestrator dev tool. |
| `src/harness/events.rs` | N3 | P1: move to src/eval/harness_runtime/. Trace envelope for the HSM-II-only HarnessRuntime (src/eval, hsm_cc_orchestrate), not Company OS. |
| `src/harness/migrations.rs` | N7 | P1: move to module owned by src/bin/hsm_a2a_adapter.rs. Runtime-artifact migration runner used only by the separate hsm_a2a_adapter binary. |
| `src/harness/resume.rs` | N7 | P1: move to dev-binary module (name collides with crates/hsm-agent-runtime/src/resume.rs). Cross-runtime resume-token map used only by separate dev binaries (distinct fro |
| `src/harness/runtime.rs` | N3 | P1: move to src/eval/harness_runtime/ (HSM-II HarnessRuntime). HSM-II-only turn-lifecycle JSONL logger; a different type from prod hsm_agent_runtime::RuntimeSession -- ne |
| `src/harness/runtime_baseline.rs` | N7 | P1: move to src/bench/ (promotion-gate benchmark). Tokio-executor benchmark harness for a promotion-gate comparison binary, not the AgentChat path. |
| `src/harness/runtime_candidate.rs` | N7 | P1: move to src/bench/ (feature-gated candidate runtime). Evidence runner for a removable candidate runtime; feature-gated, not in the default build. |
| `src/harness/scheduler.rs` | N7 | P1: move to module owned by src/bin/hsm_a2a_adapter.rs. Lease-dedup scheduler used only by the separate hsm_a2a_adapter binary. |
| `src/harness/session_persist.rs` | N7 | P1: move to src/api/ (appliance binaries). JSONL session-event persistence used only by the non-Company-OS appliance API binaries. |
| `src/harness/store.rs` | N3 | P1: move to src/eval/harness_runtime/. JSONL event-log backing for the HSM-II-only HarnessRuntime, not Company OS. |
| `src/harness/types.rs` | N3 | P1: move to src/eval/harness_runtime/. Core types for the non-prod HarnessRuntime; unused outside its own tests. |
| `services/claude-harness/README.md` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/package.json` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/ax_runner.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/chat_completions.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/company_runner.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/execution_events.test.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/execution_events.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/index.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/runner.test.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/runner.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/server.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/session_bridge.test.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/session_bridge.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |
| `services/claude-harness/src/types.ts` | N9 | Legacy runner isolated from Company task settlement (README.md:3-6 agrees). Take out of the launch chain or label eval tooling. |

Also recommended (renames, since these are not file moves):
- `scripts/company-os-harness.sh` → e.g. `scripts/company-os-eval-harness.sh`. This needs `.github/workflows/company-os.yml:362` updated too.
- `services/agent-chat-harness` vs `web/company-console/app/lib/agent-chat-harness.ts`: rename one of the two.

### P2: delete N9

30 files have zero non-test callers anywhere. All 27 Rust files (25 `src/harness` modules, `hsm-agent-tools/src/mcp_host.rs`, `hsm-agent-transport/src/model.rs`) were verified twice: by the classifier's grep, and by an independent public-symbol grep, whose remaining hits were only common method names or unrelated same-named types (e.g. the `"Presentation…"` string in `executor_bridge.rs:1473`). The 3 scripts rest on classifier evidence alone.

Before deleting:
- Remove each module's `mod`/`pub use` line in `src/harness/mod.rs` (e.g. `pub use deeplink::…` at `:116`).
- Run `cargo check` in CI; it was not run here.
- `crates/hsm-agent-transport/src/model.rs` is a documented (unused) provider seam; confirm with its owner.
- **Not** in P2 on purpose: `session_kernel/*` (active WIP), `sql_parser.rs` (explicitly `#[deprecated]`), and `transport/replay.rs` (used by hsm-agent-cli).

| path | proof |
|---|---|
| `scripts/company-os-meta-harness-ideal.sh` | comment line 2: "Deprecated name — use scripts/company-os-harness.sh (same canonical profile)" |
| `scripts/company-os-ollama-eval-up.sh` | header: 'Deprecated alias — use scripts/company-os-harness.sh'; not called by up.sh/dispatcher |
| `scripts/portable_base64.sh` | grep -rl across scripts/src/crates/services/.github found zero callers anywhere besides itself |
| `crates/hsm-agent-tools/src/mcp_host.rs` | zero callers anywhere including crate's own tests (grep LazyMcpHost/McpHostState) |
| `crates/hsm-agent-transport/src/model.rs` | zero callers anywhere (grep hsm_agent_transport::Model) |
| `src/harness/calendar.rs` | zero callers anywhere (grep GoogleCalendarConnector) |
| `src/harness/communication_drafting.rs` | zero callers anywhere |
| `src/harness/correction_detection.rs` | zero callers anywhere |
| `src/harness/data_comparison.rs` | zero callers anywhere (grep DataComparison) |
| `src/harness/deeplink.rs` | zero callers anywhere (grep parse_hsm_deeplink) |
| `src/harness/document_creation.rs` | zero callers anywhere |
| `src/harness/easy_connectors.rs` | zero callers anywhere |
| `src/harness/email_management.rs` | zero callers anywhere |
| `src/harness/eval_grader.rs` | zero callers anywhere (the one `fn grade(` hit elsewhere, pilot_metrics.rs, is an unrelated local fn) |
| `src/harness/evidence_accumulation.rs` | zero callers anywhere |
| `src/harness/experiment_gate.rs` | zero callers anywhere |
| `src/harness/external_integrations.rs` | zero callers anywhere |
| `src/harness/fluidvoice.rs` | zero callers anywhere (only an outgoing reference to the also-dead unified_memory.rs) |
| `src/harness/learning_extraction.rs` | zero callers anywhere |
| `src/harness/memory_scoping.rs` | zero callers anywhere (grep ScopedMemoryStore) |
| `src/harness/notebook_report.rs` | zero callers anywhere |
| `src/harness/proactive_clarification.rs` | zero callers anywhere |
| `src/harness/query_patterns.rs` | zero callers anywhere |
| `src/harness/result_verifier.rs` | only src/harness/data_comparison.rs and self_correction.rs, both themselves dead |
| `src/harness/self_correction.rs` | zero callers anywhere (uses the also-dead result_verifier internally) |
| `src/harness/step_counter.rs` | zero callers anywhere |
| `src/harness/table_lineage.rs` | zero callers anywhere |
| `src/harness/table_understanding.rs` | zero callers anywhere |
| `src/harness/task_state_prompt.rs` | zero callers anywhere (grep render_task_state_for_prompt) |
| `src/harness/unified_memory.rs` | only src/harness/fluidvoice.rs, itself dead |

## Class totals

| class | files | | class | files |
|---|---|---|---|---|
| H1 Loop | 26 | | N1 HSM-II inner eval | 82 |
| H2 Prompt | 14 | | N2 HSM-II meta-harness | 47 |
| H3 Tools | 46 | | N3 HSM-II outer loop | 20 |
| H4 Exec/REPL | 18 | | N4 Promoted-config island | 3 |
| H5 IL/Plan | 2 | | N5 Product UI | 6 |
| H6 Session/state | 3 | | N6 Company wiki | 107 |
| H7 Cache/context | 17 | | N7 Infra glue | 270 |
| H8 Memory-SoR | 11 | | N8 Vendor SDK untouched | 33 |
| H9 Subagents | 12 | | N9 Dead/duplicate | 61 |
| H10 Guard/approve | 32 | | N10 Research memory | 15 |
| H11 Open-path | 40 | |  |  |
| H12 Trace/eval-prod | 9 | |  |  |
