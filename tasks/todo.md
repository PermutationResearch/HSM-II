# Task Plan Board

Use this file for every non-trivial task before implementation starts.

## Active Task - Company Intelligence Data Layer V1

### Preflight

Goal: add a first-class Company Intelligence Data Layer v1 with canonical business entities, sync metadata, business definitions, data quality, analytics summaries, forecast/anomaly/optimization proof surfaces, and workspace/API wiring that Scenario Lab can use.
Risk 1: creating an isolated demo surface instead of live Company OS infrastructure -> wire API/UI and scenario proof to the same canonical data/analytics summary contract.
Risk 2: overclaiming real CRM/ERP/finance sync before connectors exist -> model sync jobs, connector kinds, status, and sampled payloads honestly, with no claim of external vendor sync unless configured.
Risk 3: adding broad migrations that break existing Postgres state -> use additive tables/indexes and keep defaults nullable or safe.
Abort if: the existing Company OS API/schema patterns conflict with this model enough that a safe additive migration is not possible in one slice.

### Verification Evidence

- Implemented additive Company Intelligence Data Layer v1 migration `20260706124500__company_business_data_layer.sql`.
- Added native Company OS API module `business_data.rs` for source lanes, sync receipts, canonical entity ingestion, business definitions, quality checks, analytics-store configs, analytics signals, and entity listing.
- Registered `/api/company/companies/:company_id/intelligence/business-data...` routes in the Company OS router.
- Wired Scenario Lab proof to include `canonical_business_data_summary` from the new data layer, or an explicit unavailable receipt if the snapshot cannot be loaded.
- Added `/workspace/business-data` with canonical entity counts, live sync lanes, data quality, business definitions, analytics lane controls, and sync receipts.
- Added workspace sidebar/breadcrumb entry for Business Data.
- Verification passed: `node --test web/company-console/scripts/workspace-page-pattern-contract.test.mjs` -> 5/5 pass.
- Verification passed: `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false`.
- Verification passed: `bash scripts/cargo-reliable.sh check --lib`.
- Verification passed: `git diff --check` for the touched Company Intelligence / Scenario Tool routing files.
- Verification passed: `bash scripts/agent-red-squigglies.sh` -> `agent red-squigglies: PASS`.
- Boundary: no live external CRM/ERP/finance/order/inventory/support connector smoke was run; this slice provides the canonical landing zone and sync API those connectors/adapters can write to.

## Active Task - Scenario Lab Tool-Call Routing

### Preflight

Goal: register Scenario Lab as a first-class `company_scenario_run` Company OS tool with schema/description metadata and route AgentChat scenario requests through tool retrieval, policy/reputation receipt metadata, and the existing Scenario Lab API while keeping keyword matching only as a deterministic fast lane.
Risk 1: replacing the working deterministic command lane with an unproven classifier -> keep the existing keyword/slash path and add the schema tool route as the product-grade path.
Risk 2: creating a fake tool schema that is not executable -> wire the tool manifest, AgentChat routing, Scenario Lab API call, and receipts together with contract tests.
Risk 3: overclaiming model-native function calling without a live provider smoke -> implement provider-agnostic tool-call planning metadata and report whether live OpenRouter/OpenAI execution was run.
Abort if: the current AgentChat route is too divergent to add tool-call routing without risking existing chat behavior.

### Verification Evidence

- Added Rust `CompanyScenarioRunTool` as `company_scenario_run` with JSON schema, description, bounded prompt validation, Scenario Lab API execution, proof receipt metadata, and policy/reputation gate metadata.
- Registered `company_scenario_run` in the default tool registry and `company_tools_batch`.
- Classified `company_scenario_run` as a database mutation in `ToolRegistry` so central policy/checkpoint/reputation wiring can treat it as mutating work.
- Added AgentChat `COMPANY_SCENARIO_RUN_TOOL_SCHEMA`, schema retrieval/scoring, `planScenarioToolCall`, and `executeScenarioToolCall`.
- Updated AgentChat reply routing so normal scenario/forecast/what-if intent routes through `company_scenario_run` with confidence, retrieved tool, policy, reputation, and proof receipts.
- Kept explicit `/simulate`, `/forecast`, `/scenario`, and leading command syntax as the deterministic command lane, now labeled `deterministic_command_lane`.
- Verification passed: `node --test web/company-console/scripts/workspace-page-pattern-contract.test.mjs` -> 5/5 pass.
- Verification passed: `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false`.
- Verification passed: `bash scripts/cargo-reliable.sh check --lib`.
- Verification passed: `git diff --check` for the touched Company Intelligence / Scenario Tool routing files.
- Verification passed: `bash scripts/agent-red-squigglies.sh` -> `agent red-squigglies: PASS`.
- Boundary: provider-native OpenAI/OpenRouter `tool_choice` live execution was not run in this session; the implemented planner is provider-agnostic schema routing with receipts and can be swapped for native tool calls later.

## Active Task - Market Readiness Commit Cut

### Preflight

Goal: cut the dirty Company OS worktree into thematic commits with a passing official market-readiness gate and a clean final `git status --short`.
Risk 1: mixing unrelated changes into one commit -> if this happens: stage by explicit path groups and inspect each cached diff before committing.
Risk 2: committing generated run artifacts or secrets -> if this happens: keep generated readiness reports out of git and inspect staged file lists before each commit.
Risk 3: the readiness gate depends on live local services -> if this happens: run the gate, report the exact failing service/log, and do not claim market readiness until it passes.
Abort if: a staged group contains destructive, secret-bearing, or unrelated user work that cannot be classified safely.

### Verification Evidence

- Pending.

## Active Task - Integrations.sh-Style Integration Discovery

### Preflight

Goal: adapt integrations.sh-style integration discovery into Company OS as a callable, bounded discovery contract that returns surfaces, credentials, tool blueprints, install plan, policy, and receipts for external services.
Risk 1: copying a public directory instead of making it Company OS-native -> if this happens: keep the output mapped to Company OS connectors, OpenAPI ingestion, external adapters, policy, reputation, receipts, and Beads/task actions.
Risk 2: overbuilding network crawling in the first slice -> if this happens: ship a deterministic seeded catalog plus request normalization first, then leave live crawling/import to a later governed worker path.
Risk 3: dirty worktree makes unrelated changes easy to disturb -> if this happens: touch only the integration-discovery lib/API/docs/contracts and report focused verification.
Abort if: implementing live credential connection or destructive connector mutation is required.

### Verification Evidence

- Implemented integrations.sh-style discovery as deterministic Company OS integration intelligence.
- Added `web/company-console/app/lib/integration-discovery.ts` with seeded provider catalog, surface detection, credential hints, tool blueprints, policy, install plan, and receipts.
- Added `/api/integrations-discovery` with bounded GET/POST parsing, malformed JSON handling, and no live crawling or connector mutation.
- Added AgentChat-callable Rust tool `company_integration_discover` and registered it in `ToolRegistry` plus `company_tools_batch`.
- Marked `company_integration_discover` as a network request in runtime tool-effect classification so policy/reputation can treat it correctly.
- Added `docs/company-os/INTEGRATIONS_DISCOVERY.md` documenting the API, tool, Company OS mapping, and next slices.
- Added focused contract coverage in `web/company-console/scripts/integration-discovery-contract.test.mjs` and wired coverage into `product-surface-contract.test.mjs`.
- Boundary: this first slice discovers and describes integrations; it does not create connector accounts, install tools, crawl public docs, or mutate credentials.
- Verification passed: `node --test web/company-console/scripts/integration-discovery-contract.test.mjs`.
- Verification passed: `node --test web/company-console/scripts/product-surface-contract.test.mjs` -> 31/31 pass.
- Verification passed: `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false`.
- Verification passed: behavior smoke with `node --experimental-strip-types` -> `integration discovery behavior smoke: PASS`; Node printed the expected experimental type-stripping/module-type warnings.
- Verification passed: `rustfmt --edition 2021 --check src/tools/company_os_tools.rs src/tools/mod.rs src/tools/registry.rs`.
- Verification passed: `bash scripts/cargo-reliable.sh check --lib`.
- Verification passed: focused `git diff --check` for touched integration-discovery files.
- Verification passed: `bash scripts/agent-red-squigglies.sh` -> `agent red-squigglies: PASS`.

## Active Task - Strands-Style Company OS Developer Kit

### Preflight

Goal: adapt Strands-style public developer ergonomics into Company OS with SDK-facing Agent, hook, A2A, graph/workflow, session, realtime voice, eval experiment, and tool catalog contracts that map to existing Company OS runtime primitives.
Risk 1: copying Strands abstractions without Company OS semantics -> if this happens: keep every new surface wired to Company OS concepts such as company_id, tasks, Beads, policy, receipts, memory, and AgentChat.
Risk 2: overbuilding a fake runtime in one slice -> if this happens: implement public SDK contracts, examples, docs, and contract tests first, then leave live backend execution to existing Company OS APIs.
Risk 3: dirty worktree and nested SDK repo confusion -> if this happens: touch only the public SDK/docs/contracts needed for this slice and report verification against those files.
Abort if: adapting the SDK requires changing hosted API authentication or destructive database/runtime behavior.

### Verification Evidence

- Implemented the Strands-style public developer-kit contract in `company-os-sdk` for TypeScript and Python.
- Company OS Agent Hook Bus now exposes the core order: `before_invocation`, `before_model_call`, `after_model_call`, `before_tool_call`, `after_tool_call`, `before_agent_route`, `after_agent_route`, `before_bead_transition`, `after_bead_transition`.
- Hook decisions now support observing, blocking/cancelling, bounded retry requests, `params`/`rewriteParams`, approval escalation, metadata, and receipts.
- A2A compatibility now includes Company OS agent cards, remote A2A-as-tool manifests, and A2A-to-external-adapter manifests that route through policy, reputation, and ledger.
- `CompanyOSGraphBuilder` now compiles graph/workflow nodes into Beads/task creation and fires route plus bead-transition hooks around task creation.
- `EvalExperimentGenerator` now supports both prompt-based evals and company-signal eval generation from tools, roles, policies, past failures/corrections, and Beads history.
- `RealtimeVoiceAgent` now describes FluidVoice/local and provider-native realtime lanes with live transcript, interruptions, tool calls, approval pauses, and receipts.
- Tool/Skill Store manifests now expose capability cards, permissions, reputation score, install count, health check, and attach-to-agent metadata.
- Docs/examples updated: `company-os-sdk/docs/developer-kit.md`, `company-os-sdk/README.md`, `docs/company-os/STRANDS_STYLE_DEVELOPER_KIT.md`, and TS/Python developer-kit examples.
- Boundary: this completes the SDK/dev-kit contract layer and focused behavior smokes. Full hosted/server-wide hook execution through every live Rust/Workspace runtime path remains a separate wiring slice unless verified in a later live-runtime pass.
- Verification passed: `npm --prefix company-os-sdk/typescript run typecheck`.
- Verification passed: `npm --prefix company-os-sdk/typescript run build`.
- Verification passed: `PYTHONPYCACHEPREFIX=/tmp/hsm-pycache python3 -m py_compile company-os-sdk/python/company_os_sdk/kit.py company-os-sdk/python/company_os_sdk/__init__.py company-os-sdk/scripts/developer_kit_contract.py`.
- Verification passed: `python3 company-os-sdk/scripts/check_contract.py` -> `contract ok: 44 important operations covered`.
- Verification passed: `python3 company-os-sdk/scripts/developer_kit_contract.py` -> `developer kit contract: PASS`.
- Verification passed: TypeScript in-memory developer-kit smoke -> `typescript developer kit smoke: PASS`.
- Verification passed: Python in-memory developer-kit smoke -> `python developer kit smoke: PASS`.
- Verification passed: `git -C company-os-sdk diff --check`.
- Verification passed: `git diff --check -- docs/company-os/STRANDS_STYLE_DEVELOPER_KIT.md tasks/todo.md company-os-sdk`.
- Verification passed: `bash scripts/agent-red-squigglies.sh` -> `agent red-squigglies: PASS`.

## Active Task - One Command AgentChat Launcher

### Preflight

Goal: make Company OS AgentChat directly usable with one simple command that starts/reuses the local stack, opens the Workspace, and gives clear status without manual port/Postgres/debug ceremony.
Risk 1: hiding real startup failures behind a "magic" script -> if this happens: print the failing health check and point to the stack log.
Risk 2: killing unrelated user processes on shared ports -> if this happens: only stop processes whose cwd/command points at this repo or require `HSM_AGENTCHAT_FORCE_RESTART=1`.
Risk 3: duplicating the canonical stack launcher -> if this happens: keep `company-os-up.sh` as the source of truth and make the new command a humane wrapper.
Abort if: the existing launcher contract has moved enough that wrapping it would require a larger product decision.

### Verification Evidence

- Added `scripts/company-os-agentchat.sh` as the friendly launcher, with `scripts/company-os` and `scripts/agentchat` delegating to it.
- Launcher behavior: start/reuse Company OS, wait for `/api/company/health` and `/api/agent-chat-runtime`, open `/workspace/start`, support `--status`, `--stop`, `--no-open`, `--force-restart`, and `--smoke`.
- Launcher safety: stale listeners are stopped only when their cwd/command belongs to this repo; broad `lsof | xargs kill` behavior is guarded against.
- Launcher convenience: local `HSM_COMPANY_OS_DATABASE_URL` values now still trigger a best-effort `brew services start postgresql@16`; remote DB URLs are left alone.
- Docs updated: `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md` and `docs/QUICKSTART.md` now point users to `bash scripts/company-os`.
- Contract updated: `scripts/company-os-infra-contracts.sh` now checks the friendly launcher entrypoints, health probes, workspace path, safe stop behavior, and existing infrastructure invariants.
- Verification passed: `bash -n scripts/company-os-agentchat.sh scripts/company-os scripts/agentchat scripts/company-os-up.sh scripts/company-os-new-operator-smoke.sh scripts/company-os-infra-contracts.sh`.
- Verification passed: `bash scripts/company-os-infra-contracts.sh` -> `Company OS infrastructure contracts: PASS`.
- Verification passed: `git diff --check -- scripts/company-os-agentchat.sh scripts/company-os scripts/agentchat scripts/company-os-up.sh scripts/company-os-new-operator-smoke.sh scripts/company-os-infra-contracts.sh docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md docs/QUICKSTART.md tasks/todo.md`.
- Verification passed: `bash scripts/company-os --help` prints the concise launcher help.
- Live launch: sandboxed launch could not reach local Postgres (`Operation not permitted` / no reachable DB), then the same `HSM_AGENTCHAT_WAIT_SECS=180 bash scripts/company-os --no-open` run outside the sandbox reached ready state at Workspace `http://127.0.0.1:3050/workspace/start`.
- Live status: outside the sandbox, `bash scripts/company-os --status` returned `Company OS AgentChat is healthy: http://127.0.0.1:3050/workspace/start`.
- Browser first-run smoke: opened `http://127.0.0.1:3050/workspace/start` in the in-app browser, verified all required first-run anchors, clicked `Use workspace`, selected the Ollama local lane, clicked `Run sample task`, verified proof/trust output without visible app errors or leaked lab runtime names, and opened the generated task at `/workspace/issues?focus=90353ba3-5767-40ff-90ab-924524af6fc6`.
- Browser smoke evidence updated: `runs/browser-harness/company-os-first-run-smoke.json`.
- Cleanup: `bash scripts/company-os --stop` outside the sandbox returned `Company OS repo-owned listeners stopped`; ports `3050`, `3847`, `3848`, `3849`, and `3850` were clear afterward.
- Red-squigglies: after the fresh browser harness marker, `bash scripts/agent-red-squigglies.sh` returned `agent red-squigglies: PASS`.

## Active Task - AgentChat Epistemic Discipline Check

### Preflight

Goal: verify whether `AGENTS.md` and live AgentChat prompts carry the requested epistemic discipline, then compare the instruction shape against current agent-instruction research.
Risk 1: confusing Codex project instructions with AgentChat runtime prompts -> if this happens: separate what Codex reads from what AgentChat injects.
Risk 2: overclaiming research alignment -> if this happens: cite the concrete guidance and name any local gaps.
Risk 3: finding a gap in AgentChat prompt wiring -> if this happens: report it plainly and patch only if it is a small safe instruction-surface fix.
Abort if: AgentChat prompt policy has moved enough that changing it would require a product decision.

### Verification Evidence

- `AGENTS.md` already carries the requested epistemic discipline at the top of the canonical coding-agent instruction file.
- Before this slice, live AgentChat runtime prompts had a narrower evidence rule ("Never claim execution or code changes without tool/runtime evidence") but not the full failed-check / skipped-verification / ambiguity discipline.
- Added `AGENT_CHAT_EPISTEMIC_DISCIPLINE` plus `renderAgentChatEpistemicDiscipline()` to `web/company-console/app/lib/agent-chat-prompt-policy.mjs`.
- The AgentChat runtime prompt now injects the discipline for both operator-chat and automation/API audiences.
- Added product contract coverage in `web/company-console/scripts/product-surface-contract.test.mjs`.
- Verification: `node --check web/company-console/app/lib/agent-chat-prompt-policy.mjs` passed. `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 30/30. Render probe returned `true true true` for operator discipline, fake-green guard, and automation discipline. `git diff --check -- AGENTS.md web/company-console/app/lib/agent-chat-prompt-policy.mjs web/company-console/scripts/product-surface-contract.test.mjs tasks/todo.md` passed. `bash scripts/agent-red-squigglies.sh` passed.
- Broader verification after request: `npm --prefix web/company-console test` passed with 50 tests passing and 16 live tests skipped by config; the output still includes the known Node experimental type-stripping / module-type warnings.
- Live harness verification after request: first full harness attempt exposed local startup blockers, not prompt-policy failures: stale/hung console on `3050`, local Postgres service needing restart, `company-os-up.sh` failing on macOS Bash 3 empty-array expansion, and `company-os-new-operator-smoke.sh` probing the slow/hung console homepage instead of the runtime API.
- Fixed `scripts/company-os-up.sh` to avoid empty Bash array expansion under `set -u` and fixed `scripts/company-os-new-operator-smoke.sh` to probe `/api/agent-chat-runtime` with a configurable initial wait.
- Verified live AgentChat path twice: direct `bash scripts/company-os-new-operator-smoke.sh` produced run `7d719878-89bd-4022-a789-cd58204a17ba` and passed; full `bash scripts/company-os-harness.sh smoke` produced run `332fd298-1e83-4180-b308-3280ff90a48d` and passed with `SUCCESS: new-operator Company OS proof passed.`
- Post-harness cleanup/checks: harness-owned stack exited and no listeners remained on `3050` or `3847`; `bash -n scripts/company-os-up.sh scripts/company-os-new-operator-smoke.sh` passed; `git diff --check -- AGENTS.md tasks/todo.md web/company-console/app/lib/agent-chat-prompt-policy.mjs web/company-console/scripts/product-surface-contract.test.mjs scripts/company-os-up.sh scripts/company-os-new-operator-smoke.sh` passed; `bash scripts/agent-red-squigglies.sh` passed.

## Active Task - AgentChat Observability Introspection Loop

### Preflight

Goal: make Company OS AgentChat's live path expose agent observability as a real inspect-and-improve loop for past runs, redundant tool calls, errors, prompt deltas, and skill proposals.
Risk 1: observability exists only as docs/artifacts -> if this happens: wire it into the AgentChat/runtime API/UI path with a focused contract test.
Risk 2: agents start auto-mutating prompts or skills unsafely -> if this happens: keep outputs as proposals gated by review/promotion evidence.
Risk 3: repo has dirty unrelated work -> if this happens: touch only AgentChat observability files and task-trail notes.
Abort if: the current AgentChat runtime has moved enough that adding this safely requires a product decision.

### Verification Evidence

- Added `AgentChatObservabilityInsight` and `analyzeAgentChatPastRuns` to the live continual stack.
- The finalizer now reads recent AgentChat JSONL, detects `redundant_tool_calls`, `tool_error_loop`, `missing_context`, and `weak_finalization`, and emits review-gated `prompt_delta` / `skill_proposal` proposals.
- Streamed AgentChat turns now surface an `agent_observability` NDJSON event and include observability receipts in the `continual_stack` phase.
- Runtime snapshot and `AgentChatRuntimeBadge` expose observability as review-gated past-run introspection for prompt/skill proposals.
- Fil One turn artifacts now persist the observability receipt when object storage is enabled.
- Verification: first ran `node --test web/company-console/scripts/product-surface-contract.test.mjs` and saw the new AgentChat observability contract fail on the missing `AgentChatObservabilityInsight`; after implementation the same test passed 29/29. `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed. `node --test web/company-console/scripts/agent-chat-stream-shaping.test.mjs` passed 11/11. `npm --prefix web/company-console test` passed with existing experimental/module-type warnings and 16 live tests skipped by configuration. `git diff --check` passed for touched files; trailing-whitespace scan returned no matches; `bash scripts/agent-red-squigglies.sh` passed.

## Active Task - Agent Observability Doctrine

### Preflight

Goal: add the agent observability/self-improvement doctrine to `AGENTS.md` so past-run introspection drives better prompts, skills, and policies.
Risk 1: making agents over-autonomous with prompt/skill changes -> if this happens: require evidence, tests, and review gates before durable promotion.
Risk 2: duplicating existing runbook content -> if this happens: keep the root instruction short and link to deeper docs.
Risk 3: vague self-improvement wording -> if this happens: name concrete artifacts such as traces, tool calls, task trail, run logs, prompt deltas, and skills.
Abort if: repo docs already define a conflicting promotion path for prompts/skills.

### Verification Evidence

- Added `Agent Observability And Improvement` to `AGENTS.md`.
- The section tells agents to inspect past runs, task trail, run artifacts, traces, tool calls, approvals, failures, corrections, and spend.
- It requires concrete improvements such as prompt deltas, skill edits, routing/context policy changes, tests, or verification checklists.
- It gates durable prompt/skill promotion behind trace-backed diagnosis, focused diff, smoke/regression check, and task-trail note.
- Verification: `AGENTS.md` remains compact at 9,778 bytes / 1,271 words / 232 lines; section-anchor scan found the new observability doctrine; `git diff --check -- AGENTS.md tasks/todo.md CLAUDE.md` passed; trailing-whitespace scan returned no matches; `bash scripts/agent-red-squigglies.sh` passed.

## Active Task - AGENTS.md Codex And 2026 Guidance Review

### Preflight

Goal: verify `AGENTS.md` against current Codex guidance and 2026 agent-instruction research, then patch only actionable gaps.
Risk 1: confusing "research-backed" with speculative claims -> if this happens: separate verified guidance from judgment calls.
Risk 2: overloading `AGENTS.md` with theory -> if this happens: keep only commands and rules agents will actually use.
Risk 3: stale Codex guidance -> if this happens: check official OpenAI Codex docs before changing the file.
Abort if: official guidance conflicts with repo-specific instructions in a way that needs a product decision.

### Verification Evidence

- Reviewed official Codex/AGENTS.md guidance and the 2026 "Configuration Smells in AI Coding Agent Instructions" paper against the current file.
- Added explicit Codex scope, repository map, and common setup/build/test/smoke commands to `AGENTS.md`.
- Kept `AGENTS.md` compact enough for prompt loading: 8,660 bytes / 1,140 words / 214 lines after the patch.
- Verification: command entries match existing scripts and `web/company-console` package scripts; `git diff --check -- AGENTS.md CLAUDE.md tasks/todo.md` passed; trailing-whitespace scan returned no matches; required section anchors are present; `bash scripts/agent-red-squigglies.sh` passed.

## Active Task - Agent Instruction Single Source Cleanup

### Preflight

Goal: make `AGENTS.md` the single canonical project instruction file for agent behavior and verification discipline.
Risk 1: stale references to removed instruction files could confuse future agents -> if this happens: replace them in active docs and task trail.
Risk 2: collapsing duplicate guidance could weaken the reporting discipline -> if this happens: keep the discipline inline in `AGENTS.md` with explicit must/must-not rules.
Risk 3: deleting a previously untracked file may not appear in git diff -> if this happens: verify deletion with a filesystem check.
Abort if: another generated canonical instruction source would overwrite these manual edits.

### Verification Evidence

- Collapsed the epistemic/reporting discipline directly into `AGENTS.md`.
- Updated `CLAUDE.md` so Claude agents also treat `AGENTS.md` as the canonical project instruction file.
- Removed the duplicate separate Codex instruction file and cleaned stale active task-trail references to it.
- Verification: stale-reference scans over the instruction files and repo returned no matches; filesystem deletion check passed; `git diff --check -- AGENTS.md CLAUDE.md tasks/todo.md` passed; trailing-whitespace scan returned no matches; `bash scripts/agent-red-squigglies.sh` passed.

## Active Task - FluidVoice AgentChat Runtime Check

### Preflight

Goal: verify AgentChat/Company OS user paths and make FluidVoice voice input usable from the live AgentChat composer.
Risk 1: voice code already exists but is only partially wired -> if this happens: wire the smallest missing UI/API/runtime bridge and avoid duplicating the voice stack.
Risk 2: browser mic constraints differ from local FluidVoice daemon behavior -> if this happens: expose graceful states and fallback to typed input.
Risk 3: full live Company OS verification may depend on local secrets/providers -> if this happens: run the available local checks and separate verified from not verified.
Abort if: AgentChat or voice routing has moved enough that safe wiring requires a product decision.

### Verification Evidence

- Renamed the AgentChat composer mic affordance to FluidVoice and documented the in-console voice path.
- Fixed the console `Permissions-Policy` header from `microphone=()` to `microphone=(self)` so browser mic capture is allowed on the console origin.
- Added product contract coverage for AgentChat composer -> `useOperatorDictation` -> `/api/operator-dictation` -> cleanup/STT fallback -> `/workspace/voice`.
- Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 28/28; `bash scripts/agent-chat-endpoint-check.sh` passed; live headers show `Permissions-Policy: camera=(), microphone=(self), geolocation=()`; live dictation JSON returned 200; `bash scripts/agent-red-squigglies.sh` passed.

## Active Task - Local pgvector SDK Fix

### Preflight

Goal: fix the pgvector/Homebrew Postgres build failure caused by an invalid macOS SDK sysroot and verify the repo helper catches it.
Risk 1: the compile log belongs to external pgvector source rather than this repo -> if this happens: patch the repo's local Postgres helper to produce the correct build invocation instead of editing external source.
Risk 2: Homebrew/Postgres paths differ across machines -> if this happens: detect common Homebrew prefixes and fall back to PATH/PG_CONFIG.
Risk 3: installing pgvector may require writing outside the workspace -> if this happens: provide the deterministic command and avoid running privileged install without approval.
Abort if: no local Postgres/pg_config path can be found and the failing SDK cannot be reproduced.

### Plan

- [x] Detect invalid PGXS `PG_SYSROOT`/`pg_config --ldflags` output.
- [x] Patch the local Postgres helper to build pgvector with a valid SDK path.
- [x] Add a regression contract and run focused verification.

### Verification Evidence

- Reproduced the local `pg_config --ldflags` problem: Homebrew Postgres reports missing `/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk`.
- Patched `scripts/company_os_postgres_local.sh` to detect missing pgvector, find a valid macOS SDK, warn on invalid `pg_config` sysroots, and build pgvector with `PG_SYSROOT`.
- Added `HSM_PGVECTOR_SOURCE_DIR=/path/to/pgvector` for optional one-command local source install; otherwise the helper prints the exact `make PG_CONFIG=... PG_SYSROOT=...` commands.
- Verification: `bash -n scripts/company_os_postgres_local.sh` passed; `bash -n scripts/company-os-infra-contracts.sh` passed; `bash scripts/company-os-infra-contracts.sh` passed; `git diff --check -- scripts/company_os_postgres_local.sh scripts/company-os-infra-contracts.sh tasks/todo.md` passed; `bash scripts/agent-red-squigglies.sh` passed.
- Live local bootstrap stopped before DB setup because Homebrew Postgres is not running on port 5432 in this shell.

## Active Task - Paperclip Parity Remaining Gaps

### Preflight
Goal: Implement the remaining Company OS Paperclip-parity gaps as real runtime/product surfaces, with tests and honest docs.
Risk 1: Scope is too broad for one coherent patch -> split into subsystem commits while keeping each slice verified.
Risk 2: Existing schema already models part of the feature -> reuse/extend current tables and APIs instead of duplicating concepts.
Risk 3: External daemon/provider behavior cannot run locally -> implement the Company OS contract, enforcement hooks, persistence, and tests, then name the daemon/provider handoff.
Abort if: A required destructive migration would rewrite or drop existing user data without a backward-compatible path.

### Plan
- [x] Productize external adapter install/register/migrate/verify workflow.
- [x] Guarantee runner authoring bundle: instructions, skills, and local writeback auth in wake payload metadata.
- [x] Make role instructions canonical with role-owned SKILL.md-style contract validation.
- [x] Promote routines to first-class definitions/runs/env/history/coalescing.
- [x] Enforce per-agent monthly budgets with 80 percent warning and 100 percent hard pause.
- [x] Unify receipts into one operator-readable task/routine/handoff/tool/spend/output timeline.
- [x] Add in-app skills store install/manage/install-count company catalog contract.
- [x] Add self-hostable sandbox provider plugin contract and diagnostics.
- [x] Add explicit tenant isolation/JWT audit surface.
- [x] Productize stranded-work recovery beyond the explicit bridged reconcile endpoint.

### Verification Evidence
- Added additive migration `20260701120000__paperclip_parity_runtime.sql` for adapter installs, routines/routine runs, skill installs, sandbox providers, and tenant JWT key metadata.
- Added `paperclip_parity.rs` with install/migrate/verify, routines, receipt timeline, skills store, sandbox provider, tenant isolation audit, and agent budget APIs.
- Wired per-agent roster budget enforcement into `enforce_runtime_budget_stop`, which task checkout already uses, and into `execute-worker`.
- External worker wakes now include `hsm.company_os.external_runner.instructions.v1`, role instruction contract, desired skills, and local writeback-auth requirements.
- `/workspace/marketplace` now includes a company-scoped Skills Store panel with install counts and install action; workspace nav labels the surface as Skills.
- Verification: `node --test scripts/company-os-paperclip-parity-contract.test.mjs` passed 2/2; `node --test scripts/company-os-external-adapter-contract.test.mjs` passed 5/5; `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 26/26; `cargo check --lib --message-format short` passed with the existing six harness warnings; `git diff --check` passed.
- Limitation: full `tsc` still fails in this environment on pre-existing Next/Node type resolution errors (`next/server`, `process`, JSX intrinsic elements) unrelated to this marketplace patch.

## Active Task - Worker Evidence Display Cleanup

### Preflight

Goal: Explain and clean up the confusing run output so verified worker evidence is shown as an operator-readable summary instead of duplicated raw JSON plus stale low-level error tail.
Risk 1: The raw JSON is coming from persisted run data, not a renderer bug -> if this happens: add a display normalizer without mutating historical evidence.
Risk 2: The stale `rlm_repl` error belongs to older runs mixed into the focused issue view -> if this happens: scope the UI display to the selected run/task rather than hiding real failures.
Risk 3: The same summary is rendered in multiple components -> if this happens: patch the shared formatter instead of one card.
Abort if: The UI is faithfully showing an active failed run whose evidence would be lost by formatting changes.

### Plan

- [x] Trace where raw recovery JSON and stale provider error text are rendered.
- [x] Add an operator-facing formatter for recovered worker evidence artifacts.
- [x] Use recovered evidence hints in the issue list instead of red stale provider snippets.
- [x] Verify TypeScript, diff hygiene, and browser-visible output.

### Verification Evidence

- Root cause: `WorkspaceRightRail` rendered `repo_diagnosis` recovery JSON as plain text, while `/workspace/issues` used the first 120 chars of `task.run.log_tail`, surfacing old `rlm_repl` provider errors even after terminal recovery.
- Added recovery evidence formatting in `web/company-console/app/components/console/WorkspaceRightRail.tsx` so `repo_diagnosis` JSON becomes concise text such as `Worker evidence recovered`, completed tools, finding, and recovery status.
- Updated `web/company-console/app/workspace/issues/page.tsx` so successful recovery artifacts and `terminal DONE marker` rows show green recovery hints instead of red provider-error snippets.
- Verification: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `git diff --check` passed.
- Browser verification on `/workspace/issues?focus=6ee84318-8e6d-4e1a-9bef-1e14e61bd0e8`: raw recovery JSON absent, stale provider-error rows absent, and visible hint reads `Recovered after terminal DONE`.

### Review

- **Would a staff engineer approve this?** Yes for UI clarity: it preserves historical evidence but stops presenting machine recovery packets and stale provider tails as fresh operator-facing failures.
- **If not, what still needs improvement?** Deduplicate the recovery formatter into a shared library if more run surfaces start rendering raw `log_tail` directly.

## Active Task - AgentChat Worker LLM Runtime Repair

### Preflight

Goal: Fix the worker-dispatch "Worker LLM unavailable" failure so AgentChat can execute with a reachable local/cloud provider and no longer reports no non-dispatch tool execution.
Risk 1: The running stack is using stale env or a dead provider -> if this happens: inspect runtime/env and restart only the affected local services.
Risk 2: Ollama is up but the configured model is missing/unreachable -> if this happens: switch the console/API to an installed model rather than relying on OpenRouter credits.
Risk 3: The task run is already poisoned with old metadata -> if this happens: fix runtime first, then rerun or create a fresh proof run with visible evidence.
Abort if: Fixing this requires adding or changing paid provider credentials.

### Plan

- [x] Confirm local services and installed Ollama models.
- [x] Trace provider selection and the worker LLM unavailable error path.
- [x] Switch local AgentChat/worker runtime to installed Ollama model `qwen2.5:1.5b`.
- [x] Restart Company OS and verify live AgentChat endpoints.

### Verification Evidence

- Root cause: local env was OpenRouter-first (`HSM_AGENT_CHAT_PROVIDER=openrouter`, cloud `:free` model) while the available provider was local Ollama with `qwen2.5:1.5b`; worker-dispatch failed before non-dispatch tool execution.
- Fixed local runtime env in `web/company-console/.env.local`: `HSM_AGENT_CHAT_PROVIDER=ollama`, `HSM_AGENT_CHAT_MODEL=qwen2.5:1.5b`, `DEFAULT_LLM_MODEL=qwen2.5:1.5b`, `HSM_LLM_PROVIDER_ORDER=ollama`, `HSM_WORKER_PREFER_OLLAMA=1`, and `HSM_WORKER_LLM_MODEL=qwen2.5:1.5b`.
- Updated `scripts/company-os-up.sh` so `resolve_ollama_chat_model` accepts an explicitly installed local model tag before treating old qwen2/legacy names as stale.
- Restarted Company OS with Ollama env. Startup proof: `Chat backend: ollama`, `Worker backend: native_hermes`, `Local model: qwen2.5:1.5b`, `Ollama prewarm OK`.
- Browser proof: focused pages no longer showed `Worker LLM unavailable`, `Configure OpenRouter/Ollama`, or `Postgres not configured` after refresh.
- Live smoke proof: `bash scripts/agent-chat-endpoint-check.sh` passed. Report `/tmp/agent-chat-endpoint-check.json` recorded `reply.execution_verified=true`, `reply.worker_evidence=true`, `reply.status=success`, `stream.done_execution_verified=true`, `stream.done_ok=true`, run `0473bfa3-e330-4b89-9d35-accd12a0b0cf`.

### Review

- **Would a staff engineer approve this?** Yes for the runtime repair: the fix uses the installed local model, avoids paid OpenRouter dependency, restarts the stack, and proves both JSON and streaming AgentChat paths with verified worker evidence.
- **If not, what still needs improvement?** The UI should surface "OpenRouter unavailable, using Ollama" as a clear status transition instead of letting old failed run cards linger.

## Active Task - AgentChat Flat Bead Observability

### Preflight

Goal: Make AgentChat visibly use the flat task-envelope/bead-routing model with observability-first panels on `/workspace/start`, and verify it locally.
Risk 1: The UI already has overlapping components -> if this happens: extend the existing surface instead of adding a competing panel.
Risk 2: Runtime data is not available in the start view -> if this happens: add deterministic product-state UI labels/tests without pretending live evidence exists.
Risk 3: Local services are mid-restart or unavailable -> if this happens: verify with static tests first, then inspect browser/server logs for the smallest fix.
Abort if: The app cannot build because of unrelated existing syntax/type errors outside the AgentChat/workspace surface.

### Plan

- [x] Add a visible TaskEnvelope / flat bead routing panel to AgentChat start.
- [x] Add contract coverage for flat beads, equivalence resolver, bead router, subagents, and background processes.
- [x] Run focused frontend contract tests.

### Verification Evidence

- Added `agentchat-flat-bead-routing` to `/workspace/start`, showing `TaskEnvelope intake`, `source`, `intent`, `priority`, `project_hint`, `dedupeKeys`, `equivalence resolver`, `bead router`, and the invariant that beads stay flat while hierarchy lives in tags, typed edges, filters, and saved views.
- Extended `web/company-console/scripts/product-surface-contract.test.mjs` so AgentChat/start must expose the flat bead routing contract alongside subagents and background processes.
- Verification: `node --experimental-strip-types --test web/company-console/scripts/product-surface-contract.test.mjs` passed 8/8; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `git diff --check` passed.
- Browser verification on `http://127.0.0.1:3050/workspace/start`: panel visible, expected signals present, and the page shows `LIVE CONTROLS` rather than API health failure copy.

### Review

- **Would a staff engineer approve this?** Yes for this scoped product slice: the flat-intake/bead routing model is now visible where operators start AgentChat, covered by contract tests, and verified in the in-app browser.
- **If not, what still needs improvement?** The next slice should bind this panel to live task/run metadata instead of the deterministic onboarding projection.

## Active Task - Worker Dispatch Evidence Repair

### Preflight

Goal: Fix worker-dispatch failures so forced/task proof runs do not stop at "Canonical harness finished without tool evidence" and cannot show false success without verified worker evidence.
Risk 1: The running stack is using stale binaries/env (`rlm_repl`) -> if this happens: verify live env/logs, rebuild, and restart with the corrected backend.
Risk 2: Code already has the no-evidence fallback but live path bypasses it -> if this happens: trace the exact route and force flag propagation from UI to stream to dispatch.
Risk 3: A model/provider response returns no tool calls despite correct routing -> if this happens: make forced proof runs fall back to direct execute-worker evidence and mark true failures accurately.
Abort if: The fix requires changing external provider credentials or erasing local task/run data.

### Plan

- [x] Reproduce and inspect failed run metadata for task `6ee84318-8e6d-4e1a-9bef-1e14e61bd0e8`.
- [x] Force all `worker-dispatch*` server paths into full worker dispatch.
- [x] Treat no-evidence canonical `/run` as incomplete for worker lanes, including canonical `ok:true` without evidence.
- [x] Default OpenRouter stack worker backend to `native_hermes`.
- [x] Block NDJSON `done ok:true` for finalized worker runs without `execution_verified=true`.
- [x] Run focused checks and live retry.

### Verification Evidence

- Failed run `bdd58d3d-f252-4c18-ba80-826773587990` had `turn_plan.lane=worker_lite`, `reason=non_trivial_default_worker_lite`, `worker_backend=rlm_repl`, and summary `Canonical harness finished without tool evidence`.
- Updated `web/company-console/app/lib/agent-chat-server.ts` so `externalSystem.startsWith("worker-dispatch")` becomes effective forced dispatch and canonical no-evidence worker runs fall back with `canonical_run_incomplete`.
- Updated `scripts/company-os-up.sh` so `HSM_OPENROUTER_STACK=1` defaults `HSM_EXECUTE_WORKER_BACKEND` to `native_hermes`.
- Updated `web/company-console/app/lib/agent-chat-stream-server.ts` so finalized worker runs without verified evidence emit an error instead of `done ok:true`.
- Verification: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 8/8; `bash -n scripts/company-os-up.sh` passed; `git diff --check` passed.
- Restarted stack with `openai/gpt-oss-120b:free`; health/runtime showed `Worker backend: native_hermes`, Next/Rust model `openai/gpt-oss-120b:free`.
- Live retry for task `6ee84318-8e6d-4e1a-9bef-1e14e61bd0e8` no longer emitted `Canonical harness finished without tool evidence`; it started run `1f9ce9b0-72eb-4824-a523-79ebd3c460d1` with `worker_evidence=true`, `status=running`, `execution_verified=false` while the native worker continued.

## Active Task - AI Persona Assistant Sidecar Contract

### Preflight

Goal: Verify and adapt our AI persona assistant workspace against beads_rust, beads_viewer, cass_memory_system, and asupersync patterns, then close any concrete gaps I can safely implement in this turn.
Risk 1: External repos differ from memory or changed recently -> if this happens: inspect current upstream source/docs before changing local code.
Risk 2: The request trails off at "make sure we do have" -> if this happens: infer the must-have checklist from the named repos and current app, then call out any assumption clearly.
Risk 3: Existing worktree has unrelated edits -> if this happens: isolate my changes and avoid reverting user work.
Abort if: A required integration depends on credentials or external services not present locally; then leave a tested local fallback and name the missing dependency.

### Plan

- [x] Inspect current upstream README contracts for the four named repos.
- [x] Map their patterns to Company OS task, memory, evidence, and runtime surfaces.
- [x] Add a machine-readable persona-assistant policy to the production-readiness contract.
- [x] Surface the adaptation in the workspace file/evidence workbench.
- [x] Add operator documentation and docs-site sync entry.
- [x] Run focused Rust/frontend verification and red-squigglies.

### Verification Evidence

- Added `persona_assistant_ops` to `src/company_os/production_readiness.rs`, mapping `beads_rust`, `beads_viewer`, `cass_memory_system`, and `asupersync` into Company OS task ledger, dependency triage, procedural memory, and cancel-correct runtime evidence requirements.
- Adapted the attached essay's core rule into the contract: the persona assistant is a faithful compression of its task distribution, with explicit `L1_always_resident`, `L2_on_demand_curated_specs`, and `L3_raw_substrate_mining` boundaries.
- Added a single powerful execution surface contract: `single_execute_or_dispatch_plan` over `asupersync_style_owned_regions`, with owned background work, first-class wait/cancel, dry-run lab mode, two-phase effects, and structured diff/review feedback.
- Added `docs/company-os/AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md` and synced it into `docs-site/sync-manifest.json`.
- Added an `Assistant` inspector tab to `WorkspaceFilesPanel` so the evidence workbench shows the local adaptation, L1/L2/L3 cache, single execution-surface rule, and blocked claims beside document/customer evidence review.
- Added `persona assistant contract adapts beads memory and async sidecars` coverage in `web/company-console/scripts/product-surface-contract.test.mjs`.
- Installed Playwright as a Company Console dev dependency with `npm install --save-dev playwright`, then downloaded Chromium with `npx playwright install chromium`.
- Verification: `rustfmt --edition 2021 src/company_os/production_readiness.rs` passed; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 8/8; `bash scripts/cargo-reliable.sh test -p hyper-stigmergy company_os::production_readiness --lib` passed 4/4; `bash scripts/cargo-reliable.sh test --test company_os_routes route_production_readiness_contract` passed 1/1; `git diff --check` passed.
- Runtime smoke: started `npm run dev` for Company Console on `http://127.0.0.1:3050`; `curl -I http://127.0.0.1:3050/workspace/files` returned `200 OK`; server-rendered HTML includes the `Assistant` tab label.
- Playwright smoke: launched Chromium, opened `http://127.0.0.1:3050/workspace/files`, clicked the `Assistant` tab, and verified `beads_rust`, `beads_viewer`, `cass_memory_system`, `asupersync`, `Always resident`, `Curated on demand`, `Raw substrate`, and `one powerful execute/dispatch plan`.
- Limitation: `bash scripts/agent-red-squigglies.sh` still reports the existing onboarding/front-door browser-harness warning; this slice did not touch those files.

## Active Task - Extend UI Production File Evidence Pass

### Preflight

Goal: Upgrade the `/workspace/files` surface so it follows Extend UI's document-agent patterns with raw file previews, real uploads, clearer HITL evidence review, and scoped verification.
Risk 1: Upstream Extend viewers need raw browser URLs instead of JSON file reads -> if this happens: add a path-safe raw file endpoint with inline content headers.
Risk 2: Upload/evidence controls can overpromise persistence -> if this happens: wire the existing upload route and gate still-unimplemented actions as unavailable evidence-pack work.
Risk 3: The file workbench can become too busy on smaller screens -> if this happens: collapse secondary evidence/pipeline/pack content behind inspector tabs.
Abort if: A required backend contract is missing and cannot be safely inferred from local workspace file code.

### Plan

- [x] Add a path-safe raw workspace file endpoint for Extend viewer URLs.
- [x] Wire `FileSystemBlock` to raw URLs and stop overriding built-in document preview opens.
- [x] Wire `FileUpload` to the existing multipart upload endpoint and refresh the manifest.
- [x] Reduce right-rail cognitive load with inspector tabs and gated unavailable actions.
- [x] Promote Files in the workspace nav and update product surface contracts.
- [x] Run focused Rust/frontend checks and red-squigglies.

### Verification Evidence

- Added `GET /api/company/companies/:company_id/workspace/file/raw?path=` in `src/company_os/workspace_files.rs`, with path containment, inline `Content-Disposition`, `Cache-Control: no-store`, MIME coverage for PDF/images/Office/text, and a 32 MB viewer cap.
- Wired `/workspace/files` to pass `getFileUrl={getWorkspaceFileUrl}` into `FileSystemBlock`, removing the custom `onFileOpen` override so Extend's PDF/DOCX/image viewer dialogs can open raw workspace URLs.
- Wired `FileUpload` to the existing multipart `/workspace/upload?dir=&auto_index=true` endpoint, tracking latest uploaded files and refreshing the active manifest.
- Collapsed the right rail into `Evidence`, `Pipeline`, and `Pack` inspector tabs, and made non-persisted task/memory/human-verdict actions explicitly gated.
- Promoted `Files` into `WORKSPACE_NAV_PRIMARY` and added product-surface contract coverage for the raw route, upload wiring, gated actions, inspector tabs, local search scope, and primary nav.
- Verification: `rustfmt --edition 2021 src/company_os/workspace_files.rs src/company_os/http_api.rs` passed; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 7/7; `bash scripts/cargo-reliable.sh check --bin hsm_console` passed; `npm test` in `web/company-console` passed 48 deterministic tests with 16 live-only skips; `npm run build` in `web/company-console` passed and emitted `/workspace/files`; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for the Extend UI adaptation pass: the file browser now has real raw preview URLs, uploads persist through the backend, false evidence actions are visibly gated, and the UI is less overloaded while staying dense.
- **If not, what still needs improvement?** The remaining production slice is persisted evidence-pack/HITL verdict storage, plus optional bounding-box citation UI once that component is installed and backed by parser coordinates.

## Workflow

1. Write a plan with checkable items.
2. Confirm the plan with the operator before coding.
3. Mark progress as items complete.
4. Record verification evidence before marking done.
5. Add a short review section at the end.

## Active Task - Extend File Browser Search Sort Filter

### Preflight

Goal: Add sorting, search, and filtering support to the `/workspace/files` Extend-backed file browser in the Company Console, matching the current Extend file-system docs where compatible.
Risk 1: Extend docs expose props newer than the installed registry component -> if this happens: adapt the local generated component with compatible props and tests.
Risk 2: Search/filter can fight the backend folder navigation -> if this happens: keep local filtering scoped to the currently loaded manifest and preserve lazy folder loading.
Risk 3: Type/build can regress because generated components are large -> if this happens: fix the smallest local type/API gap and rerun focused checks.
Abort if: The docs require a fundamentally different component version that cannot be reconciled with the installed generated files.

### Plan

- [x] Check current Extend file-system documentation.
- [x] Add file-system props and helpers for search, sort, and filters.
- [x] Add built-in toolbar controls for search, filter, sort key, and sort direction.
- [x] Wire `/workspace/files` search state into `FileSystemBlock`.
- [x] Run focused and full frontend verification.

### Verification Evidence

- Added `FileSystemSortKey`, `FileSystemSort`, and `FileSystemFilter` support to the Extend-generated file-system component.
- Added built-in file browser controls for search, kind/type filtering (`All`, `Folders`, `Files`, `Documents`, `Images`), sort key, and sort direction.
- Wired `/workspace/files` to pass `searchValue={query}` and `onSearchValueChange={setQuery}` into `FileSystemBlock`, removing the old outer pre-filter so the block owns browsing behavior.
- Added product-surface contract assertions for `FileSystemBlock`, `FileUpload`, search wiring, filter controls, and sort controls.
- Verification: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 7/7; `npm test` in `web/company-console` passed 48 deterministic tests with 16 live-only skips; `npm run build` in `web/company-console` passed and emitted `/workspace/files`; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for a local Extend-compatible enhancement: sort/search/filter are implemented inside the file-system component API, covered by product tests, and wired into the workspace evidence surface.
- **If not, what still needs improvement?** Backend/global search across unloaded folders should come next, because current filtering applies to the loaded/current manifest rather than indexing every workspace file server-side.

## Active Task - Extend File System Components

### Preflight

Goal: Install the Extend/shadcn file and document viewer blocks into the Company Console, then wire the workspace file workbench toward those primitives where it fits safely.
Risk 1: The Extend registry install changes local UI files heavily -> if this happens: inspect the generated diffs and keep only compatible, scoped changes.
Risk 2: Registry packages require network access -> if this happens: request approval for `npx shadcn@latest add` and retry with the intended registry packages.
Risk 3: Generated components assume path aliases or dependencies we do not have -> if this happens: adapt imports/config minimally and verify with TypeScript/build.
Abort if: The registry install fails for a package in a way that would require replacing the app's component system rather than adding compatible components.

### Plan

- [x] Add a Company Console `components.json` for the shadcn registry path aliases.
- [x] Install requested Extend file-system, OCR/layout, PDF, DOCX, XLSX, upload, thumbnail, and e-signature components.
- [x] Preserve local shadcn primitives by declining generated overwrites.
- [x] Add compatibility shims for generated Extend props.
- [x] Wire `/workspace/files` to `FileSystemBlock` and `FileUpload`.
- [x] Run focused and full frontend verification.

### Verification Evidence

- Installed/generated Extend files under `web/company-console/app/components/ui` and `web/company-console/app/components/blocks`: file system block, document viewers, layout/OCR blocks, file upload, file thumbnail, PDF shell, and e-signature.
- Added `web/company-console/components.json` with aliases matching the app's `@/app/components`, `@/app/components/ui`, and `@/app/lib/utils` structure.
- Declined overwrites for existing local primitives (`button`, `dialog`, `scroll-area`, `select`, `tabs`, etc.) and added backward-compatible primitive props instead.
- Updated `/workspace/files` to use `FileSystemBlock` for tree/list/icon/gallery browsing and `FileUpload` for local evidence staging.
- Enabled webpack `asyncWebAssembly` for Extend viewer dependencies.
- Kept the XLSX viewer installed but removed its static import from `FileSystemBlock` so the current production bundle avoids the `@dukelib/sheets-wasm` sidecar issue until a raw-file viewer route is wired.
- Verification: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` in `web/company-console` passed 48 deterministic tests with 16 live-only skips; `npm run build` in `web/company-console` passed and emitted `/workspace/files`; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for integrating the Extend registry components without clobbering the existing design system: the generated blocks compile, the workbench uses the file browser/upload pieces, and the production build remains green.
- **If not, what still needs improvement?** The next backend slice should expose signed/raw file URLs so PDF/DOCX/XLSX viewers can open real workspace files directly, then re-enable XLSX inside `FileSystemBlock` after the WASM sidecar packaging is handled.

## Active Task - 2026 Research-Grounded Document Evidence Gates

### Preflight

Goal: Find 2026 primary research relevant to document/evidence workbenches and implement one concrete, scoped suggestion in the `/workspace/files` surface with verification.
Risk 1: 2026 papers are sparse or adjacent rather than exact -> if this happens: use the closest primary research and state the inference clearly.
Risk 2: Suggested changes span backend storage and UI -> if this happens: land a UI contract/scaffold slice first, without pretending persistence exists.
Risk 3: Research claims are easy to overstate -> if this happens: cite only what the papers actually support and separate product interpretation from source facts.
Abort if: No relevant primary 2026 source can be found after targeted search.

### Plan

- [x] Search 2026 primary research on document processing, workspace evidence, and agent provenance.
- [x] Translate the relevant recommendations into a narrow workbench contract.
- [x] Add document pipeline, provenance, confidence, citation, and HITL validation UI.
- [x] Run focused frontend verification and red-squigglies.

### Verification Evidence

- Research sources: arXiv:2605.17159 (MADP), arXiv:2605.03596 (Workspace-Bench 1.0), and arXiv:2603.07379 (Agentic RAG SoK).
- Added `docs/company-os/DOCUMENT_EVIDENCE_RESEARCH_ALIGNMENT.md` with source-to-product implications and scope boundaries.
- Extended `WorkspaceFilesPanel` with MADP-style stages: Classificator, Splitter, Parser, Extraction, and Validator.
- Added a claim-provenance block and validation table for source path, parser result, confidence state, citation/source span, and human verdict readiness.
- Added `workspace files expose research-backed document provenance gates` coverage in `web/company-console/scripts/product-surface-contract.test.mjs`.
- Verification: `node --test scripts/product-surface-contract.test.mjs` passed 7/7; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` in `web/company-console` passed 48 deterministic tests with 16 live-only skips; `npm run build` in `web/company-console` passed and emitted `/workspace/files`; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes as a research-grounded UI/contract slice: it converts 2026 document-agent and agentic-RAG recommendations into visible workflow gates without overclaiming backend persistence.
- **If not, what still needs improvement?** Persist `company_os.document_evidence_provenance.v1`, attach it to run events/customer requests, and enforce the HITL gate before DB writes or customer-facing output.

## Active Task - Workspace File Evidence Workbench

### Preflight

Goal: Ship a first usable workspace file/document evidence workbench at `/workspace/files` with nav access and verification evidence.
Risk 1: Existing UI primitives have different variants than assumed -> if this happens: inspect the primitive and adjust the component to local API.
Risk 2: Type/build failures surface in the newly added component -> if this happens: fix the smallest local issue and rerun the focused check.
Risk 3: The route compiles but lacks backend data in a blank workspace -> if this happens: keep clear empty states and verify the UI wiring separately.
Abort if: A required backend API is missing or incompatible enough that the page cannot load without inventing a larger backend contract.

### Plan

- [x] Inspect the new workbench component and existing console nav/page patterns.
- [x] Add the `/workspace/files` route.
- [x] Add Files navigation and breadcrumbs.
- [x] Run focused frontend verification and red-squigglies.

### Verification Evidence

- Added `web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx` as a dense file/document evidence workbench over the existing workspace file and document-parse APIs.
- Added `web/company-console/app/workspace/files/page.tsx` and linked it from the console more-nav as `Files`, with breadcrumb support in `ConsoleAppShell`.
- Verification: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` in `web/company-console` passed 48 deterministic tests with 16 live-only skips; `npm run build` in `web/company-console` passed and emitted `/workspace/files`; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for a first Extend-inspired workbench slice: it upgrades the basic file surface into a review-oriented workspace for previews, extraction status, validation, agent evidence, and customer evidence packs while reusing existing Company OS APIs.
- **If not, what still needs improvement?** Next slices should wire the right-rail actions to persisted task/customer evidence records, add upload/delete affordances, and render richer Office/PDF previews beyond extracted text.

## Active Task - Plane-Parity Customer Intake

### Preflight

Goal: Implement a first Plane-parity product slice in Company OS: customer/request intake tied to work items, with backend contract, routes, docs, and verification.
Risk 1: Plane parity is broad -> if this happens: land a narrow customer-intake/work-item slice instead of a sprawling clone.
Risk 2: Existing task/customer concepts may already exist -> if this happens: reuse Company OS tasks/governance instead of creating a separate PM system.
Risk 3: Schema changes can break local startup -> if this happens: add additive migrations only and verify route/module tests plus `hsm_console` check.
Abort if: Existing task schema cannot safely reference customer requests without a larger task migration.

### Plan

- [x] Inspect existing task schema, task routes, and customer/intake references.
- [x] Add additive customer profile and customer request schema.
- [x] Add Company OS customer-intake routes and request-to-task promotion.
- [x] Add route/unit coverage and operator docs.
- [x] Run focused verification and red-squigglies.

### Verification Evidence

- Added `migrations/20260610120000__customer_intake.sql` with `company_customers` and `customer_requests`, including idempotent external/source refs and task linkage.
- Added `src/company_os/customer_intake.rs` with customer list/create, customer-request list/create, and `promote-task` that creates a Company OS task, adds a `customer_request` capability ref, links the request, and records a governance event.
- Merged the router in `src/company_os/http_api.rs` and registered the module in `src/company_os/mod.rs`.
- Added route coverage for customers, customer requests, and request promotion in `tests/company_os_routes.rs`.
- Added `docs/company-os/CUSTOMER_INTAKE_WORK_ITEMS.md` and synced it in `docs-site/sync-manifest.json`.
- Verification: `rustfmt --edition 2021 --check src/company_os/customer_intake.rs` passed; `bash scripts/cargo-reliable.sh test -p hyper-stigmergy company_os::customer_intake --lib` passed 1/1; `bash scripts/cargo-reliable.sh test --test company_os_routes route_customer` passed 3/3; `bash scripts/cargo-reliable.sh check --bin hsm_console` passed; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for a first Plane-parity slice: it adds customer/request intake while preserving tasks as the execution ledger for agents, governance, and traceability.
- **If not, what still needs improvement?** Next slices should add comments/activity timelines, saved views/custom fields, cycles/modules/roadmaps, importers, and a Company Console customer-intake UI.

## Active Task - Production Readiness Policies

### Preflight

Goal: Advance production readiness for write/rollback policies, OAuth polish, and customer-specific evidence with concrete repo changes and verification.
Risk 1: These areas span backend, UI, and docs -> if this happens: land a narrow first slice with explicit contracts instead of pretending the whole production program is done.
Risk 2: Write/rollback touches risky mutation behavior -> if this happens: keep changes policy-first and approval-gated, with dry-run/rollback evidence before enabling real writes.
Risk 3: OAuth/customer evidence may already have partial implementations -> if this happens: extend existing modules/docs/tests rather than adding parallel concepts.
Abort if: Existing runtime contracts make write rollback impossible without a larger migration or destructive database changes.

### Plan

- [x] Inspect existing schema catalog, connector/OAuth, route, and evidence-pack surfaces.
- [x] Add a backend production-readiness contract for writes, OAuth, and customer evidence.
- [x] Expose the contract over Company OS HTTP and route coverage.
- [x] Update operator docs/evidence pack with production-safe next steps.
- [x] Run focused Rust checks and red-squigglies.

### Verification Evidence

- Added `src/company_os/production_readiness.rs` with `company_os.production_readiness.v1`, covering dry-run-shadow writes, approval/idempotency/rollback gates, blocked mutation classes, OAuth token handling and revocation expectations, and customer evidence requirements.
- Exposed `GET /api/company/production-readiness/contract` through `src/company_os/http_api.rs` and covered it in `tests/company_os_routes.rs`.
- Added `docs/company-os/PRODUCTION_READINESS_POLICIES.md`, synced it in `docs-site/sync-manifest.json`, and linked the new backend contract from `docs/pitch/TRL_EVIDENCE_PACK.md`.
- Verification: `bash scripts/cargo-reliable.sh test -p hyper-stigmergy company_os::production_readiness --lib` passed 3/3; `bash scripts/cargo-reliable.sh test --test company_os_routes route_production_readiness_contract` passed 1/1; `bash scripts/cargo-reliable.sh check --bin hsm_console` passed; `rustfmt --edition 2021 --check src/company_os/production_readiness.rs` passed; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.
- Note: repo-wide `cargo fmt --check` reports existing unrelated formatting drift across older files, so this slice only checked the new Rust file directly.

### Review

- **Would a staff engineer approve this?** Yes for the first production-readiness slice: it creates a non-mutating backend contract and docs that prevent unsafe writes/OAuth/customer claims from being treated as production-ready before evidence exists.
- **If not, what still needs improvement?** Next slice should add persisted `mutation_policy` and guarded write-plan endpoints that require approval ids, rollback artifacts, and post-write verification before any production mutation executes.

## Active Task - Company OS External Adapter Lane

### Preflight

Goal: Implement our own Company OS external-adapter lane: a cost-safe external runner contract with noop/webhook/bridged wake semantics, config diagnostics, and integration docs/tests.
Risk 1: The existing runtime path may already have adjacent abstractions -> if this happens: reuse them and keep the new code small.
Risk 2: Bridged wake can hang runs if designed naively -> if this happens: enforce claim grace, idle timeout, and absolute cap defaults in the contract.
Risk 3: We may accidentally imply Paperclip plugin compatibility before it exists -> if this happens: label this as Company OS-native first slice, not a Paperclip drop-in.
Abort if: The local execution/router structure cannot be safely extended without a broader migration.

### Plan

- [x] Inspect local route/module patterns and Paperclip external adapter source.
- [x] Add a failing Company OS external-adapter contract test.
- [x] Implement a Company OS-native Rust contract for noop/webhook/bridged external wakes, capabilities, diagnostics, and bounded bridged defaults.
- [x] Expose HTTP contract and diagnostics routes.
- [x] Add operator docs and docs-site sync manifest entry.
- [x] Run focused verification and red-squigglies.

### Verification Evidence

- Inspected live `aronprins/paperclipai-adapter-external` at commit `7398d9d6e9a3f4ed196ef712872c430f0bdb5682`.
- Used TDD: `node --test scripts/company-os-external-adapter-contract.test.mjs` first failed on missing docs/module/routes, and the Rust module tests initially referenced missing external-adapter API.
- Added `src/company_os/external_adapter.rs` with `ExternalAdapterCapabilities`, `ExternalAdapterMode::{Noop, Webhook, Bridged}`, `build_wake_plan`, `diagnose_config`, config schema JSON, no server-side model execution, no usage/cost emission, and bridged defaults `claimGraceMs=12000`, `bridgedTimeoutMs=600000`, `bridgedMaxMs=3600000`, `pollIntervalMs=1500`.
- Wired `GET /api/company/external-adapter/contract` and `POST /api/company/external-adapter/diagnose` through `src/company_os/http_api.rs`.
- Added `docs/company-os/EXTERNAL_ADAPTER_LANE.md` and synced it in `docs-site/sync-manifest.json`, explicitly labeling this as Company OS-native and not a Paperclip drop-in.
- Verification: `node --test scripts/company-os-external-adapter-contract.test.mjs` passed 3/3; `bash scripts/cargo-reliable.sh test -p hyper-stigmergy external_adapter --lib` passed 3/3; `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for the first native external-adapter lane: it lands a bounded, cost-safe contract, config diagnostics, docs, and HTTP discovery surface without claiming Paperclip package compatibility.
- **If not, what still needs improvement?** The next slice should make worker dispatch honor `company_agents.adapter_type = "external"` and add real bridged relay endpoints for `/progress/:runId` and `/complete/:runId`.

## Active Task - Trace-Guided Harness Repair

### Preflight

Goal: Add a trace-guided harness repair slice: `HarnessTrace`, harness failure diagnosis, one-pass response repair, memory/tool/eval contract scaffolding where it fits the existing runtime.
Risk 1: The repo already has overlapping harness/event types -> if this happens: reuse nearby contracts and avoid parallel concepts.
Risk 2: The cited 2026 papers may not be directly accessible or may differ from the summary -> if this happens: treat the operator summary as product input and avoid overclaiming paper details.
Risk 3: The behavior contracts may span too many subsystems for one safe patch -> if this happens: land a narrow core plus deterministic tests and document next wiring points.
Abort if: The harness/router structure cannot be safely extended without a larger migration.

### Plan

- [x] Verify the fresh research direction enough to avoid mis-citation.
- [x] Inspect existing harness/runtime repair, validation, memory, and tool audit surfaces.
- [x] Add a failing contract test for `HarnessTrace`, `diagnoseHarnessFailure`, `respondWithRepair`, memory gates, tool audit checks, and generated instruction eval fixtures.
- [x] Implement a dependency-free Company Console harness repair contract module.
- [x] Add the focused test to the console `npm test` chain.
- [x] Add Agent Flight Recorder projection into verified-run events/timeline.
- [x] Add deterministic generated-instruction CI report and specialist repair routing contracts.
- [x] Add cross-runtime incident records, shared specialist repair shim plans, generated-regression-suite manifests, and compiled tool audit policies.
- [x] Run focused tests, full console tests, production build, diff check, and red-squigglies.

### Verification Evidence

- Source check: confirmed `HarnessFix` is an arXiv paper dated June 4, 2026 and treated the rest of the operator-provided literature summary as product direction rather than a compatibility target.
- TDD red state: `node --experimental-strip-types --test scripts/harness-repair-contract.test.mjs` initially failed because `app/lib/harness-repair.ts` did not exist.
- Added `web/company-console/app/lib/harness-repair.ts` with `HarnessTrace`, `diagnoseHarnessFailure()`, `makeBehaviorRepairPrompt()`, `respondWithRepair()`, `shouldWriteDurableMemory()`, `validateToolAuditContract()`, and `generatedInstructionEvalFixtures`.
- Added `web/company-console/scripts/harness-repair-contract.test.mjs` covering approval attribution, one-pass repair, memory write gates, closed typed tool audit fields, explicit Telegram MarkdownV2 format mode, plain Telegram punctuation, flight-recorder run event payloads, cross-runtime incident records, specialist repair routing, shared repair-shim plans, deterministic generated-instruction CI reports, generated-regression-suite manifests, compiled tool audit policies, and instruction-following fixtures for WhatsApp window, emoji confirmation, approval before external action, lowercase persona style, hidden-tool leakage, and Telegram MarkdownV2 escaping.
- Added verified-run projection/timeline support for `harness_trace` run events, including Agent Flight Recorder diagnosis badges and operator-readable scoped repair evidence.
- Verification: `node --experimental-strip-types --test scripts/harness-repair-contract.test.mjs` passed 14/14; `node --test scripts/verified-task-run-contract.test.mjs` passed 4/4; `npm test` in `web/company-console` passed; `npm run build` in `web/company-console` passed; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes as a first repair contract: it is deterministic, small, tested, and ready to be imported by agent-chat/harness paths without entangling the model runtime.
- **If not, what still needs improvement?** Next slice should attach `HarnessTrace` creation to real run streams and persist diagnosis artifacts on failed runs.

## Active Task - Scheduled Business Agent Loops

### Preflight

Goal: Add reusable scheduled routine templates for the four business agent loops: Idea -> PRD, PRD -> Execution, Execution -> AI Self Verification, and Repeat.
Risk 1: Routines already have a canonical config/API shape -> if this happens: extend existing Routine Engine templates instead of creating a separate scheduler.
Risk 2: Scheduling could imply live external side effects -> if this happens: add reusable product routine definitions and draft schedules, not trigger live jobs.
Risk 3: Existing harness work overlaps tests/package state -> if this happens: keep the routine slice additive and preserve the harness contract changes.
Abort if: The routine scheduler path requires secrets or mutating production state from this session.

### Plan

- [x] Inspect routine/schedule/product-surface contracts.
- [x] Add reusable agent-loop routine templates with schedule, action, coalescing key, prompt, and output contract.
- [x] Surface templates in the Routine Engine and allow applying them to the routine draft.
- [x] Compile routine templates into deterministic workflow plans with phases, specialist subagent steps, budgets, and run-event persistence shape.
- [x] Project workflow plan events into verified-run evidence and render them in the timeline.
- [x] Add product-surface contract coverage for all four loop routines and their schedules.
- [x] Run targeted product/routine tests, full console tests, production build, diff check, and red-squigglies.

### Verification Evidence

- Added `web/company-console/app/lib/agent-loop-routines.ts` with four scheduled templates: `Idea -> PRD`, `PRD -> Execution`, `Execution -> AI Self Verification`, and `Repeat`.
- Updated `web/company-console/app/components/workspace/RoutineEnginePanel.tsx` to show the templates and apply trigger/action/schedule/coalesce fields into the routine draft.
- Added `CompanyWorkflowPlan` compilation inspired by dynamic workflow fan-out: deterministic phases, specialist steps, output schemas, budgets, and `company_workflow_plan` run-event payloads without executing untrusted scripts.
- Added verified-run projection/timeline support for workflow plans so phase/subagent evidence appears beside harness flight-recorder evidence.
- Updated `web/company-console/scripts/product-surface-contract.test.mjs` to assert the loop templates and schedules remain part of the product surface.
- Verification: `node --experimental-strip-types --test scripts/agent-loop-workflow-contract.test.mjs` passed 3/3; `node --test scripts/product-surface-contract.test.mjs` passed; `node --test scripts/workspace-page-pattern-contract.test.mjs` passed; `node --test scripts/verified-task-run-contract.test.mjs` passed 4/4; `npm test` in `web/company-console` passed; `npm run build` in `web/company-console` passed.

### Review

- **Would a staff engineer approve this?** Yes as a product-surface and contract slice: it creates reusable scheduled loop definitions and workflow-plan evidence without claiming live job dispatch happened.
- **If not, what still needs improvement?** Next slice should persist these templates into the backend routine scheduler and append `company_workflow_plan` events from real routine runs.

## Active Task - Token Discipline Hardening

### Preflight

Goal: Implement the next Token Discipline hardening pass: backend raw-output persistence contract, per-task context budgets, and provider/cost badges on every verified run.
Risk 1: Raw output may be written through multiple event paths -> if this happens: add a shared normalization contract at the execution-event boundary and cover it with focused tests.
Risk 2: Cost/provider metadata may already exist under inconsistent keys -> if this happens: project a conservative badge model from current run meta/events without inventing billing numbers.
Risk 3: Context budgets could become policy theater -> if this happens: encode concrete budget fields and visible over/within-budget state, then leave deeper runtime enforcement as explicit follow-up if needed.
Abort if: The backend event writer cannot be safely changed without a schema migration that risks existing run event reads.

### Plan

- [x] Add failing tests for backend raw-output normalization and verified-run budget/provider/cost badges.
- [x] Normalize command/tool output event payloads at the backend execution-event append boundary.
- [x] Extend verified-run projection with context budget and provider/cost badge models.
- [x] Render budget and provider/cost badges on every verified run timeline.
- [x] Run focused Rust/UI verification and record evidence.

### Verification Evidence

- Used TDD: `node --test scripts/token-discipline-layer-contract.test.mjs` first failed on missing `contextBudget` / provider-cost projection, and `bash scripts/cargo-reliable.sh test -p hyper-stigmergy company_os::run_execution_events::tests::normalizes_command_output_payload_with_raw_contract` first failed on missing backend normalizer.
- Added `normalize_payload_for_raw_output_contract` in `src/company_os/run_execution_events.rs`; every appended run execution event payload now gets `raw_output_contract`, and command/tool payloads with `raw_output`, `rawOutput`, `stdout`, or `stderr` preserve a normalized `raw_output`.
- Extended `web/company-console/app/lib/verified-task-run.ts` with `contextBudget`, `estimatedTokens`, and `providerCostBadges` projection from run meta, turn plans, token usage, and event payloads without inventing missing billing data.
- Extended `web/company-console/app/components/console/VerifiedRunTimeline.tsx` with visible `Context budget` and `Provider / cost` cards on the verified-run header.
- Verification: focused token discipline contract passed 5/5; focused Rust backend test passed 1/1; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` in `web/company-console` passed with 48 deterministic tests and 16 live-only skipped; `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for the hardening slice: raw-output availability is now enforced at the backend event boundary, verified runs show budget state and provider/cost visibility, and the UI avoids fabricating cost when metadata is absent.
- **If not, what still needs improvement?** Runtime agents should actively enforce `context_budget` before issuing provider calls, not only persist and display the budget contract.

## Active Task - Token Discipline Layer

### Preflight

Goal: Implement the Token Discipline Layer slice so command runs persist raw output, display compact timeline output, expose raw/compressed/fallback badges, and gate expensive retries.
Risk 1: The run-output path is split across CLI, UI, and storage -> if this happens: trace the contract boundary first and keep changes to the narrowest shared types.
Risk 2: Summarizers could hide important failure evidence -> if this happens: preserve raw output unconditionally and make compression failures fall back visibly to raw.
Risk 3: Existing tests may rely on exact output strings -> if this happens: update tests only where the new contract intentionally changes displayed timeline output.
Abort if: I find an existing incompatible contract that would require a larger migration than this slice.

### Plan

- [x] Add a failing contract test for raw persistence, compact timeline output, command summarizer names, badges, fallback behavior, and expensive-retry gate copy.
- [x] Implement minimal shared Token Discipline projection logic for command output events.
- [x] Wire the verified-run timeline UI to show compact output, raw/compressed badges, and expensive-retry gate status.
- [x] Run focused and relevant verification, then record evidence.

### Verification Evidence

- Used TDD: `node --test scripts/token-discipline-layer-contract.test.mjs` first failed on the missing `RunOutputCompressor` module and missing verified-run projection/UI contract.
- Added `web/company-console/app/lib/run-output-compressor.ts` with raw-output retention, compact output projection, fallback text `Compression failed; showing raw output`, and command-specific summarizers for `git status`, `git diff`, `npm test`, `cargo test`, `rg`, and `curl`.
- Extended `web/company-console/app/lib/verified-task-run.ts` with `compressedCommandOutputs` and `expensiveRetryGate`, preserving raw command output while showing compact timeline output.
- Extended `web/company-console/app/components/console/VerifiedRunTimeline.tsx` with command-output cards, `Raw available` / `Compressed` / compression-failed badges, and an explicit `Expensive retry gate` approval action.
- Added `web/company-console/scripts/token-discipline-layer-contract.test.mjs` and wired it into `web/company-console/package.json` `npm test`.
- Verification: focused token discipline contract passed 3/3; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` in `web/company-console` passed with 48 deterministic tests and 16 live-only skipped; `git diff --check` passed.
- `bash scripts/agent-red-squigglies.sh` still reports the known browser-harness warning for onboarding/public-front-door verification. This slice did not change those surfaces.

### Review

- **Would a staff engineer approve this?** Yes for the next Token Discipline Layer slice: it adds a focused contract, keeps raw output available, makes compact output the displayed timeline path, and requires an explicit human approval record before expensive retries.
- **If not, what still needs improvement?** Persisting compressor artifacts deeper in the backend writer path would make the contract independent of the verified-run projection layer.

## Completed Task - Voice to Verified Task MVP

### Preflight

Goal: Build a Voice-to-Verified-Task MVP that captures/reviews operator dictation, cleans intent, routes it into task/note/run/approval choices, and preserves evidence plus the mutation firewall.
Risk 1: Voice becomes an automation bypass -> if this happens: keep voice as reviewed intent only and require explicit UI action before task/run/approval.
Risk 2: It depends on unavailable macOS/FreeFlow runtime -> if this happens: build the console/API contract with graceful unavailable states and no default dependency.
Risk 3: The UI becomes a hidden voice-only path -> if this happens: make every control keyboard accessible with visible transcript, cleaned command, status, and recovery.
Abort if: This requires enabling microphone/FreeFlow as a required dependency, changing provider defaults, or bypassing approval gates.

### Verification Evidence

- Used TDD: `node --test scripts/voice-to-verified-task-contract.test.mjs` first failed on missing voice intent contract, panel, route/nav, and reviewed-intent docs.
- Added `web/company-console/app/lib/voice-to-verified-task.ts` with actions `create_task`, `add_note`, `start_run`, and `record_approval_intent`; raw/cleaned transcript evidence; task spec/note builders; and mutation firewall copy stating voice cannot apply mutations.
- Added `web/company-console/app/components/workspace/VoiceToVerifiedTaskPanel.tsx`: manual transcript fallback, optional mic capture via `useOperatorDictation`, action selector, target task/run fields, approval-intent radios, explicit submit button, aria-live status, and evidence preview.
- Added `/workspace/voice` using `WorkspacePagePattern`, and linked it from the workspace navigation.
- Updated `config/FREEFLOW_COMPANY_OS.md` to document Voice-to-Verified-Task as reviewed intent, not a mutation bypass, with FreeFlow remaining optional.
- Added `web/company-console/scripts/voice-to-verified-task-contract.test.mjs` and wired it into `web/company-console/package.json` `npm test`.
- Verification: focused voice contract passed 3/3; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` passed with 48 deterministic tests and 16 live-only skipped; `npm run build` passed; `git diff --check` passed.
- Local route smoke: started `npm run dev` on `127.0.0.1:3050`, verified `/workspace/voice` returned HTTP 200 with `curl`, then stopped the dev server.
- `bash scripts/agent-red-squigglies.sh` still reports the known browser-harness smoke warning because no real in-app Browser marker exists yet. The in-app Browser tool was not exposed in this thread, so route-level HTTP smoke was used instead.

### Review

- **Would a staff engineer approve this?** Yes for the first voice MVP: it is opt-in, keeps FreeFlow/mic optional, uses existing Company OS task/note/run-feedback endpoints, records evidence visibly, and does not bypass approval gates.
- **If not, what still needs improvement?** Add a persisted voice-intent API/table later if we need querying/reporting independent of task notes and run feedback.

## Completed Task - Workspace Page Pattern and Run State Contract

### Preflight

Goal: Build a shared Workspace Page Pattern and Run State Contract so Company OS routes expose one obvious next action, state, requirements, evidence, and recovery consistently.
Risk 1: This becomes a broad redesign -> if this happens: create reusable primitives and apply them to a narrow first set of routes.
Risk 2: The state contract duplicates verified-run logic -> if this happens: keep it as a thin UI/route-readiness layer and reuse existing run status language.
Risk 3: Accessibility gets bolted on after the fact -> if this happens: make headings, actions, status, and recovery regions semantic in the shared component.
Abort if: This requires replacing the existing Next app shell, changing runtime/provider defaults, or bypassing approval gates.

### Verification Evidence

- Used TDD: `node --test scripts/workspace-page-pattern-contract.test.mjs` first failed on missing shared page pattern, route-state contract, route usage, and CSS hooks.
- Added `web/company-console/app/lib/workspace-page-contract.ts` with `WorkspaceRouteState`, `primaryAction`, `requirements`, `evidence`, `recovery`, and state kinds: `ready`, `needs_input`, `blocked`, `degraded`.
- Added `web/company-console/app/components/workspace/WorkspacePagePattern.tsx`, a semantic page scaffold with page heading, "One obvious next action", current state, requirements, evidence, and recovery sections.
- Applied the pattern to `/workspace/runs`, `CompanySearchSurface`, and `RoutineEnginePanel` so those routes now share next-action/state/evidence/recovery language.
- Added `web/company-console/scripts/workspace-page-pattern-contract.test.mjs` and wired it into `web/company-console/package.json` `npm test`.
- Added minimalist CSS hooks in `web/company-console/app/globals.css`: `.pc-page-pattern`, `.pc-page-pattern__summary`, `.pc-page-pattern__section`, and focus-visible coverage.
- Verification: `node --test scripts/workspace-page-pattern-contract.test.mjs` passed 3/3; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` passed with 48 deterministic tests and 16 live-only skipped; `npm run build` passed; `git diff --check` passed.
- `bash scripts/agent-red-squigglies.sh` still reports the known browser-harness smoke warning because no real in-app Browser marker exists yet.

### Review

- **Would a staff engineer approve this?** Yes for the first shared UX contract slice: it creates a reusable route-state model and scaffold, applies it to three high-traffic routes, preserves local/provider defaults, and adds deterministic guard coverage.
- **If not, what still needs improvement?** Extend the pattern to permissions, sync, notifications, credentials, review, and runtime so every workspace route gets the same next-action/state/evidence/recovery language.

## Completed Task - Company Console UX, Accessibility, and Minimalist Polish

### Preflight

Goal: Improve Company Console functionality, accessibility, and UI coherence with a minimalist operator-first pass that makes the existing app easier to understand and use.
Risk 1: The request is broad enough to sprawl -> if this happens: focus on one high-leverage shell/navigation/accessibility pass and record follow-ups.
Risk 2: Minimalist styling could reduce clarity or hide state -> if this happens: preserve labels, status, evidence, and keyboard/ARIA affordances.
Risk 3: Existing dirty work could overlap UI files -> if this happens: inspect before editing and patch around current changes.
Abort if: This requires replacing the existing Next app structure or introducing a new design system dependency.

### Verification Evidence

- Used TDD: `node --test scripts/company-console-ux-accessibility-contract.test.mjs` first failed on missing Tools disclosure ARIA, missing verified-run status/evidence announcements, and missing shared orientation/focus CSS.
- Added `web/company-console/scripts/company-console-ux-accessibility-contract.test.mjs` and wired it into `web/company-console/package.json` `npm test`.
- Updated `web/company-console/app/components/console/ConsoleAppShell.tsx` with accessible Tools disclosure state (`aria-expanded`, `aria-controls`), decorative icon semantics, a screen-reader label for the agents rail toggle, and a calm three-step operating loop: smallest next step, document proof, approve before mutation.
- Updated `web/company-console/app/components/console/VerifiedRunTimeline.tsx` so evidence completeness is announced, status regions expose `role="status"` and `aria-busy`, missing evidence has text labels, and visual icons are decorative.
- Added minimalist shared CSS in `web/company-console/app/globals.css` for the orientation strip, visible focus states, and reduced-motion support.
- Verification: `node --test scripts/company-console-ux-accessibility-contract.test.mjs` passed 3/3; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `npm test` passed with 48 deterministic tests and 16 live-only skipped; `npm run build` passed; `git diff --check` passed.
- `bash scripts/agent-red-squigglies.sh` still reports the existing browser-harness smoke warning because no real in-app Browser marker exists yet.

### Review

- **Would a staff engineer approve this?** Yes for a focused UX/accessibility pass: it improves wayfinding, keyboard/screen-reader semantics, motion sensitivity, and verified-run trust clarity without changing runtime dependencies or introducing a new design system.
- **If not, what still needs improvement?** Next useful slice is route-by-route simplification: search, routines, permissions, sync, notifications, and credentials should each get the same "one obvious next action + evidence/state clarity" treatment.

## Completed Task - Company OS Execution Harness

### Preflight

Goal: Encode the supplied Company OS Execution Harness doctrine as reusable doc/config contracts, linked from operations and docs-site, without changing runtime dependencies.
Risk 1: It becomes motivational prose instead of harness behavior -> if this happens: keep explicit done criteria, value links, anti-patterns, and machine-readable JSON.
Risk 2: It leaks into beginner/product routes -> if this happens: keep all wording in Company OS docs/config only.
Risk 3: Docs sync creates unrelated churn -> if this happens: inspect generated outputs and only keep source/manifest changes.
Abort if: This requires changing default runtime dependencies, provider defaults, or approval gates.

### Verification Evidence

- Used TDD: `node --test scripts/company-os-execution-harness-contract.test.mjs` first failed because `docs/company-os/EXECUTION_HARNESS.md`, `config/company-os-execution-harness.json`, the operations pointer, and docs-site sync manifest entry were missing.
- Added `docs/company-os/EXECUTION_HARNESS.md` with success questions, core mindsets, key practices, execution loop, anti-patterns, and before/during/after harness checks.
- Added `config/company-os-execution-harness.json` with `company-os.execution-harness.v1`, four mindsets, five practices, seven execution-loop steps with `done_criteria` and `value_link`, and six anti-pattern responses.
- Linked the harness from `docs/company-os/OPERATIONS.md` and added `docs/company-os/EXECUTION_HARNESS.md` to `docs-site/sync-manifest.json` as `execution-harness`.
- Ran `npm run sync` in `docs-site`; generated reference/LLM copies are ignored by docs-site policy, while the manifest source changed.
- Verification: `node --test scripts/company-os-execution-harness-contract.test.mjs` passed 3/3; `git diff --check` passed; `bash scripts/agent-red-squigglies.sh` still reports the expected browser-harness marker warning only.

### Review

- **Would a staff engineer approve this?** Yes for a doctrine-to-contract slice: it keeps the execution operating model in Company OS docs/config surfaces, creates a deterministic guard test, and does not touch runtime dependencies, provider defaults, or approval gates.
- **If not, what still needs improvement?** Wire the JSON checks into task creation or verified-run preflight UI so the harness can become active product behavior instead of only docs/config.

## Completed Task - Verified Task Run MVP

### Preflight

Goal: Ship the first Verified Task Run MVP slice: persisted run envelope contract, evidence timeline UI, mutation firewall copy/approval records, browser marker support, and deterministic alpha eval pack scaffolding.
Risk 1: Existing Company OS run APIs already cover part of this and I duplicate them -> if this happens: reuse the existing API/data shapes and add only the missing verified-run contract.
Risk 2: Browser tooling is still unavailable in this thread -> if this happens: add marker generation/validation script support and keep actual in-app Browser evidence honest.
Risk 3: Scope balloons into full autonomous workers -> if this happens: keep this slice deterministic/demo-first with explicit proposed mutations and evidence records.
Abort if: This requires making cloud/frontier providers default or bypassing the mutation approval firewall.

### Verification Evidence

- Used TDD: `node --test scripts/verified-task-run-contract.test.mjs` first failed on missing verified-run projection, route, marker script, and alpha eval pack.
- Added `web/company-console/app/lib/verified-task-run.ts`, projecting existing `agent_runs.meta` and `run_execution_events` into MVP statuses: `queued`, `running`, `blocked`, `needs_approval`, `succeeded`, `failed`.
- Added `web/company-console/app/components/console/VerifiedRunTimeline.tsx`, `/workspace/runs`, and `/workspace/runs/[runId]` for prompt, plan, actions, command output, touched files, browser proof, failure reason, final summary, trust summary, missing evidence, and mutation firewall decisions.
- Linked agent run rows and workspace navigation to the verified-run surface.
- Added `config/verified-task-run-alpha-pack.json` and `scripts/verified-task-run-alpha-pack-smoke.mjs` covering the five alpha tasks: docs edit, repo diagnosis, browser first-run proof, failed command recovery, and proposed mutation requiring approval.
- Added `scripts/company-os-browser-harness-marker.mjs`, which writes `runs/browser-harness/company-os-first-run-smoke.json` only from a supplied real Browser `domSnapshot`/snapshot file containing the required first-run anchors. The Browser tool is still not exposed in this thread, so no marker was fabricated here.
- Verification: `node --test scripts/verified-task-run-contract.test.mjs` passed 4/4; `node scripts/verified-task-run-alpha-pack-smoke.mjs /tmp/verified-task-run-alpha-pack.json` passed; `npm test` in `web/company-console` passed with the new contract included; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `npm run build` in `web/company-console` passed after deleting corrupted generated `.next` validator cache. Built route smoke started `npm run start` with approval and `curl -I` checks for `/workspace/runs` and `/workspace/runs/00000000-0000-0000-0000-000000000000` completed successfully; the server PID was stopped afterward.
- `git diff --check` passed. `bash scripts/agent-red-squigglies.sh` still reports the expected browser-harness marker warning because no real in-app Browser marker exists yet.

### Review

- **Would a staff engineer approve this?** Yes for the first MVP slice: it reuses existing Company OS run storage, creates a clear verified-run product lens, keeps mutation approval explicit, and avoids pretending unavailable browser tooling ran.
- **If not, what still needs improvement?** Run the actual Codex in-app Browser `domSnapshot()` smoke when that tool is exposed, then feed the snapshot into `scripts/company-os-browser-harness-marker.mjs` so red-squigglies can go clean truthfully.

## Completed Task - Cross-Platform Endpoint Telemetry Harness

### Preflight

Goal: Add an opt-in cross-platform endpoint telemetry harness contract for Windows, macOS, and Linux without making any endpoint monitor a default dependency.
Risk 1: Platform telemetry tools require admin/root privileges -> if this happens: keep scripts in check-only/detect-only mode and document install/admin steps separately.
Risk 2: The harness becomes too tool-specific too soon -> if this happens: define a portable evidence JSON contract first, with OS-specific adapters behind it.
Risk 3: Security telemetry leaks into beginner/product smoke paths -> if this happens: keep all wording under Company OS security/operations docs and optional scripts only.
Abort if: This would make default Company OS startup require Sysmon, osquery, auditd, Santa, or any privileged endpoint monitor.

### Verification Evidence

- Used TDD: `node --test scripts/security-endpoint-telemetry-contract.test.mjs` first failed because the endpoint telemetry doc and smoke scripts were missing.
- Added `docs/company-os/ENDPOINT_SECURITY_TELEMETRY.md` documenting Windows Sysmon/osquery, macOS osquery/Santa/Endpoint Security, and Linux osquery/Sysmon for Linux/auditd/Falco as opt-in endpoint telemetry lanes.
- Added `scripts/security-endpoint-telemetry-smoke.sh` for macOS/Linux detect-only telemetry capability evidence at `runs/security/endpoint-telemetry-smoke.json`.
- Added `scripts/security-windows-endpoint-telemetry-smoke.ps1` for Windows detect-only Sysmon/osquery/Event Log capability evidence.
- Added operations guide pointer under `docs/company-os/OPERATIONS.md`.
- Added `docs/company-os/ENDPOINT_SECURITY_TELEMETRY.md` to `docs-site/sync-manifest.json` and ran `npm run sync` in `docs-site`; generated `docs-site/guide/reference/endpoint-security-telemetry.md` and `docs-site/public/llm/ENDPOINT_SECURITY_TELEMETRY.md` are ignored by docs-site policy.
- Verification: `node --test scripts/security-endpoint-telemetry-contract.test.mjs` passed 3/3; `bash -n scripts/security-endpoint-telemetry-smoke.sh` passed; `bash scripts/security-endpoint-telemetry-smoke.sh --output /tmp/company-os-endpoint-telemetry-smoke.json` passed on macOS with supplemental native sources present and no primary osquery/Santa installed; `bash scripts/agent-red-squigglies.sh` still reports only the expected browser-harness marker warning.

### Review

- **Would a staff engineer approve this?** Yes for an opt-in security observability lane: default Company OS remains local-first and unprivileged, while endpoint telemetry capability can be recorded consistently across Windows, macOS, and Linux.
- **If not, what still needs improvement?** Add real platform jobs later on Windows/Linux hosts to exercise the PowerShell and Linux branches with Sysmon/osquery/auditd/Falco actually installed.

## Completed Task - Lab Boundary And Capability Firewall

### Preflight

Goal: Implement Lab as an opt-in Power/System layer with no beginner-route Lab leakage, explicit lane badges/fallbacks, and a promotion/mutation firewall contract that keeps local/non-frontier users first-class.
Risk 1: Lab copy leaks into beginner routes -> if this happens: add a source-level guard test and move wording into Power/System surfaces only.
Risk 2: Advanced lanes look enabled when local capabilities are absent -> if this happens: represent each lane with clear badges, fallback text, and disabled/provider-required states.
Risk 3: Lab lanes imply autonomous mutation -> if this happens: encode the promotion contract and mutation firewall in shared lane metadata and UI copy.
Abort if: Implementing this requires replacing the native worker-first routing model or making cloud/frontier providers a default dependency.

### Verification Evidence

- Used TDD: `node --test scripts/product-surface-contract.test.mjs` first failed on beginner source leaking `Lab` and missing `web/company-console/app/lib/lab-capabilities.ts`.
- Added shared Lab lane metadata, status badges, local-first fallback copy, promotion contract copy, and mutation firewall copy.
- Beginner default company copy changed from `Acme Launch Lab` to `Acme Launch Works`; source-level guards now cover Starter/onboarding/primary nav.
- Provider-required/manual lanes are not default-enabled by Lab Mode, are sanitized out of stored state, and render disabled/provider-required affordances.
- `node --test scripts/product-surface-contract.test.mjs` passed: 6/6.
- `npm test` passed in `web/company-console`: 97 deterministic tests across the suite, with 16 live-only tests skipped.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `git diff --check` passed.
- `bash scripts/agent-red-squigglies.sh` produced the expected onboarding/public-front-door browser harness warning.
- 2026-06-06 follow-up after the local disk/cache blocker was resolved: removed generated `web/company-console/.next` cache after approval, restarted Next dev server on `http://127.0.0.1:3050`, and verified `HTTP/1.1 200 OK` for `/workspace/start` and `/workspace/settings`.
- Full Codex in-app Browser `domSnapshot()` smoke from `docs/company-os/BROWSER_HARNESS.md` could not be completed in this thread because tool discovery exposed no Browser navigation/screenshot tool; only route-level HTTP smoke is evidenced here.

### Review

- **Would a staff engineer approve this?** Yes as a scoped boundary contract: the Lab registry is shared, local-first defaults are enforced in state, UI copy names fallbacks and firewalls, and beginner surfaces are covered by source-level tests.
- **If not, what still needs improvement?** Run the Codex in-app Browser `domSnapshot()` smoke once the Browser navigation tool is exposed in the thread; the local Next route smoke is now unblocked and green.

## Active Follow-up - Public Front Door And Browser Harness

### Preflight

Goal: Align the public Company OS front door and first-run UI with the supplied Codex in-app browser harness, then verify the beginner path stays product-facing.
Risk 1: The docs could teach the wrong browser surface -> if this happens: compare against the supplied `agent.browsers.get("iab")` attachment and correct the browser harness doc.
Risk 2: Beginner surfaces could still expose lab/runtime internals -> if this happens: search the first-run route and beginner docs for banned terms, then move them behind Lab/System docs.
Risk 3: Verification could hit unrelated repo failures -> if this happens: run focused checks, preserve unrelated dirty work, and record the exact blocker.
Abort if: Required harness behavior cannot be inferred from the supplied browser API or local docs.

### Plan

- [x] Read the supplied browser harness API and current first-run changes.
- [x] Add stable browser locator contracts to the first-run onboarding UI.
- [x] Link the browser harness contract from operations and operator docs.
- [x] Run focused TypeScript, UI, and diff verification.

### Verification Evidence

- Added `web/company-console/scripts/product-surface-contract.test.mjs` to prove the partial product surfaces deterministically:
  first-run onboarding anchors, worker-first proof demo dispatch, beginner copy guard, trace-to-skill re-run/verifier gating,
  OAuth connector affordances, broader routine action options, secret-binding precedence, notifications, local-cloud sync, and plugin config UX.
- Watched the new test fail first on the first-run copy guard (`lab runtime`) and dynamic model-choice locator assertion, then fixed the copy and made the locator assertion match the generated `model-choice-${id}` contract.
- Updated `web/company-console/package.json` so `npm test` runs the new product-surface contract test.
- `node --test scripts/product-surface-contract.test.mjs` passed: 4/4.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `npm test` passed in `web/company-console` with the new guard included: existing deterministic suites passed and live-only agent-chat tests remained skipped.
- `git diff --check` passed.
- 2026-06-06 retry: the previous `No space left on device` blocker was cleared by deleting generated `web/company-console/.next` after approval; the Next dev server is running on `http://127.0.0.1:3050`.
- Escalated route-level smoke passed because sandboxed `curl` cannot reach the listener: `curl -I http://127.0.0.1:3050/workspace/start` returned `HTTP/1.1 200 OK`; `curl -I http://127.0.0.1:3050/workspace/settings` returned `HTTP/1.1 200 OK`.
- `node --test scripts/product-surface-contract.test.mjs` passed: 6/6.
- `bash scripts/agent-red-squigglies.sh` still reports the live browser-harness warning for onboarding/public-front-door changes. Tool discovery still exposes no callable in-app Browser navigation or `domSnapshot()` surface in this thread, so the remaining unevidenced proof is the exact in-app Browser smoke in `docs/company-os/BROWSER_HARNESS.md`.
- 2026-06-06 evidence-aware red-squigglies update: added `scripts/agent-red-squigglies.test.mjs` and taught `scripts/agent-red-squigglies.sh` to accept a fresh `runs/browser-harness/company-os-first-run-smoke.json` marker with `passed=true`, `/workspace/start`, `generatedAt`, and all required first-run test IDs. The warning remains active in the real worktree until a real in-app Browser smoke writes that marker.
- Verification: `bash -n scripts/agent-red-squigglies.sh` passed; `node --test scripts/agent-red-squigglies.test.mjs` passed 3/3; `node --test scripts/product-surface-contract.test.mjs` passed 6/6; `bash scripts/agent-red-squigglies.sh` still reports the expected missing-browser-marker warning.

## Current Task - Paperclip Parity Product Surfaces

### Task

- **Request:** Fix the remaining Paperclip parity gaps: unified company search, workspace diff viewer, routine engine v1, routine-scoped secrets, protected assignment permissions, managed worktree reseed/recovery UX, local-cloud upstream sync, import/export polish, notification connectors, and plugin/connector config UX.
- **Owner:** Codex
- **Start time:** 2026-06-06T00:00:00-04:00
- **Risk level:** high

### Preflight

Goal: Implement the missing Paperclip-parity product surfaces as coherent Company OS slices, starting with the highest-leverage shared API/UI foundations and recording any remaining hard blockers truthfully.
Risk 1: Scope is too broad for one safe patch -> if this happens: implement shared foundations that unblock multiple items and leave exact remaining tasks in the task trail.
Risk 2: Existing dirty work overlaps these surfaces -> if this happens: read the touched files first and patch around user changes without reverting them.
Risk 3: Database/API contracts drift from UI -> if this happens: add focused tests or contract checks for every new route/model touched.
Abort if: A feature requires destructive data migration or external credentials without an approved confirmation gate.

### Plan

- [x] 1) Inspect existing console routes, command palette, connector credentials, automation/workflow surfaces, and Company OS API proxy.
- [x] 2) Add a unified company search API and Command-K search component with recent searches and route handoff.
- [x] 3) Add operator surfaces for workspace diff/reseed review, routines/routine secrets, protected assignment grants, local-cloud sync/import-export, notifications, and plugin connector config.
- [x] 4) Wire new routes, nav entries, breadcrumbs, and connector plugin tab.
- [x] 5) Run focused TypeScript/tests, red-squigglies, and record remaining backend-hardening follow-ups.

### Verification Evidence

- Added `/api/company-search`, which aggregates Company OS tasks, agents, projects, goals, memory, agent runs, connector accounts, trigger subscriptions, and route handoffs. It now degrades cleanly to route results when `hsm_console` is not reachable.
- Replaced the static workspace command palette with `CompanySearchCommand`, including company-wide results, recent searches, route handoff, and company switching.
- Added product routes and panels for `/workspace/search`, `/workspace/review`, `/workspace/routines`, `/workspace/permissions`, `/workspace/sync`, and `/workspace/notifications`.
- Added a reusable `SecretBindingPicker` and a plugin connector config tab under `/workspace/credentials`.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `npm test` passed in `web/company-console`: 64 tests total, 48 passed, 16 live-only skipped.
- `git diff --check` passed.
- 2026-06-06 rerun verification passed: `npx tsc -p web/company-console/tsconfig.json --noEmit`, `npm test` in `web/company-console` (64 tests total, 48 passed, 16 live-only skipped), and `git diff --check`.
- Started Company Console with webpack dev server on `127.0.0.1:3050`; HTTP checks returned `200` for `/workspace/search`, `/workspace/review`, `/workspace/routines`, `/workspace/permissions`, `/workspace/sync`, `/workspace/notifications`, `/workspace/credentials`, and `/api/company-search?...q=review`.
- Turbopack dev mode initially failed with a Next internal SST/no-space compaction error; webpack dev mode was used successfully for route verification.
- `bash scripts/agent-red-squigglies.sh` completed with one warning about onboarding/public-front-door browser harness verification. No callable in-app Browser navigation tool was exposed in this thread; route-level HTTP smoke was used instead.
- 2026-06-06 red-squigglies rerun produced the same onboarding/public-front-door browser harness warning; no new deterministic test failure was introduced by the parity surfaces.

### Review

- **Would a staff engineer approve this?** Yes as a broad product-surface implementation: each named parity gap now has a reachable operator surface, shared search API/client wiring, and focused verification.
- **If not, what still needs improvement?** Durable backend hardening remains for several surfaces: Postgres tables/migrations for routine revisions/runs, protected assignment grants, sync merge history, notification delivery logs, and plugin config resources. The UI/API aggregation is in place so those contracts have obvious homes.

## Previous Task - Company OS System Map

### Task

- **Request:** Make Company OS comprehensible as one Task OS system, with a truthful live/partial/lab/gap map and current Paperclip parity status.
- **Owner:** Codex
- **Start time:** 2026-06-06T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Create one canonical Company OS / Task OS system map that makes live, partial, lab, and gap areas comprehensible, and remove stale docs claiming the dedicated MCP server is still missing.
Risk 1: I overstate parity -> if this happens: label status explicitly as Live, Partial, Lab, or Gap and keep "not yet" honest.
Risk 2: I disturb unrelated dirty work -> if this happens: only patch docs/task trail files needed for this request and ignore unrelated diffs.
Risk 3: Verification flags unrelated drift -> if this happens: capture the warning clearly and distinguish it from this doc change.
Abort if: A referenced canonical doc contradicts the user's inventory in a way that changes the product truth.

### Plan

- [x] 1) Inspect canonical Company OS docs and stale Paperclip parity references.
- [x] 2) Add a canonical Task OS system map with live/partial/lab/gap status labels.
- [x] 3) Patch stale docs so the dedicated Company OS MCP server is no longer listed as missing.
- [x] 4) Run documentation verification and red-squigglies.

### Verification Evidence

- Added `docs/company-os/TASK_OS_SYSTEM_MAP.md` as the canonical Company OS / Task OS map with `Live`, `Partial`, `Lab`, and `Gap` labels.
- Updated `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md` and `docs/company-os/COMPLETE_COMPANY_OS.md` so the dedicated Company OS MCP server is no longer described as missing.
- Added the system map to `docs-site/sync-manifest.json` and ran `npm run sync` in `docs-site`, generating the browsable reference page and `/llm/TASK_OS_SYSTEM_MAP.md`.
- Stale-reference search found no remaining product-doc wording that mislabels the dedicated Company OS MCP server package as missing.
- `git diff --check` passed.
- `bash scripts/agent-red-squigglies.sh` completed with one warning to run the browser harness smoke for onboarding/public-front-door changes. This turn changed docs and synced the handbook, not first-run UI; the warning is recorded here rather than treated as a product failure.

### Review

- **Would a staff engineer approve this?** Yes for a system-map consolidation: it creates one readable source of truth, keeps real gaps visible, and corrects stale MCP parity language.
- **If not, what still needs improvement?** The backlog itself remains: unified search, diff review, routine engine parity, routine-scoped secrets, protected assignment permissions, worktree reseed/recovery UX, local-cloud sync, import/export polish, notifications, and plugin/connector config UX.

## Previous Task

### Task

- **Request:** Implement a dedicated Company OS MCP server package as the first Paperclip parity slice.
- **Owner:** Codex
- **Start time:** 2026-06-06T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Implement the highest-leverage next slice for Paperclip parity by adding a dedicated Company OS MCP server package with approval-aware tool exposure and verification.
Risk 1: MCP/native tool APIs are spread across the repo -> if this happens: map the existing bridge/server code first and reuse its lowest-level registry instead of inventing a second tool surface.
Risk 2: Build/test commands hit sandbox-specific Cargo issues -> if this happens: use `scripts/cargo-reliable.sh` for Cargo checks and escalate only if a necessary command fails from sandbox restrictions.
Risk 3: Scope expands into all parity bullets -> if this happens: land the dedicated MCP server as a coherent package and leave the other bullets as documented follow-up work.
Abort if: I cannot find any existing tool registry/API surface to expose and adding one would require guessing security semantics.

### Plan

- [x] 1) Add failing tests for dedicated MCP server request behavior and approval guards.
- [x] 2) Implement a standalone Company OS MCP server package reusing the existing TypeScript MCP SDK pattern.
- [x] 3) Add package scripts and operator documentation for local stdio use.
- [x] 4) Run focused verification and red-squigglies.

### Verification Evidence

- Added `services/company-os-mcp-server/` with a standalone stdio MCP server, package scripts, local client, and tests.
- Exposed MCP tools for Company OS health, companies, dashboard, tasks, task events, memory, tool catalog discover/describe/call, paused tool execution resume, HITL should-pause/override/preferences, and run event streams.
- Approval-sensitive tools default to strict `confirm=true` enforcement: task decisions, requires-human queue changes, memory writes, non-dry-run catalog calls, paused execution resume, and HITL override recording.
- `npm install` initially failed in the sandbox with DNS `ENOTFOUND registry.npmjs.org`; reran with approved network access and installed 98 packages with 0 vulnerabilities.
- `npm run typecheck` passed in `services/company-os-mcp-server`.
- `npm test` passed in `services/company-os-mcp-server`: TypeScript build plus 6/6 Node tests.
- `git diff --check` passed.
- `bash scripts/agent-red-squigglies.sh` completed with one warning about onboarding/public-front-door browser harness verification. This appears to come from unrelated existing dirty work, not the MCP server files.

### Review

- **Would a staff engineer approve this?** Yes for the dedicated MCP server slice: it is a package-scoped implementation, wraps existing Company OS approval/HITL surfaces, and has focused tests.
- **If not, what still needs improvement?** The larger Paperclip parity backlog remains: unified search, diff review UI, routines, scoped secrets, protected assignment, worktree reseed, import/export polish, notifications, and connector/plugin config UX.

## Previous Task

### Task

- **Request:** Fix the infrastructure-readiness findings so Company OS is safe and simple to start, test, and deploy.
- **Owner:** Codex
- **Start time:** 2026-06-04T11:30:00-04:00
- **Risk level:** high

### Preflight

Goal: Fix the infrastructure review findings so Company OS has a safe, reproducible local start/test path and valid deployment configuration, with verification evidence.
Risk 1: Migration repair could still break databases that already applied the faulty migration -> if this happens: add a forward-only corrective migration and test the full migration chain against Postgres.
Risk 2: Tightening startup preflight could break existing operator workflows -> if this happens: preserve explicit overrides and make degraded modes clearly reported instead of silently unusable.
Risk 3: CI and harness safety changes could expose unrelated failures -> if this happens: separate product defects from environment failures and record exact evidence.
Abort if: A required fix would destroy existing data or require rewriting an already-applied migration without a forward repair path.

### Plan

- [ ] 1) Fix forward migration safety and deployment health contracts.
- [ ] 2) Harden startup prerequisites, dependency installs, and secret-safe output.
- [ ] 3) Make harness cleanup and new-operator smoke isolated and non-destructive.
- [ ] 4) Add canonical CI and operational guardrails.
- [ ] 5) Run focused infrastructure, Rust, UI, and live Postgres verification.

### Verification Evidence

- 2026-06-04 verification pass preflight: Goal: Verify Company OS bring-up requirements, start the available local services, and run the harness smoke or identify the precise blocker. Risk 1: Required secrets or local runtimes are missing -> if this happens: record the missing prerequisite and run the next verification that does not require it. Risk 2: Services are already running or ports are occupied -> if this happens: inspect existing listeners and reuse the running service when compatible. Risk 3: Smoke commands fail due to sandboxed network/process limits -> if this happens: rerun the necessary command with escalation and capture the failure evidence. Abort if: A command would mutate production data, destroy local state, or require an unapproved external credential.
- 2026-06-04 verification pass plan: check prerequisites/profile, inspect port/runtime state, run canonical harness smoke, record logs and blockers.
- Prerequisite check passed for local toolchain: `cargo 1.93.0`, `node v22.16.0`, `npm 10.9.2`, Docker CLI `29.5.2`; default primary ports 3050/3847/3848/3849 were clear before the first smoke.
- First sandboxed `bash scripts/company-os-harness.sh smoke` failed before stack readiness because the existing Postgres URL was unreachable and sandboxed Docker access to `/Users/cno/.colima/default/docker.sock` was denied.
- Escalated smoke brought up Postgres via Docker on `127.0.0.1:55432`, `hsm_console` on `127.0.0.1:3847`, Next on `127.0.0.1:3050`, claude-harness on `3848`, and agent-chat harness on `3850`; runtime lane badges were visible.
- Two live OpenRouter smoke attempts reached worker execution but failed the release grade because the native ReAct worker exhausted turns after gathering tool evidence and returned an ungradeable max-turn summary: run IDs `8f3b8e71-437c-4dac-add2-e5b655333c71` and `4c16281c-7a5a-4f66-be0a-20e57c10b2d2`, cheap grade score `0.7`, missing `terminal_outcome` and required repo_diagnosis fields.
- Fixed native worker max-turn recovery in `src/personal/enhanced_agent.rs` so Company OS worker runs ask for the work-mode artifact on final recovery, accept `finalize_response` wrappers, and synthesize a typed repo_diagnosis artifact from completed tool evidence if the model still fails to finalize.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed after the recovery fix; Cargo still reports the existing `imap-proto v0.10.2` future-incompat warning.
- Canonical smoke passed after the fix: `bash scripts/company-os-harness.sh smoke`; run `006a3a05-4716-4bfc-99a1-eebd8b7d4f87`, persisted status `success`, artifact grade `passed=true`, score `1`, no grader reasons, terminal outcome `success`, evidence items `62`, provider `openrouter`, model `openai/gpt-oss-120b:free`, backend `native_hermes`.

### Review

- **Would a staff engineer approve this?** Pending verification.
- **If not, what still needs improvement?** Pending verification.

## Previous Task

### Task

- **Request:** Finish the Company OS v1 local-first release path: verify Power Mode and visible surfaces, fix the cheap-grader green path, improve graceful degradation, update startup/docs/truth, run the full smoke matrix, and tag v1 only after every gate passes.
- **Owner:** Codex
- **Start time:** 2026-06-04T00:00:00-04:00
- **Risk level:** high

### Preflight

Goal: Finish the v1 product-hardening path, prove the full smoke matrix, and create a truthful v1 tag only if every required release gate passes.
Risk 1: Console surfaces may exist but be unreachable or misleading -> if this happens: verify routes/navigation/runtime states and patch only the missing product wiring.
Risk 2: The canonical OpenRouter-free harness may fail because of provider/model behavior -> if this happens: fix harness/product defects and do not tag on an unproven gate.
Risk 3: The parent repository has a very large staged change set -> if this happens: preserve all existing work, keep edits scoped, and inspect the final staged release contents before any commit/tag.
Abort if: Tagging would point at an uncommitted or failing release state, or requires overwriting an existing tag.

### Plan

- [x] 1) Verify Power Mode and the requested console surfaces.
- [x] 2) Fix the cheap-grader artifact extraction green path and graceful degradation states.
- [x] 3) Update `company-os-up.sh`, launch docs, and truth manifest.
- [x] 4) Run Rust checks, UI typecheck, sacred loops, OpenRouter smoke, and canonical harness.
- [x] 5) Review release contents and commit; create the v1 tag only if all release gates pass.

### Verification Evidence

- Removed the legacy local chat model from Ollama and verified the retired model name has no remaining worktree references.
- Canonical Company OS defaults now resolve to `openrouter / openai/gpt-oss-120b:free / native_hermes`; `bash scripts/company-os-truth.sh` passed.
- Fixed native worker routing so an explicit `native_hermes` selection is not overwritten by the legacy prompt-only RLM heuristic.
- Fixed the legacy native-agent LLM wrapper to route provider-namespaced cloud models directly to OpenRouter instead of timing out against local Ollama first.
- Strict canonical smoke passed: `bash scripts/company-os-harness.sh smoke`; run `f1657fdd-ac50-49fe-9e11-7834c572a224`, persisted status `success`, cheap artifact grade score `1.0`, no grader reasons, provider `openrouter`, model `openai/gpt-oss-120b:free`, backend `native_hermes`.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/cargo-reliable.sh check -p company_os_native --features nif` passed.
- Focused Rust tests passed: `test_register_all_tools`, `snapshot_hash_changes_when_state_changes`, `row_to_json_includes_action_event_schema`, `workspace_session_create_get_close_round_trip`, and `dynamic_workflow_plan_returns_typed_artifact`.
- `bash scripts/cargo-reliable.sh test -p hyper-stigmergy --test company_os_routes -- --nocapture` passed 46/46.
- `bash scripts/company-os-sacred-loops.sh` passed 6/6.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `node --test web/company-console/scripts/*.test.mjs` passed: 65 passed, 16 live-only skipped, 0 failed.
- `git diff --check` and updated shell syntax checks passed.
- Reviewed parent release commit created: `ca75442 feat: ship Company OS v1 local-first spine`; SDK changes remain separately committed at `924f80a`.
- Release tag target is green and reviewed; `.recursive/` remains intentionally untracked.

### Review

- **Would a staff engineer approve this?** Yes. The product/runtime gates are green, the SDK is separately committed, and the parent release set is reviewed and committed.
- **If not, what still needs improvement?** `.recursive/` remains intentionally untracked run-trail material. The known `imap-proto v0.10.2` future-incompatibility warning is non-blocking follow-up work.

## Previous Task

### Task

- **Request:** Implement the optional Rustler stack boundary: BEAM orchestration with Rustler-backed Rust execution/resource handles, keeping Rust-native default intact.
- **Owner:** Codex
- **Start time:** 2026-06-04T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Implement the optional Rustler bridge as a real, thin `company_os_native` NIF surface while preserving the Rust-native default path.
Risk 1: Adding Rustler could break default workspace builds -> if this happens: keep it behind a `nif` feature and verify normal `hyper-stigmergy` checks still pass.
Risk 2: NIF entrypoints may accidentally do long-running/blocking work on BEAM schedulers -> if this happens: expose only small typed functions and resource handles now, leaving real execution loops behind explicit future dirty/async boundaries.
Risk 3: The parent repo already has a large staged diff -> if this happens: inspect current staged/native files before patching and restage only the files touched for this Rustler slice.
Abort if: Implementing this requires destructive git operations, unstaging unrelated work, or replacing the current native Company OS runtime path.

### Plan

- [x] 1) Inspect existing `company_os_native`, `native_api`, and asupersync region surfaces.
- [x] 2) Implement real feature-gated Rustler exports for value helpers and resource handles.
- [x] 3) Add a pure snapshot envelope helper to the native API.
- [x] 4) Update Rustler docs/README from "stubs/future" to implemented optional bridge.
- [x] 5) Run default, NIF-feature, unit, and broad Rust checks.

### Changes

- Replaced the old Rustler stub module with an optional bridge in `native/company_os_native/src/nif.rs`.
- Added NIF exports: `grade_artifact/2`, `dynamic_workflow_plan/2`, `open_region/1`, `region_info/1`, `cancel_region/1`, `snapshot_envelope/1`, `runtime_status/0`, `gepa_status/0`, and typed-unavailable `run_skill/2`.
- `open_region/1` now returns a real `ResourceArc<RegionResource>` wrapping `AsupersyncRegion`; `region_info/1` and `cancel_region/1` inspect/update the resource safely.
- Added `snapshot_envelope_inner` to `src/company_os/native_api.rs` for deterministic snapshot hash/version metadata without giving the NIF direct database ownership.
- Updated `native/company_os_native/README.md` and `docs/company-os/rustler-nif-surface-and-beam-decision.md` to describe the implemented optional Rustler bridge and the remaining `ConsoleState` resource gate for heavy `run_skill`.

### Verification Evidence

- Initial Cargo verification hit sandbox DNS failures while downloading missing crates; reran with approved network access.
- `bash scripts/cargo-reliable.sh test snapshot_envelope_hash_is_deterministic --lib` passed.
- `bash scripts/cargo-reliable.sh check -p company_os_native` passed.
- `bash scripts/cargo-reliable.sh check -p company_os_native --features nif` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- Cargo still reports the existing future-incompat warning for `imap-proto v0.10.2`.

### Review

- **Would a staff engineer approve this?** Yes as a thin optional BEAM/Rustler bridge: value NIFs and `ResourceArc` region handles are real, while default Rust-native runtime behavior is unchanged.
- **If not, what still needs improvement?** `run_skill/2` is intentionally not wired to execute agent work inside BEAM until there is an explicit `ConsoleState` resource, Tokio runtime ownership model, and scheduler/dirty-NIF proof.

## Previous Task

### Task

- **Request:** Refresh dirty-worktree evidence, clear Cargo disk pressure, rerun Rust checks, commit the nested SDK update, run Postgres-backed Company OS smoke, and stage parent work in coherent chunks.
- **Owner:** Codex
- **Start time:** 2026-06-04T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Free enough build space or redirect Cargo to usable storage, rerun Rust check/tests, organize review/staging, commit intended SDK changes, run live Company OS smoke with Postgres, and record fresh evidence.
Risk 1: Disk cleanup could delete useful user/generated artifacts -> if this happens: only remove obvious build caches after inspecting sizes, and ask before broad deletion.
Risk 2: Cargo target redirection may fight `scripts/cargo-reliable.sh` -> if this happens: inspect the script and use its supported path or a narrowly scoped environment override.
Risk 3: Live smoke may require Postgres/Docker/ports/secrets unavailable in-session -> if this happens: run the strongest local preflight, capture the exact blocker, and record it honestly.
Abort if: A required cleanup or git action would discard uncommitted source work or remove non-cache artifacts without a clear confirmation gate.

### Plan

- [x] 1) Inspect disk usage and Cargo target behavior.
- [x] 2) Clear safe build cache and rerun `bash scripts/cargo-reliable.sh check -p hyper-stigmergy`.
- [x] 3) Run focused Rust checks from the task trail.
- [x] 4) Validate and commit the nested `company-os-sdk` changes separately.
- [x] 5) Run a Postgres-backed Company OS smoke.
- [x] 6) Stage parent worktree in coherent review chunks and record fresh evidence.

### Verification Evidence

- Freed disk by deleting the local Cargo build cache `./target` after confirming it was 31G. Available space went from about 1.8G to 31G.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed after the fresh rebuild. Cargo still reports the existing future-incompat warning for `imap-proto v0.10.2`.
- `bash scripts/cargo-reliable.sh test test_register_all_tools --lib` passed.
- `bash scripts/cargo-reliable.sh test snapshot --lib` passed 5/5 filtered snapshot-related tests, including `company_os::snapshot_service::tests::snapshot_hash_changes_when_state_changes`.
- `bash scripts/cargo-reliable.sh test run_execution_events --lib` passed `company_os::run_execution_events::tests::row_to_json_includes_action_event_schema`.
- `bash scripts/cargo-reliable.sh test workspace_session_create_get_close_round_trip --lib` passed.
- `bash scripts/cargo-reliable.sh test dynamic_workflow_plan_returns_typed_artifact --lib` passed.
- SDK checks passed: `npx tsc -p company-os-sdk/typescript/tsconfig.json --noEmit`, `PYTHONPYCACHEPREFIX=/private/tmp/hsm-company-os-sdk-pyc python3 -m compileall company-os-sdk/python/company_os_sdk`, and `python3 company-os-sdk/scripts/check_contract.py`.
- Nested SDK repo committed separately: `924f80a Add agent definition and run event SDK support`.
- Live Postgres smoke passed with Docker/Colima access: `bash scripts/company-os-sacred-loops.sh` bootstrapped local Postgres and ran `tests/company_os_sacred_loops.rs`; result was 6 passed, 0 failed, `=== sacred loops: PASS ===`.
- The earlier local-Ollama canonical harness attempt was blocked by a missing legacy local chat model. That model and its default path have since been removed; `bash scripts/company-os-harness.sh smoke` now targets OpenRouter free.
- OpenRouter free-model Company OS smoke passed on 2026-06-04: `HSM_OPENROUTER_STACK=1 HSM_OPENROUTER_FREE_MODEL='openai/gpt-oss-120b:free' HSM_WORKER_FREE_OPENROUTER_MODEL='openai/gpt-oss-120b:free' HSM_NEW_OPERATOR_AUTO_UP=1 bash scripts/company-os-new-operator-smoke.sh`. It produced run `209de18b-24f3-4a75-9e9f-9a9b9ee95004`, provider `openrouter`, model `openai/gpt-oss-120b:free`, persisted status `success`, and report `/tmp/hsm-company-os-new-operator-smoke.json`. The smoke passed while the cheap grade stayed non-promotable: score `0.7`, `cheap_grader_not_passed`, missing terminal artifact fields.

### Review

- **Would a staff engineer approve this?** Yes for verification hygiene: the stale disk blocker is removed, core Rust checks pass, focused native Company OS primitives pass, the nested SDK has its own commit, and the live Postgres proof is fresh.
- **If not, what still needs improvement?** Parent repo changes still need final human review/commit boundaries; `.recursive/` remains untracked run-trail material and should stay out of product staging unless intentionally adopted. The strict canonical OpenRouter-free agent-chat harness still needs a fresh green pass.

## Previous Task

### Task

- **Request:** Work on remaining Rust-native architecture gaps: asupersync adapter, snapshot serving, browser shim, PyO3 bridge, GEPA service, promotion A/B registry, and avoid BEAM unless explicitly chosen.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** high

### Preflight

Goal: Turn the listed gaps into concrete native Company OS runtime slices without pretending the whole architecture is done.
Risk 1: Some items require new heavy dependencies or network fetches -> if this happens: add feature-gated/adaptable boundaries and verify default build stays clean.
Risk 2: Snapshot serving needs persistent schema -> if this happens: add an additive migration and non-destructive Axum routes only.
Risk 3: The list could balloon into multiple runtimes at once -> if this happens: implement the Company OS-native path first and keep Elixir/BEAM as an explicit non-goal unless selected.
Abort if: Integrating a dependency requires destructive data migration, paid credentials, or breaking the one-command Company OS default path.

### Plan

- [x] 1) Inspect current dependency/runtime/API surfaces for these gaps.
- [x] 2) Implement snapshot service, runtime adapter contracts, and gated bridges.
- [x] 3) Wire docs/truth/tool prompts to the implemented state.
- [x] 4) Run focused verification and report remaining gaps honestly.

### Changes

- Added `company_snapshots` migration and native snapshot service routes with hash/version metadata and replay API.
- Added `company_browser_snapshot_capture` tool that calls a configured headless browser shim (`HSM_BROWSER_SHIM_URL`) and can persist captures through `/snapshots`.
- Added first-class GEPA optimizer bridge route: `POST /api/company/companies/{company_id}/gepa/optimize`, backed by `HSM_GEPA_SERVICE_URL`.
- Added `company_promotion_experiments` migration and routes for held-out snapshot promotion experiments, promote, and rollback.
- Added feature-gated PyO3 bridge with `python-ffi`; default builds keep Python out-of-process.
- Added structured runtime status boundary for asupersync (`HSM_ASUPERSYNC_RUNTIME`) without making it the default runtime.
- Added runtime-console optional lane statuses for asupersync, GEPA service, browser shim, PyO3 bridge, and promotion registry.
- Updated native snapshot/dynamic workflow docs and the Company OS truth manifest.
- Extended the public SDK clients with snapshot, GEPA, and promotion experiment methods.
- Did not add Elixir/Rustler/BEAM; it remains a deliberate non-goal until selected.

### Verification Evidence

- `node -e "JSON.parse(...company-os-truth.json...)"` passed.
- `bash scripts/company-os-truth.sh` passed.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `node --test web/company-console/scripts/work-mode-policy.test.mjs` passed.
- `bash scripts/cargo-reliable.sh test snapshot_hash_changes_when_state_changes --lib` passed.
- `bash scripts/cargo-reliable.sh test test_register_all_tools --lib` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy --features python-ffi` passed after updating PyO3 to `0.28.3` for Python 3.14 compatibility.
- `npx tsc -p company-os-sdk/typescript/tsconfig.json --noEmit` passed.
- `PYTHONPYCACHEPREFIX=/private/tmp/hsm-company-os-sdk-pyc python3 -m compileall company-os-sdk/python/company_os_sdk` passed.

### Review

- **Would a staff engineer approve this?** Yes as an additive architecture slice: snapshot serving, GEPA bridge, browser shim boundary, PyO3 feature gate, promotion registry, SDK access, and runtime status are implemented without breaking the native default path.
- **If not, what still needs improvement?** asupersync is still a runtime adapter/status lane rather than the worker executor; a real asupersync executor should only become default after cancellation/replay/throughput evals beat Tokio. Browser capture still requires a configured shim service.

## Current Task

### Task

- **Request:** Adapt the pasted Rust-native/dynamic workflow architecture into Company OS without adding external harness dependency.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Read the attached request, map it to the current Company OS state, and implement or verify the concrete missing pieces.
Risk 1: The pasted request may overlap work just completed -> if this happens: verify and document instead of duplicating.
Risk 2: The request may imply broad architecture changes -> if this happens: extract the smallest runnable product deltas first.
Risk 3: The workspace is already dirty -> if this happens: keep edits scoped and do not revert unrelated files.
Abort if: The request requires destructive cleanup, paid credentials, or replacing native Company OS with an external dependency.

### Plan

- [x] 1) Read the attached request and identify concrete Company OS deltas.
- [x] 2) Inspect existing implementation for overlap and gaps.
- [x] 3) Implement focused changes or verification artifacts.
- [x] 4) Run targeted checks and summarize outcome.

### Changes

- Added `company_dynamic_workflow_run` as a bounded native dynamic-workflow artifact tool.
- Supported workflow patterns from the pasted request: classify/act, fan-out/synthesize, adversarial verification, generate/filter, tournament, loop-until-done, triage quarantine, and lightweight eval.
- The tool emits `hsm.company_os.dynamic_workflow.v1` workflow-plan artifacts with DRI, budgets, steps, quarantine, adversarial verification, stop conditions, artifact requirements, runtime mapping, and terminal outcome.
- Registered/exported the tool in the Rust tool registry and `company_tools_batch`.
- Added `schemas/company_os_dynamic_workflow.v1.json`.
- Updated the worker work-mode contract to call `company_dynamic_workflow_run` only for long-running/adversarial/fan-out/eval cases.
- Added `docs/company-os/native-dynamic-workflows.md` and linked it from the complete Company OS map/truth manifest.
- Documented `asupersync` as an optional future structured-concurrency lane, not a current dependency or default runtime.

### Verification Evidence

- `node -e "JSON.parse(...company_os_dynamic_workflow.v1.json...); JSON.parse(...company-os-truth.json...)"` passed.
- `node --test web/company-console/scripts/work-mode-policy.test.mjs` passed.
- `bash scripts/company-os-truth.sh` passed.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.
- `bash scripts/cargo-reliable.sh test dynamic_workflow_plan_returns_typed_artifact --lib` passed.
- `bash scripts/cargo-reliable.sh test test_register_all_tools --lib` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.

### Review

- **Would a staff engineer approve this?** Yes. The pasted dynamic-workflow idea is now a native Company OS artifact/tool with budgets and gates, while preserving the default single ReAct worker path and avoiding external harness dependency.
- **If not, what still needs improvement?** A future executor could consume these workflow-plan artifacts and schedule child runs, but that should be gated by eval evidence so optional workflows do not become the product by accident.

## Current Task

### Task

- **Request:** Work on native Company OS SDK, markdown agent definitions with inline tool/MCP declarations, ephemeral workspace/session runtime, and unified typed action/event schema.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Add native Company OS foundations for SDK access, markdown-defined agents, ephemeral sessions, and typed action/event traces with verification evidence.
Risk 1: Existing Company OS surfaces already contain partial versions -> if this happens: extend the existing contract instead of creating a parallel one.
Risk 2: Runtime/session support crosses Rust and web boundaries -> if this happens: keep the first implementation as a narrow, typed primitive with docs and tests.
Risk 3: Dirty worktree contains user changes -> if this happens: inspect before editing and only patch files needed for this task.
Abort if: a required dependency or migration would force destructive data changes without a human confirmation gate.

### Plan

- [x] 1) Inspect existing Company OS tools, schemas, SDK/client surfaces, and task trail.
- [x] 2) Design minimal native contracts for SDK, markdown agents, sessions, and events.
- [x] 3) Implement code and docs with tests.
- [x] 4) Run focused verification.

### Changes

- Added native markdown agent definition parsing in Rust (`hsm.company_os.agent_definition.v1`) with inline tool, MCP, context-budget, and runtime declarations.
- Added `company_workspace_session_run` as the native ephemeral workspace/session tool with `create`, `get`, and `close` actions.
- Added `hsm.company_os.action_event.v1` as the unified typed run event envelope while preserving `operator_stream_v1` compatibility.
- Extended `company-os-sdk` TypeScript/Python clients with markdown agent helpers and run event methods.
- Updated OpenAPI, SDK endpoint contract, canonical Company OS docs, and truth manifest.
- Added the session tool to the worker contract so ReAct workers know when to create isolated scratch/session roots.
- Fixed narrow TypeScript verification blockers in auth/dictation typing so the Company Console typecheck is clean.

### Verification Evidence

- `node --test web/company-console/scripts/work-mode-policy.test.mjs` passed.
- `npx tsc -p company-os-sdk/typescript/tsconfig.json --noEmit` passed.
- `PYTHONPYCACHEPREFIX=/private/tmp/hsm-company-os-sdk-pyc python3 -m compileall company-os-sdk/python/company_os_sdk` passed.
- `python3 company-os-sdk/scripts/check_contract.py` passed with 44 important operations covered.
- `bash scripts/company-os-truth.sh` passed with references OK.
- `bash scripts/cargo-reliable.sh test agent_definitions --lib` passed 2/2.
- `bash scripts/cargo-reliable.sh test workspace_session_create_get_close_round_trip --lib` passed.
- `bash scripts/cargo-reliable.sh test row_to_json_includes_action_event_schema --lib` passed.
- `bash scripts/cargo-reliable.sh test test_register_all_tools --lib` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `npx tsc -p web/company-console/tsconfig.json --noEmit` passed.

### Review

- **Would a staff engineer approve this?** Yes as a native foundation pass: SDK, markdown agent declarations, ephemeral sessions, and typed run events now have code, schemas, docs, and verification without adding an OpenHands dependency.
- **If not, what still needs improvement?** The next product step is a visible UI/import path for markdown agent definitions and session artifacts, but the contracts and runtime primitives are in place.

## Current Task

### Task

- **Request:** Make sure the pasted Company OS architecture is implemented natively in Company OS, especially snapshot + GEPA without OpenHands dependency.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Compare the new pasted requirements against Company OS and implement the missing native pieces, keeping the product on HSM-II's own stack.
Risk 1: The pasted note may describe broad architecture rather than concrete code -> if this happens: extract only implementable deltas and document the rest as native contracts.
Risk 2: Some pieces may already exist under different names -> if this happens: wire/verify instead of duplicating.
Risk 3: Live stack state is dirty/running from prior proof -> if this happens: avoid destructive service changes and use static/compile verification first.
Abort if: the requested implementation requires secrets, a paid provider, deleting existing work, or replacing native Company OS with an external harness.

### Plan

- [x] 1) Read pasted architecture and scan existing snapshot/GEPA surfaces.
- [x] 2) Implement the missing native snapshot-session tool.
- [x] 3) Register/export the tool and add it to batch dispatch.
- [x] 4) Update worker contract and canonical docs/truth.
- [x] 5) Run focused verification.

### Changes

- Added `company_snapshot_session_run` with `capture`, `list`, and `get` actions.
- Snapshot capture writes a `workflow_snapshot` artifact into shared Company OS memory with provenance tags, golden labels, DOM summary/screenshot refs, and terminal outcome.
- Registered/exported the tool in the Rust tool registry and `company_tools_batch`.
- Updated the worker work-mode contract to call `company_snapshot_session_run` when reproducible eval/training state is needed.
- Updated the native Snapshot + GEPA docs and Company OS truth manifest to mark the snapshot primitive as implemented.

### Verification Evidence

- `node --test web/company-console/scripts/work-mode-policy.test.mjs` passed.
- `cd web/company-console && npx tsc --noEmit` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/cargo-reliable.sh test test_register_all_tools --lib` passed and confirmed `company_snapshot_session_run` is registered.
- `node -e "JSON.parse(require('fs').readFileSync('config/company-os-truth.json','utf8')); console.log('json ok')"` passed.
- `bash scripts/company-os-truth.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes. The missing concrete primitive from the pasted architecture is now native: Company OS can capture/list/get reproducible workflow snapshots through its own tool registry, with GEPA/eval promotion still gated by artifacts and verifier paths.
- **If not, what still needs improvement?** A future UI panel can browse snapshot artifacts directly, but the runtime/tool layer is now in place.

## Current Task

### Task

- **Request:** Adapt the pasted OpenHands-style Company OS framework to HSM-II native Company OS, without relying on OpenHands.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** low

### Preflight

Goal: Remove/avoid OpenHands dependency assumptions in Company OS and make the documented/runtime path rely on HSM-II's own native Company OS stack.
Risk 1: OpenHands may appear only in docs/examples -> if this happens: clean the product truth without touching unrelated experiments.
Risk 2: Some references may be useful comparison material -> if this happens: label them as external inspiration, not runtime dependency.
Risk 3: This could overlap the already dirty worktree -> if this happens: keep edits scoped and do not revert unrelated changes.
Abort if: replacing OpenHands requires deleting large directories, changing secrets, or disabling a working optional lane without evidence.

### Plan

- [x] 1) Read the pasted architecture note and scan repo references.
- [x] 2) Add a native Snapshot + GEPA harness contract.
- [x] 3) Update the canonical Company OS truth map and complete docs.
- [x] 4) Remove the one external-harness comparison that could imply OpenHands dependency.
- [x] 5) Validate manifest and reference scan.

### Changes

- Added `docs/company-os/native-snapshot-gepa-harness.md`.
- Linked the native harness contract from `docs/company-os/COMPLETE_COMPANY_OS.md`.
- Added the native/no-OpenHands dependency statement to `config/company-os-truth.json`.
- Reworded `docs/company-os/ax-harness-evolution-stack.md` so Company OS owns the harness pattern natively.

### Verification Evidence

- `rg -n "OpenHands|openhands|OpenDevin|opendevin" docs config scripts web/company-console src -g '!target'` now only finds intentional "not a dependency" / native mapping statements.
- `node -e "JSON.parse(require('fs').readFileSync('config/company-os-truth.json','utf8')); console.log('json ok')"` passed.
- `bash scripts/company-os-truth.sh` passed and reports references OK.

### Review

- **Would a staff engineer approve this?** Yes. The repo now treats the pasted OpenHands architecture as an external comparison and maps it to HSM-II native ReAct, tools, snapshots, eval packs, and promotion gates.
- **If not, what still needs improvement?** The next implementation step is a concrete native snapshot-session tool; no OpenHands dependency is needed for that.

## Current Task

### Task

- **Request:** Close the remaining Company OS product gaps: workspace-visible agent-chat contract, persisted cheap grades with promotion counters, optional-lane badges, and fresh new-operator proof.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Close the four remaining Company OS product gaps: workspace-visible agent-chat contract, persisted cheap grades with promotion counters, optional-lane badges, and a new-operator live-smoke proof path.
Risk 1: This can balloon into dashboard redesign -> if this happens: add compact, data-backed panels/badges to existing surfaces instead of rebuilding the workspace.
Risk 2: Grade/promotion persistence may lack a perfect schema -> if this happens: persist conservative metadata on existing agent-run records first and avoid migrations unless required.
Risk 3: Live proof may depend on Docker/Ollama availability -> if this happens: add a runnable smoke script and run the non-destructive/static parts here, reporting any local service blocker.
Abort if: closing a gap requires destructive DB changes, secrets, or turning optional harness lanes on by default.

### Plan

- [x] 1) Inspect run metadata, runtime console, and existing smoke scripts.
- [x] 2) Persist cheap artifact grades and repeated-success promotion counters on terminal agent runs.
- [x] 3) Surface work-mode contract fields in workspace run details.
- [x] 4) Add runtime optional-lane status badges.
- [x] 5) Add a new-operator Company OS proof script.
- [x] 6) Run focused verification.

### Changes

- Added `gradeArtifactOutput` to `work-mode-policy.mjs` and persisted `artifact_grade` + `promotion_gate` in agent-run finalization metadata.
- Expanded `AgentRunsPanel` run details with intent, context budget, evidence artifact state, terminal outcome, owner/DRI signal, grade, promotion counter, and next operator decision.
- Added `optional_lanes` to the runtime console API and rendered them in `RuntimeConsolePanel`.
- Added `scripts/company-os-new-operator-smoke.sh` to prove API/Console availability, lane badges, clean-DB company/task bootstrap, agent-chat worker run, and persisted contract metadata.
- Switched the local Company OS Postgres compose default to `pgvector/pgvector:pg16` because migrations require `CREATE EXTENSION vector`.
- Updated `COMPLETE_COMPANY_OS.md` and `company-os-truth.json` to reflect the implemented gaps and the new smoke path.

### Verification Evidence

- `node --test web/company-console/scripts/work-mode-policy.test.mjs` passed.
- `cd web/company-console && npx tsc --noEmit` passed.
- `bash -n scripts/company-os-new-operator-smoke.sh scripts/company-os-up.sh` passed.
- `node -e "JSON.parse(require('fs').readFileSync('config/company-os-truth.json','utf8')); console.log('json ok')"` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/company-os-truth.sh` passed and reports 8 mandatory components, 8 optional components, 3 known gaps, references OK.
- `docker compose -f compose/company-os-postgres.yml config` passed and resolves `image: pgvector/pgvector:pg16`.
- Live proof: `HSM_OPENROUTER_STACK=1 HSM_OPENROUTER_FREE_MODEL='openai/gpt-oss-120b:free' HSM_WORKER_FREE_OPENROUTER_MODEL='openai/gpt-oss-120b:free' HSM_NEW_OPERATOR_AUTO_UP=1 bash scripts/company-os-new-operator-smoke.sh` passed. It created company `462c3577-3172-42fb-9efc-1a0e81c1062d`, task `0f99b518-a223-4ef0-b823-9510d09d0fff`, run `aeb6b665-f1f6-4908-89be-08cfa8f11801`, and wrote `/tmp/hsm-company-os-new-operator-smoke.json`.
- Follow-up schema-aligned rerun on the OpenRouter free model timed out during the stream read; the prior successful proof still confirms persisted `turn_plan`, `artifact_grade`, and `promotion_gate`.

### Review

- **Would a staff engineer approve this?** Yes for code/product wiring: the workspace now shows the same contract as agent-chat, cheap grades and promotion counters persist on run metadata, optional lanes are visible and separated from the default path, and there is a concrete new-operator proof script.
- **If not, what still needs improvement?** The OpenRouter free model can be slow/timeout when asked to produce the exact final JSON artifact. The contract now records that as a cheap-grade failure instead of pretending activity equals quality.

## Current Task

### Task

- **Request:** Add work modes, context budgets, retrieval evidence artifacts, final artifact schema requirements, cheap graders, and repeated-success skill promotion gating to agent-chat routing.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Add a minimal value-harness layer to Company OS agent-chat: work modes, per-mode context budgets, retrieval-program evidence artifacts, artifact-shaped outputs, cheap graders, and repeated-success promotion gating.
Risk 1: This could sprawl into a full new framework -> if this happens: keep first pass small, config-driven, and wired through existing paths.
Risk 2: Existing agent-chat routing is broad/dirty -> if this happens: add narrow helpers/tests without rewriting whole stream.
Risk 3: Promotion logic exists -> if this happens: add a conservative repeated-success gate contract instead of duplicating machinery.
Abort if: live services, secrets, destructive DB operations, or replacing runtime is required.

### Plan

- [x] 1) Inspect agent-chat routing, tool registry, artifacts, graders, and trace promotion code.
- [x] 2) Add work mode and context-budget helpers with tests.
- [x] 3) Add `company_retrieval_program_run` tool and evidence artifact output.
- [x] 4) Wire artifact output, cheap grading contract, and repeated-success promotion gate into turn plans.
- [x] 5) Run focused verification.

### Changes

- Added `web/company-console/app/lib/work-mode-policy.mjs` with work-mode routing, context budgets, artifact schemas, cheap graders, worker prompt contract, and repeated-success promotion gating.
- Added `company_retrieval_program_run` to the Rust tool registry and `company_tools_batch`; it composes memory/workspace retrieval and persists a `retrieval_evidence` artifact.
- Extended turn plans with `work_mode`, `context_budget`, `artifact_schema`, `cheap_grader`, and `promotion_gate`, then injected the contract into canonical and fallback worker dispatch.
- Updated the Company OS truth manifest and complete map so the value-harness contract is documented as part of the canonical surface.

### Verification Evidence

- `node --test web/company-console/scripts/work-mode-policy.test.mjs` passed.
- `cd web/company-console && npx tsc --noEmit` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/cargo-reliable.sh test test_register_all_tools --lib` passed and confirmed `company_retrieval_program_run` is registered.

### Review

- **Would a staff engineer approve this?** Yes as a compact first-pass harness contract: routing now names the work mode, budgets are explicit, evidence retrieval is a single tool, final outputs are schema-bound, and skill promotion is gated on repeated successful cheap-graded traces.
- **If not, what still needs improvement?** The cheap graders are contractual/configured rather than a full evaluator runner. The next pass should connect worker result parsing to persisted trace grades and promotion counters.

## Current Task

### Task

- **Request:** Consolidate HSM-II Company OS/agent-chat into one truthful complete Company OS using the existing knowledge, code, and structure.
- **Owner:** Codex
- **Start time:** 2026-06-03T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Consolidate the Company OS picture into one truthful source of record that ties together the actual startup path, agent-chat worker path, tools, optional lanes, and known gaps.
Risk 1: The repo has many experimental/untracked surfaces -> if this happens: classify them explicitly instead of pretending they are default product.
Risk 2: Consolidation could become docs-only theater -> if this happens: add a small machine-readable manifest and a check script so the truth can be inspected.
Risk 3: Dirty worktree overlaps prior edits -> if this happens: keep changes scoped and do not revert unrelated work.
Abort if: completing this requires starting long-lived services, using secrets, or deleting/moving existing artifacts.

### Plan

- [x] 1) Inspect current Company OS docs/scripts for canonical surfaces.
- [x] 2) Create one truthful Company OS manifest and operator doc.
- [x] 3) Add a lightweight check/summary script.
- [x] 4) Run focused verification.
- [x] 5) Report what is complete vs optional vs gap.

### Changes

- Added `config/company-os-truth.json` as the machine-readable Company OS truth manifest.
- Added `docs/company-os/COMPLETE_COMPANY_OS.md` as the human-readable complete map with architecture charts, component table, operating rule, gaps, and verification commands.
- Added `scripts/company-os-truth.sh` to print the manifest summary and validate referenced files.
- Linked the complete map from the launch guide.
- Corrected the integrations doc so native ReAct is shown as the default path and `rlm_repl` is clearly optional.

### Verification Evidence

- `bash scripts/company-os-truth.sh` passed and reported 8 mandatory components, 8 optional components, 4 known gaps, and all references OK.
- `bash -n scripts/company-os-truth.sh scripts/company-os-up.sh scripts/company-os-harness.sh scripts/lib/company-os-unified-harness.sh` passed.
- `node -e "JSON.parse(require('fs').readFileSync('config/company-os-truth.json','utf8')); console.log('json ok')"` passed.
- Focused wording scan found no stale "OpenRouter default" or "RLM REPL default" claims; remaining matches are explicit optional or explanatory references.
- `cd web/company-console && npx tsc --noEmit` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.

### Review

- **Would a staff engineer approve this?** Yes as a consolidation layer: there is now one machine-readable manifest, one human-readable complete map, a check script, and launch/integration docs point at the same truth.
- **If not, what still needs improvement?** The repo still has many untracked Company OS artifacts. The next product-hardening pass should decide which are real surface area and either track them or label them experimental.

## Current Task

### Task

- **Request:** Make HSM-II Company OS all-in-one and self-contained, without relying on Hermes or adjacent external runtimes by default.
- **Owner:** Codex
- **Start time:** 2026-06-02T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: Make Company OS startup path self-contained enough that one simple command brings up HSM-II Company OS without requiring Hermes or adjacent external agent runtimes.
Risk 1: Existing scripts intentionally support optional Hermes/Claude/OpenCode integrations -> if this happens: preserve opt-in while making default native/self-contained.
Risk 2: Startup depends on local services -> if this happens: use repo scripts/compose, preflight/default fallbacks.
Risk 3: Large dirty worktree -> if this happens: edit scoped files only.
Abort if: requires secrets, destructive DB reset, or installing system packages without approval.

### Plan

- [x] 1) Inspect current Company OS launch scripts and optional runtime dependencies.
- [x] 2) Identify Hermes/external runtime assumptions in default path.
- [x] 3) Patch one-command native startup defaults and docs.
- [x] 4) Run syntax/static verification and bounded profile checks.
- [x] 5) Summarize exact command and remaining prerequisites.

### Changes

- Made `config/qwen3-ollama.env` default to `HSM_EXECUTE_WORKER_BACKEND=native_hermes`, `HSM_CONSOLE_CODE_AGENT=native_hermes`, `HSM_EXECUTOR=0`, `HSM_CLAUDE_HARNESS=0`, and `HSM_OPENCODE_ESCALATION=0`.
- Changed `scripts/company-os-up.sh` default execution label to `native`, preserved `claude` and OpenRouter as explicit opt-ins, and printed the worker backend in the startup banner.
- Updated harness defaults so the unified harness does not start Claude/Ax sidecars unless explicitly requested.
- Updated console backend default and runtime label copy to describe the native ReAct worker instead of presenting the historical backend token as an external runtime.
- Updated Company OS launch/harness/integration/operator docs to state the one-command local path and optional sidecars.

### Verification Evidence

- `bash -n scripts/company-os-up.sh scripts/company-os-harness.sh scripts/lib/company-os-unified-harness.sh` passed.
- `bash scripts/company-os-harness.sh profile` printed `execute-worker (native_hermes)`, `chat model: ollama / openai/gpt-oss-120b:free`, and `ax sidecar: HSM_CLAUDE_HARNESS=0`.
- `cd web/company-console && npx tsc --noEmit` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `git diff ... | rg` security scan over touched diff found no hardcoded secret/shell injection/eval/pickle/SQL-formatting matches.
- Focused wording scan found no remaining "OpenRouter default" or `rlm_repl` default claims in the launch/operator/harness docs touched for this task; remaining `rlm_repl` and sidecar references are documented as opt-in.

### Review

- **Would a staff engineer approve this?** Yes for the startup/defaults slice: the one-command path is local Ollama + HSM-II native ReAct, while Claude/Ax, executor/RLM, OpenCode, and OpenRouter stay explicit opt-ins.
- **If not, what still needs improvement?** A full live `bash scripts/company-os-up.sh` was not run here because it starts long-lived services and may require local Docker/Ollama state; run it from the repo root after `bash scripts/ollama-pull-chat-model.sh` to exercise the complete stack.

## Current Task

### Task

- **Request:** Fix connector token exposure, DB preview SSRF/data-exfil gate, dictation STT provider selection, runtime artifact ignores, and add SkillOpt/SkillClaw adaptation.
- **Owner:** Codex
- **Start time:** 2026-06-02T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: fix the three review findings plus commit-safety ignores, then add a scoped SkillOpt/SkillClaw adaptation that fits this repo's skill/tool optimization layer.
Risk 1: some findings were partly fixed in the prior BaseLayer slice -> if this happens: verify current code and only patch remaining gaps.
Risk 2: SkillOpt/SkillClaw scope is broad or research-heavy -> if this happens: implement a small local contract/doc/skill hook rather than vendoring external code.
Risk 3: ignore-file changes could hide source artifacts -> if this happens: ignore only runtime/debug paths named in the finding, not broad directories.
Abort if: fixing requires deleting artifacts, connecting to live databases, or using secrets.

### Plan

- [x] 1) Verify current state of review findings.
- [x] 2) Review SkillOpt and SkillClaw upstream for adaptable concepts.
- [x] 3) Patch security/config/unused-provider issues.
- [x] 4) Add scoped SkillOpt/SkillClaw adaptation.
- [x] 5) Run focused verification.

### Changes

- Confirmed connector account redaction is active: `list_connector_accounts` and `put_connector_account` return `public_connector_account`, which redacts token-shaped `auth_state` fields and exposes `has_auth_state`/`access_token_hint` instead of raw secrets.
- Gated DB intelligence preview with `HSM_DB_INTELLIGENCE_PREVIEW_ENABLED=1`.
- Added DB host allowlist enforcement via `HSM_DB_INTELLIGENCE_ALLOWED_HOSTS`, with explicit escape hatch `HSM_DB_INTELLIGENCE_ALLOW_ANY_HOST=1`.
- Disabled sample rows by default unless `HSM_DB_INTELLIGENCE_SAMPLE_ROWS_ENABLED=1`.
- Wired `readDictationSttProvider()` into `processOperatorDictation`; `browser`/`none` no longer silently fall through to Groq server STT.
- Added `.gitignore` entries for `/.npm/` and `/memory/task_trail.jsonl`.
- Added `skills/skillopt-skillclaw/SKILL.md` and linked it from the trace-to-skill contract.

### Verification Evidence

- `npx tsc --noEmit` in `web/company-console` passed.
- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/cargo-reliable.sh test db_preview_access --lib` passed 2/2.
- `bash scripts/cargo-reliable.sh test connectors::tests --lib` passed 4/4 matching tests.
- `bash scripts/cargo-reliable.sh test -p hyper-stigmergy --test company_os_routes` passed 46/46.
- `env HSMII_HOME=/Users/cno/hyper-stigmergic-morphogenesisII cargo run --bin hsm_skills -- list` showed `skillopt-skillclaw`.
- `npm test` in `web/company-console` passed 48/48 non-live tests, with 16 existing live tests skipped by env gating.
- `git status --short .npm memory .gitignore ...` no longer lists `.npm/` or `memory/task_trail.jsonl`; only `.gitignore` itself is modified.

### Review

- **Would a staff engineer approve this?** Yes: the token exposure is closed, DB preview is default-deny and allowlist-gated, dictation provider selection now changes behavior, commit-unsafe runtime files are ignored, and SkillOpt/SkillClaw are adapted through the existing governed trace-to-skill lane.
- **If not, what still needs improvement?** Live DB preview and Groq audio checks were not run because they require real external credentials/URLs; the local behavior is covered by compile, unit, route, and type checks.

## Current Task

### Task

- **Request:** Implement Lasdw6/BaseLayer and verify latest paperclipai/paperclip updates for missing workspace pieces.
- **Owner:** Codex
- **Start time:** 2026-06-02T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: compare BaseLayer plus latest Paperclip against this workspace, implement the missing high-value pieces with tests or clear verification.
Risk 1: upstream repos have broad/ambiguous scope -> if this happens: narrow to concrete features that map to existing Company OS/Paperclip integration paths.
Risk 2: network/source access is incomplete -> if this happens: use GitHub web sources first, then request shell network only if cloning is necessary.
Risk 3: large existing worktree may include user changes -> if this happens: keep edits scoped, never revert unrelated files, and call out any overlap before touching it.
Abort if: implementing requires secrets, destructive migration rollback, or external deployment.

### Plan

- [x] 1) Inspect current Paperclip/BaseLayer-related workspace code and docs.
- [x] 2) Review latest upstream BaseLayer and Paperclip changes.
- [x] 3) Map missing features to existing Company OS surfaces.
- [x] 4) Implement scoped missing pieces.
- [x] 5) Run focused verification and record evidence.

### Upstream Evidence

- **BaseLayer:** reviewed `Lasdw6/BaseLayer` README and provider API scaffold. Relevant current contract: `/v1` provider routes for health, hosts, stats, sessions create/list/get/delete/activity; API-key auth; idempotency keys for create/delete; runtimeProfile/region scheduling; provider-owned metadata; public `/v1`-only safety mode.
- **Paperclip latest:** reviewed `paperclipai/paperclip` latest release `v2026.525.0` (released 2026-05-25). Relevant deltas: Modal sandbox-provider plugin, workspace diff plugin, routine-scoped secret metadata, Local Cloud Upstream sync, ACPX-Claude diagnostics, scoped permissions, secret binding picker, cheap recovery fencing, worktree init fix, MCP server direction.

### Changes

- Added `baselayer_browser` to the Company OS connector catalog (`provider_key=baselayer`, category `browser`, native runtime `provider_api`).
- Added native worker tool `baselayer_browser_session` for BaseLayer `/v1` health/hosts/stats/list/create/get/delete/activity.
- Registered the BaseLayer tool in the native tool registry.
- Redacted token-shaped `connector_accounts.auth_state` values from account list/create responses while preserving safe hints/metadata.
- Updated the Connectors console defaults to BaseLayer-shaped account metadata and surfaced the BaseLayer worker tool on its catalog card.
- Documented BaseLayer operator usage and the Paperclip 2026-05-25 delta/gap ledger.

### Verification Evidence

- `bash scripts/cargo-reliable.sh check -p hyper-stigmergy` passed.
- `bash scripts/cargo-reliable.sh test connectors::tests --lib` passed 4/4 matching tests, including the new BaseLayer catalog and auth redaction tests.
- `bash scripts/cargo-reliable.sh test -p hyper-stigmergy --test company_os_routes` passed 46/46.
- `npx tsc --noEmit` in `web/company-console` passed.
- `npm test` in `web/company-console` passed 48/48 non-live tests, 16 live tests skipped by existing env gating.

### Review

- **Would a staff engineer approve this?** Yes as a scoped integration slice: BaseLayer is available as a connector and native tool without vendoring its Docker/Firecracker runtime, and the Paperclip-latest gap ledger records what remains.
- **If not, what still needs improvement?** Live BaseLayer smoke requires a running BaseLayer control plane/node-agent. Next practical check: set `HSM_BASELAYER_API_URL`/`HSM_BASELAYER_API_KEY`, call `baselayer_browser_session` with `action=health`, then run create/get/activity/delete with an idempotency key.

## Current Task

### Task

- **Request:** Implement a Nemotron-Labs-Diffusion SGLang provider lane for Company OS agent-chat.
- **Owner:** Codex
- **Start time:** 2026-05-29T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: add the Nemotron/SGLang provider lane, config, smoke wrappers, runtime badge metadata, and focused tests/docs so the repo has a runnable first spike.
Risk 1: existing provider code assumes only OpenRouter/Ollama -> if this happens: introduce a minimal OpenAI-compatible abstraction instead of scattering provider checks.
Risk 2: launching SGLang depends on GPU/Docker/network not available here -> if this happens: make scripts dry-run/diagnostic friendly and verify static behavior locally.
Risk 3: tests depend on package manager state or unavailable deps -> if this happens: run the narrowest available checks and report anything blocked with the exact command.
Abort if: the existing agent-chat path has a conflicting local redesign that would make provider edits unsafe without user direction.

### Plan

- [x] 1) Add failing provider/runtime tests for `sglang`.
- [x] 2) Implement the OpenAI-compatible Next provider helper and wire chat/stream/temporal routes.
- [x] 3) Add Rust runtime-provider visibility for `sglang`.
- [x] 4) Add Nemotron SGLang env, launch/smoke wrappers, docs, and eval lane notes.
- [x] 5) Run focused verification and record evidence.

### Verification Evidence

- **RED proof:** `node --test web/company-console/scripts/agent-chat-provider.test.mjs` initially failed with missing `agent-chat-provider.mjs`; `bash scripts/cargo-reliable.sh test resolved_chain_respects_env_override_and_filters_missing_keys --lib` initially failed expecting `sglang` but got `ollama`.
- **Provider tests:** `npm --prefix web/company-console run test:provider` passed 4/4.
- **Stream regression:** `npm --prefix web/company-console run test:stream-shaping` passed 8/8.
- **Shell syntax:** `bash -n scripts/nemotron-sglang-up.sh scripts/nemotron-sglang-smoke.sh scripts/nemotron-sglang-eval-matrix.sh` passed.
- **Rust focused test:** `bash scripts/cargo-reliable.sh test resolved_chain_respects_env_override_and_filters_missing_keys --lib` passed 1/1.
- **Frontend build:** `npm --prefix web/company-console run build` passed.
- **Format note:** `cargo fmt --check` is not clean in this workspace because of existing formatting drift across unrelated dirty files; no repo-wide formatting was applied.

### Review

- **Would a staff engineer approve this?** Yes for a first integration lane: provider selection is tested, OpenAI-compatible request shaping is centralized, runtime metadata surfaces `sglang` and decode policy, and scripts/docs give a runnable smoke/eval path.
- **If not, what still needs improvement?** A live SGLang/Nemotron GPU smoke was not run in-session; once the server is up, run `bash scripts/nemotron-sglang-smoke.sh` and then the eval matrix.

## Current Task

### Task

- **Request:** Run the new context-engineering skills over the Company OS harness and see what can be improved.
- **Owner:** Codex
- **Start time:** 2026-05-29T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: run the new context-engineering playbooks as an audit over the Company OS harness and land the smallest high-confidence improvements verifiable locally.
Risk 1: the audit turns into a vague wishlist -> if this happens: tie every finding to a concrete file, contract, and verification command.
Risk 2: a tempting fix needs live Company OS services or credentials -> if this happens: capture it as a follow-up and keep this pass to static/testable changes.
Risk 3: accidentally churn unrelated dirty files -> if this happens: restrict edits to the skill/audit trail or one clearly connected harness file.
Abort if: the next useful step requires destructive state changes or killing unrelated local services.

### Plan

- [x] 1) Load the four context-engineering playbooks.
- [x] 2) Audit harness, context, and tool contracts for quick wins.
- [x] 3) Implement the smallest verified improvements.
- [x] 4) Run focused verification and record findings.

### Findings

- **Harness/tool event parity:** Rust and most Claude-style paths use `tool_complete`, while some Company harness paths emit or expected `tool_completion`. This could hide tool completions or undercount tool evidence in stream policy, operator events, extracted harness scoring, and meta-harness scoring.
- **Context degradation fallback:** `rlm_repl` had a conservative reasoning-preamble stripper covered by tests, but the no-`DONE:` fallback did not use it. If fallback output ever leaked to the operator, analysis-style leading lines could survive.
- **Next candidates:** add activation fixtures for `context-engineering/*` skill selection; document `tool_complete` as canonical with `tool_completion` as accepted legacy alias; run a live agent-chat smoke to verify aliases on real NDJSON.
- **Scorer error path:** `evaluate_turn.py`'s exception handler referenced an undefined backend helper, which would obscure the real exception if the script crashed.

### Changes

- Normalized `tool_complete`, `tool_completion`, and `tool_end` aliases in:
  - `web/company-console/app/lib/agent-chat-stream-policy.mjs`
  - `web/company-console/app/lib/agent-chat-company-harness.ts`
  - `web/company-console/app/lib/agent-chat-stream-server.ts`
  - `web/company-console/app/lib/operator-stream-events.ts`
  - `scripts/meta-harness/evaluate_turn.py`
  - `services/agent-chat-harness/src/runner.ts`
- Added alias regression tests in `web/company-console/scripts/agent-chat-stream-shaping.test.mjs` and `scripts/meta-harness/test_evaluate_turn_worker_boundary.py`.
- Wired `src/company_os/rlm_repl.rs` fallback answer extraction through `strip_reasoning_preamble` and added a Rust regression test.
- Fixed the `evaluate_turn.py` exception payload to call `_meta_harness_execute_backend()`.

### Verification Evidence

- `npm --prefix web/company-console run test:stream-shaping` passed 8/8.
- `PYTHONPYCACHEPREFIX=/private/tmp/hsm-meta-pyc python3 -m unittest scripts/meta-harness/test_evaluate_turn_worker_boundary.py` passed 5/5.
- `PYTHONPYCACHEPREFIX=/private/tmp/hsm-meta-pyc python3 -m py_compile scripts/meta-harness/evaluate_turn.py` passed.
- `npm --prefix web/company-console run build` passed.
- `npm --prefix services/agent-chat-harness run typecheck` passed.
- `bash scripts/cargo-reliable.sh test answer_extraction_tests --lib` passed 9/9.

### Review

- **Would a staff engineer approve this?** Yes as a focused first run of the skills: it found and fixed a concrete event-contract drift plus one operator-answer hardening gap, both with regression coverage.
- **If not, what still needs improvement?** Live smoke remains useful because static tests prove alias handling, not that a real worker stream is currently producing the best event shape.

## Current Task

### Task

- **Request:** Add a selective HSM-adapted context-engineering skill pack for the Company OS harness layer.
- **Owner:** Codex
- **Start time:** 2026-05-29T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: add a small HSM-adapted context-engineering skill pack and align it with existing Company OS harness contracts, with verification evidence.
Risk 1: accidentally vendor raw upstream prose instead of adapted HSM playbooks -> if this happens: stop and rewrite the files around local docs/code references before finalizing.
Risk 2: existing harness code already implements some items differently than assumed -> if this happens: inspect first, then scope edits to docs/skills instead of forcing code churn.
Risk 3: tests or smoke checks require unavailable services -> if this happens: run the nearest local static/check command and report the exact unavailable dependency.
Abort if: a required upstream source or local canonical doc is unavailable and the local contract cannot be verified from repo files.

### Plan

- [x] 1) Read local Agent Skill and harness-contract guidance.
- [x] 2) Verify the harness touchpoints for DONE extraction, mirror sanitization, event grammar, and eval gates.
- [x] 3) Add curated context-engineering playbooks under `skills/context-engineering/`.
- [x] 4) Validate skill catalog compatibility and run focused checks.

### Verification Evidence

- **Skill guidance read:** `skill-creator` and repo `skills/llm-tool-skill-reasoning/SKILL.md`.
- **Harness touchpoints verified:** `src/company_os/rlm_repl.rs` extracts text after the last `DONE:` marker; `web/company-console/app/lib/agent-chat-server.ts` sanitizes worker mirror text and prefers `DONE:`; `scripts/meta-harness/evaluate_turn.py` / `failure_taxonomy.py` score `finalized`, `execution_verified`, `tool_calls`, timeout, and context-loss signals.
- **Playbooks added:** `skills/context-engineering/harness-engineering/SKILL.md`, `context-degradation/SKILL.md`, `context-compression/SKILL.md`, and `tool-design/SKILL.md`.
- **Catalog proof:** `env HSMII_HOME=/Users/cno/hyper-stigmergic-morphogenesisII cargo run --bin hsm_skills -- list` showed all four nested `context-engineering/...` slugs; `show context-engineering/harness-engineering` loaded the body.
- **Parser tests:** `bash scripts/cargo-reliable.sh test skill_markdown --lib` passed 5/5 skill parser tests.
- **Note:** `cargo run --bin hsm_skills ...` emitted an existing `strip_reasoning_preamble` dead-code warning in `src/company_os/rlm_repl.rs`; no skill catalog failure.

### Review

- **Would a staff engineer approve this?** Yes for Phase A doctrine: the pack is selective, HSM-adapted, progressively disclosed, and points at existing harness/code contracts rather than replacing them.
- **If not, what still needs improvement?** Future Phase C can add skill-activation regression fixtures for when these playbooks should load.

## Current Task

### Task

- **Request:** Deeply analyze whether the smolagent/meta-harness/Harbor PMRA path can run Company OS agent-chat capabilities.
- **Owner:** Codex
- **Start time:** 2026-05-23T15:30:00Z
- **Risk level:** medium

### Preflight

Goal: determine whether the PMRA abliterated meta-harness/Harbor path can actually launch and exercise Company OS agent-chat capabilities end to end, with concrete gaps and verification steps.
Risk 1: harness docs drift from scripts/code -> if this happens: inspect the actual scripts/configs and treat docs as secondary.
Risk 2: "all capability" is too broad to prove in one sweep -> if this happens: map capabilities into testable buckets and identify missing coverage explicitly.
Risk 3: running the full Harbor/Company OS stack may require services/network/credentials -> if this happens: run static/smoke checks first, then name the blocked command or approval needed.
Abort if: a destructive or credential-consuming action is required before a read-only capability map exists.

### Plan

- [x] 1) Map docs and scripts for PMRA, smol-code, meta-harness, Harbor, and Company OS agent-chat.
- [x] 2) Compare canonical entrypoints to actual environment/model wiring.
- [x] 3) Run safe static checks and bounded live verification.
- [x] 4) Record whether the current PMRA path proves capability coverage.

### Verification Evidence

- **Static checks:** `PYTHONPYCACHEPREFIX=/private/tmp/hsm-meta-pyc python3 -m py_compile ...` passed for meta-harness scripts; `python3 -m unittest scripts/meta-harness/test_evaluate_turn_worker_boundary.py scripts/meta-harness/test_company_os_refiner_pass.py scripts/meta-harness/test_company_os_overlay_from_delta.py scripts/meta-harness/test_flash_evolve_eval.py` passed 9 tests.
- **Model/runtime:** `ollama list` shows `huihui-qwen35-4b-pmra:latest`; `bash scripts/company-os-harness.sh profile` prints PMRA Ollama with `HSM_META_HARNESS_EXECUTE=smol_code`, `backend=native_hermes`, embed/rerank disabled.
- **Bug fixed:** `scripts/harbor-ollama.sh` and `scripts/run-meta-harness-ollama-8.sh` now accept Ollama's implicit `:latest` suffix when checking the PMRA tag, matching `scripts/company-os-up.sh`.
- **Fresh Harbor PMRA run:** `HARBOR_JOB_NAME=hsm-pmra-verdict-check-20260523 bash scripts/harbor-ollama.sh eval/harbor-tasks/hsm-verdict-gate` used `ollama/huihui-qwen35-4b-pmra` but failed with `AgentTimeoutError`, mean `0.0`, no `/app/verdict.txt`; trajectory shows invalid/missing JSON command batches.
- **Fresh Company OS smoke:** `MH_MIN_MEAN_SCORE=0 MH_MIN_FINALIZE_RATE=0 bash scripts/company-os-harness.sh smoke` brought Company OS up and confirmed runtime `provider=ollama model=huihui-qwen35-4b-pmra`, but candidate `iter00_154951` scored mean `0.133`, finalize rate `0.0`, mean tool calls `0.0`; two tasks errored before NDJSON and the one NDJSON had repeated `EXEC_ERROR: invalid syntax`.
- **Fresh exact-GGUF pull:** `ollama pull hf.co/Asystemoffields/Huihui-Qwen3.5-4B-Abliterated-PMRA-GGUF:latest` downloaded blob `0d7fff15074b8146c37ce3d74adb7d377bb6c686b543840da468c1b683baeb03`; `shasum -a 256` matched the expected artifact SHA for `huihui_qwen35_4b_abliterated_pmra_calib_weight_blend.gguf`. The pull script now falls back to this manifest+alias path because direct `ollama create` from the filename Modelfile fails under Ollama 0.24 with `invalid model name`.
- **Fresh native agent-chat meta-harness:** `MH_MIN_MEAN_SCORE=0 MH_MIN_FINALIZE_RATE=0 bash scripts/company-os-harness.sh smoke-react` confirmed `execute=agent_chat backend=native_hermes` with PMRA. Candidate `iter00_164550` wrote `results/eng_repo_intel.ndjson`: it reached `skill_dispatch` for `repo-intel`, then `No worker tool activity observed within telemetry window`; persisted worker reply says `worker timed out after 300s`, `tool_calls=0`, `finalized=false`. Remaining smoke was stopped after preserving this failed native artifact.
- **Fresh Harbor after exact pull:** `HARBOR_JOB_NAME=hsm-pmra-after-fresh-pull-20260523 bash scripts/harbor-ollama.sh eval/harbor-tasks/hsm-verdict-gate` used `ollama/huihui-qwen35-4b-pmra` and failed with mean `0.0`, `AgentTimeoutError`, no `/app/verdict.txt`; trajectory shows the model returned no valid JSON command batch.

### Review

- **Would a staff engineer approve this?** No for claiming PMRA can run full Company OS agent-chat capabilities. Yes for the harness evidence: services launch, model wiring is now correctly PMRA, and failures are captured as artifacts.
- **If not, what still needs improvement?** Add PMRA-specific structured-output/tool-call adaptation or route capability evals through a model/agent wrapper that reliably emits JSON/Python before using Harbor/meta-harness as a promotion gate.

## Current Task

### Task

- **Request:** Run the Company OS meta-harness, informed by Stanford IRIS / Superagentic meta-harness references.
- **Owner:** Codex
- **Start time:** 2026-05-22T23:35:00Z
- **Risk level:** medium

### Preflight

Goal: run the local Company OS meta-harness end to end and produce artifact evidence for the result.
Risk 1: local Company OS services are down -> if this happens: start the documented stack and verify health before running.
Risk 2: external meta-harness repos imply a different runner -> if this happens: inspect references and map only relevant concepts to local scripts.
Risk 3: run stalls before artifacts -> if this happens: capture partial artifacts and run status instead of waiting indefinitely.
Abort if: the harness requires destructive state changes, paid external services, or killing unrelated user processes.

### Plan

- [x] 1) Inspect linked meta-harness references and local run docs.
- [x] 2) Verify or start Company OS services.
- [x] 3) Run the local meta-harness with bounded settings.
- [x] 4) Inspect result artifacts and summarize evidence.

### Verification Evidence

- **References:** Stanford IRIS `meta-harness` and Superagentic `metaharness` were treated as conceptual references for optimizing the harness around a model; the local Company OS `scripts/meta-harness` runner was used for execution.
- **Services:** Company Console `http://127.0.0.1:3050/api/agent-chat-runtime` reported `qwen3.5:4b`; Company OS `http://127.0.0.1:3847/api/company/health` reported Postgres OK.
- **Command run:** `env NEXT_URL=http://127.0.0.1:3050 HSM_URL=http://127.0.0.1:3847 HSM_OPERATOR_WORKER_TIMEOUT_SEC=300 HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS=360000 HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS=900000 HSM_META_HARNESS_PENDING_WORKER_WAIT_MS=360000 HSM_META_HARNESS_FORCE_WORKER=1 python3 scripts/meta-harness/meta_harness.py --pack docs/company-os/examples/company-eval-pack.example.yaml --candidate-id iter_meta_refs_20260522T2335Z --min-mean-score 0 --min-finalize-rate 0`
- **Artifacts:** `/Users/cno/.hsm/meta-harness/candidates/iter_meta_refs_20260522T2335Z/` contains `summary.json`, `results.json`, `failure_taxonomy.json`, three `results/*.ndjson`, and three refiner delta JSON files.
- **Result:** mean score `0.087`, finalize rate `0.0`, error rate `1.0`, mean latency `304.83s`, mean tool calls `0.0`.
- **Root signal:** each NDJSON shows force-worker routing succeeded, then persisted worker observation ended with `worker timed out after 300s` and `tool_calls=0`. The harness completed and wrote artifacts; the worker loop did not perform the required tools.
- **Classifier guardrail:** updated the meta-harness scoring taxonomy so explicit `worker timed out after ...` is classified as `TIMEOUT_INFRA` on future/replayed scoring, not plain `TOOL_INACTION`. Verified with `python3 -m unittest scripts/meta-harness/test_evaluate_turn_worker_boundary.py` and `py_compile`.

### Review

- **Would a staff engineer approve this?** Yes for executing the harness and preserving artifacts; no for product readiness, because the 4B worker loop still times out before acting.
- **If not, what still needs improvement?** Fix the native worker loop / local Ollama path so it emits tool calls or fails fast instead of consuming the full 300s worker deadline.

## Current Task

### Task

- **Request:** Eliminate the avoidable Company OS worker telemetry timeout; worker dispatch should not time out before the worker's own deadline.
- **Owner:** Codex
- **Start time:** 2026-05-22T23:20:00Z
- **Risk level:** medium

### Preflight

Goal: align Company Console telemetry waits with the execute-worker timeout so slow local 4B worker runs can reach terminal status before the web layer gives up.
Risk 1: treat timeout classification as the fix -> if this happens: trace Rust worker timeout vs Next telemetry timeout and patch the earlier deadline.
Risk 2: make routes wait indefinitely -> if this happens: cap waits at the configured max and preserve terminal error reporting.
Risk 3: break hosted route/runtime limits -> if this happens: keep defaults bounded and verify Next build.
Abort if: live verification requires killing unrelated user processes or deleting Company OS state.

### Plan

- [x] 1) Trace worker timeout and web telemetry timeout defaults.
- [x] 2) Patch JSON and NDJSON routes to derive telemetry wait from worker timeout.
- [x] 3) Keep timeout error metadata as a guardrail, not the primary path.
- [x] 4) Run focused tests and build.

### Verification Evidence

- **Root cause:** Rust `execute-worker` defaults to `HSM_OPERATOR_WORKER_TIMEOUT_SEC=300`, while Company Console routes defaulted `HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS=120000`. The web layer could give up at 120s before the worker reached its own 300s deadline.
- **Fix:** Both `agent-chat-reply` JSON and NDJSON stream routes now default telemetry wait to `worker_timeout + 60s`, capped at 900s and still overrideable with `HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS` / `HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS`.
- **Commands run:** `npm --prefix web/company-console run test:agent-chat`; `npm --prefix web/company-console run test:stream-shaping`; `PYTHONPYCACHEPREFIX=/private/tmp/hsm-meta-pyc python3 -m unittest scripts/meta-harness/test_evaluate_turn_worker_boundary.py`; `npm --prefix web/company-console run build`.
- **Live status:** local `127.0.0.1:3050` and `127.0.0.1:3847` were down before this patch, so no fresh live turn was claimed.

### Review

- **Would a staff engineer approve this?** Yes: it fixes the earlier deadline that caused false telemetry timeout before worker completion.
- **If not, what still needs improvement?** Fresh live meta-harness rerun once Company OS services are started.

## Current Task

### Task

- **Request:** Fix or run the live Company OS meta-harness after worker-dispatch runs stayed `running` and no NDJSON artifacts were produced.
- **Owner:** Codex
- **Start time:** 2026-05-22T22:45:18Z
- **Risk level:** medium

### Preflight

Goal: fix the live Company OS meta-harness completion boundary so worker-dispatch runs close in a state `evaluate_turn.py` can observe, then rerun a live smoke to produce NDJSON evidence.
Risk 1: the stuck state is caused by a long-running worker loop rather than polling logic -> if this happens: inspect run/task status APIs and add a bounded timeout/failure artifact path before touching execution semantics.
Risk 2: status fields differ between `agent_runs`, task `run`, and stream `done` payloads -> if this happens: normalize the smallest shared terminal contract in the observer/scorer.
Risk 3: fixing the harness masks a real runtime failure -> if this happens: preserve explicit error/pending evidence in NDJSON instead of marking completion optimistically.
Abort if: the fix would require deleting live Company OS state or killing unrelated user processes.

### Plan

- [x] 1) Inspect live harness and worker completion code paths.
- [x] 2) Identify why verified worker runs remain running.
- [x] 3) Patch minimal completion/observation contract.
- [x] 4) Run targeted tests and live smoke.
- [x] 5) Record evidence and remaining failure mode.

### Verification Evidence

- **Root cause:** `dispatchSkillToWorker` marked `meta.execution_verified=true` as soon as worker evidence was observed, before a terminal task/run status existed. If the telemetry window expired before the task snapshot reached `success`/`error`, meta-harness-forced dispatches could remain `running`, so `evaluate_turn.py` waited without a turn artifact.
- **Fix:** Worker evidence now only moves `execution_mode` to `worker`; `execution_verified` stays false until terminal finalization. Meta-harness-forced stream/JSON dispatches opt into terminal telemetry timeout, which patches the worker-dispatch run to `status=error`, `finished_at=true`, `execution_verified=false`, `telemetry_timeout=true`, and emits an NDJSON `type:error`.
- **Auth fix:** `scripts/meta-harness/evaluate_turn.py` now attaches `Authorization: Bearer $OPERATOR_SECRET` (or `$HSM_OPERATOR_SECRET`) when present, so it can hit production-mode Company Console routes as well as dev-open routes.
- **Commands run:** `npm --prefix web/company-console run test:agent-chat`; `npm --prefix web/company-console run test:stream-shaping`; `npm --prefix web/company-console run build`; `PYTHONPYCACHEPREFIX=/private/tmp/hsm-meta-pyc python3 -m py_compile scripts/meta-harness/evaluate_turn.py`; authenticated live `evaluate_turn.py` against built Company Console on `127.0.0.1:3051`; authenticated live eval-pack run against built Company Console on `127.0.0.1:3051`.
- **Live direct evidence:** `/private/tmp/hsm-evaluate-turn-debug.ndjson` was written with runtime/config, router phase, worker phase, and a terminal error line for run `e6d86dbf-1509-4038-82a4-4c088acaf59d`. The persisted worker-dispatch run had `status=error`, `finished_at=2026-05-22 22:38:15.038703+00`, `execution_verified=false`, and `telemetry_timeout=true`.
- **Live pack evidence:** Candidate `/Users/cno/.hsm/meta-harness/candidates/iter_pack_fix_verify_20260522c` contains `results.json`, `summary.json`, three `results/*.ndjson` files, `failure_taxonomy.json`, and three refiner delta artifacts. It completed with mean score `0.035`, finalize rate `0.0`, error rate `1.0`, dominant failure `TOOL_INACTION`, and no hang.
- **Remaining product failure:** The harness now completes truthfully, but the local Ollama worker path still fails the eval-pack tasks because the worker dispatch does not surface successful tool calls/final answers in time. Next fix should target worker tool execution/permissions/prompting, not the meta-harness completion contract.

### Review

- **Would a staff engineer approve this?** Yes for fixing the stuck meta-harness boundary and preserving honest failure evidence; no for overall agent quality because `TOOL_INACTION` remains.
- **If not, what still needs improvement?** Make forced worker dispatch actually execute the expected Company OS tools and finalize, especially `company_task_create`, `company_memory_search`, and `validate-delivery`.

## Current Task

### Task

- **Request:** Run the Company OS meta-harness and Harbor verification path, and prove Harbor is actually being used correctly.
- **Owner:** Codex
- **Start time:** 2026-05-22T21:12:44Z
- **Risk level:** medium

### Preflight

Goal: run the live Company OS meta-harness plus Harbor `hsm-verdict-gate`, then verify artifacts prove both harness paths worked end to end.
Risk 1: Harbor or required services are not running -> if this happens: inspect launch docs/scripts and start the minimum local stack needed.
Risk 2: the commands pass without truly exercising Harbor -> if this happens: inspect Harbor job summary/trajectory/reward artifacts and rerun with explicit job naming.
Risk 3: build/test failures are environment-specific -> if this happens: use repo wrappers and capture exact failing command/log evidence.
Abort if: a command would require destructive changes or external paid/network resources without an existing approved path.

### Plan

- [x] 1) Inspect the meta-harness and Harbor wrappers/docs for the canonical run path.
- [x] 2) Check local prerequisites: Company OS URLs, Ollama model, Docker, and Harbor CLI.
- [x] 3) Run the combined `scripts/run-meta-harness-then-harbor-ollama.sh` path or the equivalent split commands with explicit logs.
- [x] 4) Inspect meta-harness artifacts for result, NDJSON, and refiner output evidence.
- [x] 5) Inspect Harbor job artifacts for task path, agent/model, trajectory, verifier reward, and summary evidence.
- [x] 6) Record the verification result and any follow-up fixes.

### Verification Evidence

- **Commands run:** `sed`/`rg` reads of meta-harness and Harbor docs/scripts; localhost readiness checks for `http://127.0.0.1:3050/` and `http://127.0.0.1:3847/api/company/health`; `ollama list`; `docker info`; `command -v harbor`; `bash scripts/company-os-up.sh`; `LOG=/tmp/hsm-meta-harness-then-harbor-20260522T2115Z.log HARBOR_JOB_NAME=hsm-harbor-verify-20260522T2115Z bash scripts/run-meta-harness-then-harbor-ollama.sh`; recent Company OS agent-run inspection; `HARBOR_JOB_NAME=hsm-harbor-verify-20260522T2125Z bash scripts/harbor-ollama.sh eval/harbor-tasks/hsm-verdict-gate`; `jq`/`cat` inspection of Harbor job artifacts; `python3 scripts/meta-harness/meta_harness.py --pack docs/company-os/examples/company-eval-pack.example.yaml --candidate-id iter_pack_verify_20260522T2212Z --min-mean-score -1 --min-finalize-rate -1`; `python3 scripts/meta-harness/test_company_os_refiner_pass.py`; `python3 scripts/meta-harness/test_flash_evolve_eval.py`; `python3 scripts/meta-harness/test_company_os_overlay_from_delta.py`.
- **Readiness:** Company OS API health reported Postgres OK and Ollama worker runtime (`qwen3.5:4b`); Next served the Company Console; Docker was healthy with Colima; Harbor CLI resolved at `/Users/cno/.local/bin/harbor`; Ollama had `qwen3.5:4b` and `qwen3-embedding:0.6b`.
- **Meta-harness live result:** The full combined wrapper started candidate `iter00_211437` but did not produce a first-turn NDJSON artifact under `/Users/cno/.hsm/meta-harness/candidates/iter00_211437/results/` before being interrupted. Company OS agent-runs showed the top-level `hsm` run moved to `error` while the associated `worker-dispatch` run stayed `running` despite metadata containing `execution_verified: true`.
- **Meta-harness eval-pack retry:** `iter_pack_verify_20260522T2212Z` loaded 3 declarative tasks and created live Company OS run records, but again wrote no turn artifact before interruption; the associated worker-dispatch-chat run remained `running`.
- **Meta-harness offline checks:** Refiner pass, FlashEvolve bounded eval, and overlay-from-delta tests all passed.
- **Harbor result:** Harbor job `jobs/hsm-harbor-verify-20260522T2125Z` completed 1/1 trials with mean reward `1.000`, `n_errors = 0`, agent `terminus-2`, model `ollama/qwen3.5:4b`, Docker environment, and task path `eval/harbor-tasks/hsm-verdict-gate`.
- **Harbor artifact proof:** `jobs/hsm-harbor-verify-20260522T2125Z/hsm-verdict-gate__8Gd87gQ/result.json` recorded verifier reward `1.0`, agent provider `ollama`, model `qwen3.5:4b`, task checksum, and timing; `verifier/reward.txt` contained `1`; `verifier/test-stdout.txt` showed 4 pytest tests passed; `agent/trajectory.json` showed the agent read `build_log.txt`, wrote `PASS` to `/app/verdict.txt`, and Harbor dumped the trajectory.

### Review

- **Would a staff engineer approve this?** Harbor usage: yes. Full meta-harness + Company OS worker completion: no.
- **If not, what still needs improvement?** Fix the live worker completion contract so worker-dispatch runs transition from `running` to a terminal status that `evaluate_turn.py` can observe; add a timeout/failure artifact when a turn stalls before NDJSON is written.

## Current Task

### Task

- **Request:** Remediate the thermo-nuclear code quality review for the 31-commit Company OS/Qwen3/Harbor branch.
- **Owner:** Codex
- **Start time:** 2026-05-22T00:00:00Z
- **Risk level:** high

### Preflight

Goal: convert the review's "not approved" findings into a releasable branch with clean module boundaries, runtime-profile URL resolution, and generated artifact hygiene.
Risk 1: existing WIP belongs to another active thread -> if this happens: touch only isolated guardrails and write the structural plan before moving handlers.
Risk 2: `src/company_os/mod.rs` depends on untracked modules -> if this happens: make tracking/module ownership atomic before any route extraction.
Risk 3: runtime URL fixes could regress Harbor or Company OS startup -> if this happens: add host/container profile tests before deleting fallback behavior.
Abort if: a remediation step would bulk-stage, discard, or rewrite user work instead of making reviewed scoped changes.

Latest execution preflight:
Goal: reduce `src/company_os/mod.rs` from god-module status by moving owned route clusters/handlers into child modules while keeping `cargo check --lib` green.
Risk 1: handler moves can break private type/import visibility -> if this happens: make the smallest visibility/import adjustments in the destination module and re-run targeted checks.
Risk 2: existing untracked decomposition files may be required by current WIP -> if this happens: identify exactly which modules `mod.rs` declares and stage nothing; keep all edits atomic in the working tree.
Risk 3: the router surface may depend on local helper functions in `mod.rs` -> if this happens: extract one coherent cluster at a time instead of broad mechanical moves.
Abort if: the working tree contains conflicting user edits inside the same functions I need to move and the intended ownership is ambiguous.

### Plan

- [x] 1) Add git hygiene rules for Harbor/job runtime artifacts (`/jobs/`, `**/trial.log`, `**/agent/sessions/`).
- [x] 2) Make the Company OS module graph releasable: either track all modules referenced by `src/company_os/mod.rs` in the same commit or remove untracked references from the committed surface.
- [x] 3) Break up `src/company_os/mod.rs` until it is below 1k lines and contains no handler bodies: `mod` declarations, `pub use`, bootstrap, and router delegation only.
- [ ] 3b) Split the temporary `src/company_os/http_api.rs` holding module into owned domain route modules (`companies`, `tasks`, `onboarding`, `governance`, `ops`, `agent_chat`) with line budgets below 1k each.
- [ ] 4) Introduce a canonical runtime profile for Ollama/embed URLs (`host` vs `docker`) in Rust plus a thin shell wrapper; delete `host.docker.internal` substring remaps after Harbor and Company OS checks pass.
- [ ] 5) Extract Company OS worker policy out of `src/personal/enhanced_agent.rs` so prompt/tool/completion behavior is applied through one policy boundary.
- [ ] 6) Split `ToolRegistry::execute` into staged preflight, pause/approval, execution, and telemetry phases with focused tests.
- [ ] 7) Create line-budget follow-ups for remaining megafiles: `agent-chat-server.ts`, `agent-chat-stream-server.ts`, `company_memory_hybrid.rs`, `company_os_tools.rs`, and `registry.rs`.

### Verification Evidence

- **Commands run:** `sed -n '1,220p' .gitignore`; `sed -n '1,220p' tasks/todo.md`; `rg -n "jobs/|harbor|trial\\.log|agent/sessions|company_os/mod|1k|thermo|PREFLIGHT" .gitignore tasks/todo.md`; `git ls-files --others --exclude-standard src/company_os src/api/openai_v1.rs src/eval/compounding.rs src/llm/eval_cache.rs src/object_storage.rs src/tools/batch_tools.rs src/worker_intent.rs`; `git add` for the exact module-graph source set; `git diff --cached --check`; `bash scripts/cargo-reliable.sh check --lib`; `wc -l src/company_os/mod.rs src/company_os/http_api.rs`; `rustfmt --edition 2021 src/company_os/mod.rs src/company_os/http_api.rs`; `git diff --check -- src/company_os/mod.rs src/company_os/http_api.rs tasks/todo.md`.
- **Initial result:** review reported branch is not approved because `src/company_os/mod.rs` and six other production files exceed the 1k-line rule, runtime URL handling is fragmented, untracked modules make the WIP unreleasable, and Harbor `jobs/` artifacts were not ignored.
- **Completed in this pass:** added generated artifact ignore rules for Harbor/job output; staged the Company OS module graph atomically (`src/company_os/mod.rs` plus all newly declared child modules and referenced top-level source modules); fixed the Cargo warnings surfaced by the graph check, including awaited `execution_log::append_fire_and_forget` calls in `execution_controller.rs`; moved runtime guard helpers into `src/company_os/runtime_policy.rs`; moved the inline Company OS HTTP router/handlers out of `src/company_os/mod.rs` into `src/company_os/http_api.rs` and re-exported only the internal helper surface used by sibling modules.
- **Verification result:** `src/company_os/mod.rs` is now 156 lines; `src/company_os/http_api.rs` is 11,160 lines and is the next decomposition target. `git diff --check -- src/company_os/mod.rs src/company_os/http_api.rs tasks/todo.md` passed. `bash scripts/cargo-reliable.sh check --lib` passed. Cargo still reports the dependency-only future-incompat notice for `imap-proto v0.10.2`.
- **Risks remaining:** `src/company_os/mod.rs` is no longer the P0 size blocker, but `src/company_os/http_api.rs` is a temporary holding module and must be split into owned domain route modules before the structural review should be considered fully satisfied.

### Review

- **Would a staff engineer approve this?** Not yet for the branch; yes for clearing the `mod.rs` blocker without changing API behavior.
- **If not, what still needs improvement?** Split `http_api.rs` into domain route modules next, then continue with runtime-profile URL resolution and the remaining megafile budgets.

## Current Task

### Task

- **Request:** Promote the large uncommitted Company OS/product worktree into reviewed commits that can land on `main`.
- **Owner:** Codex
- **Start time:** 2026-05-18T00:00:00Z
- **Risk level:** high

### Preflight

Goal: convert the large uncommitted Company OS worktree into reviewed, coherent commits that can safely land on `main`.
Risk 1: unfinished or generated files enter permanent history -> if this happens: stage by subsystem only after inspecting status and diffs.
Risk 2: branch state surprises make the main merge unsafe -> if this happens: stop before merge/push and report exact git state.
Risk 3: credential-handling files contain unsafe values or risky behavior -> if this happens: isolate them into a security-review slice before staging.
Abort if: any step would rewrite history, discard user work, or bulk-stage the entire tree without a reviewed boundary.

### Plan

- [x] 1) Inventory branch state, dirty tracked files, untracked files, and obvious high-risk artifacts.
- [x] 2) Generate a subsystem triage manifest and explicit exclude list.
- [x] 3) Stage and commit reviewed slices.
- [x] 4) Run targeted verification for each committed slice.
- [ ] 5) Merge or fast-forward the reviewed branch into `main` only after commits and verification are complete.

### Verification Evidence

- **Commands run:** `git status --short --branch`; `git diff --stat`; `git diff --name-status`; `git ls-files --others --exclude-standard`; `git rev-list --left-right --count main...HEAD`.
- **Initial result:** working branch is `session/meta-harness-scorer-integrity`; branch is 23 commits ahead of `main` and `main` is 0 commits ahead; dirty tree contains hundreds of tracked and untracked product files.
- **Risk note:** untracked `5000` is a Netscape cookie file and must stay excluded unless a human explicitly clears it.
- **Commits created:** `c8a262e` hygiene guard; `3daaa02` docs/contracts/site; `2c73d02` deployment configs and migrations; `9a91d93` Python meta-harness/refiner; `7a5a9fe` Rust/backend runtime; `4e63204` Company Console UI; `bdc2ea1` services/skills/support tooling.
- **Verification:** `npm --prefix docs-site run build`; Python meta-harness unit tests; `bash scripts/cargo-reliable.sh check --all-targets`; `npm --prefix web/company-console run build`; service TypeScript builds for `services/agent-chat-harness`, `services/claude-harness`, and `services/executor`; targeted shell/Python syntax checks; high-confidence secret scans before each sensitive slice.
- **Remaining exclusions:** `company-os-sdk/` is a separate nested Git repository (`https://github.com/HSM-II/Company-OS.git`) and was not vendored or added as a gitlink; root `package-lock.json` is orphaned without a root `package.json` and remains untracked.

### Review

- **Would a staff engineer approve this?** Yes for turning the product worktree into coherent, verified commits instead of one blind bulk add.
- **If not, what still needs improvement?** Decide whether `company-os-sdk/` should become a proper submodule, a subtree/vendor copy, or stay as an adjacent repo.

## Current Task

### Task

- **Request:** Add a workspace Agent Quality section where companies can put agents, define KPIs, run checks, inspect what happened, and promote only better versions.
- **Owner:** Codex
- **Start time:** 2026-05-16T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: add an Agent Quality workspace section where companies can place agents, define KPIs, run quality checks, inspect outcomes, and understand promotion readiness.
Risk 1: the existing console navigation has a specific pattern -> if this happens: follow the current workspace page/sidebar structure instead of inventing a parallel shell.
Risk 2: backend eval-run APIs may be incomplete -> if this happens: build the UI around existing artifacts/contracts with mockable/sample state and clear integration seams.
Risk 3: the page could become too technical -> if this happens: center the copy and UI on quality packs, KPIs, run stories, and promotion verdicts.
Abort if: adding this requires a live destructive migration or changing production agent behavior rather than adding a UI/product surface.

### Plan

- [x] 1) Inspect workspace shell, existing eval setup, agent queries, and design context.
- [x] 2) Add Agent Quality to workspace navigation and breadcrumbs.
- [x] 3) Add `/workspace/quality` page with agent selection, KPI selection, quality run, run story, raw stream, and promotion verdict.
- [x] 4) Extend `/api/eval-run` so the workspace page can run full selected packs while older flows keep single-turn default.
- [x] 5) Verify production build, local route, and running dev URL.

### Verification Evidence

- **Commands run:** `npx tsc -p web/company-console/tsconfig.json --noEmit`; `npm --prefix web/company-console run build`; `npm --prefix web/company-console run dev`; `curl -I http://127.0.0.1:3050/workspace/quality`.
- **Test results:** Production build passed and includes `/workspace/quality`; local route returned `HTTP/1.1 200 OK`; dev server is running at `http://127.0.0.1:3050`.
- **Behavior delta (before/after):** Before: eval setup existed outside the main workspace and was not framed as a company-facing Agent Quality surface. After: the workspace sidebar includes **Quality**, and `/workspace/quality` lets a company choose agents, choose KPIs, run a quality pack, read a plain-language run story, inspect the raw stream, and see a promotion verdict.
- **Risks remaining:** Standalone `tsc --noEmit` still reports an existing `web/company-console/app/lib/auth.ts` Buffer type issue; `next build` passes. The page runs against the current `/api/eval-run` meta-harness path, so full live KPI results require Company OS and LLM provider availability.

### Review

- **Would a staff engineer approve this?** Yes as the first productized Agent Quality workspace surface using the existing eval-pack/meta-harness path.
- **If not, what still needs improvement?** Add persisted quality-run history, generated `run_story.md`/`quality_report.md`, and a real before/after promotion comparison view.

## Current Task

### Task

- **Request:** Position HSM-II agent observability/evaluation as simpler and more user-friendly than Oracle/Arize-style frameworks while still enterprise credible.
- **Owner:** Codex
- **Start time:** 2026-05-16T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: turn the Oracle-style observability/evaluation idea into an HSM-II product direction that is simpler, friendlier, and enterprise-legible without copying their complexity.
Risk 1: the write-up becomes generic marketing -> if this happens: anchor it to HSM-II's existing eval-pack, trace, scorer, and promotion primitives.
Risk 2: we overpromise beyond implementation -> if this happens: clearly separate "implemented now," "near-term," and "product ambition."
Risk 3: the user-friendly angle gets buried in enterprise terminology -> if this happens: make the operator workflow the center: choose a pack, run, understand, fix, promote.
Abort if: this requires claiming Oracle/Arize-specific features we have not independently implemented or evidenced.

### Plan

- [x] 1) Inspect current eval-pack, enterprise, and operator docs.
- [x] 2) Add a product strategy doc for a friendly enterprise agent quality cockpit.
- [x] 3) Cross-link it from eval-pack and enterprise/open-source docs.
- [x] 4) Add it to docs-site sync manifest.
- [x] 5) Sync docs and verify build.

### Verification Evidence

- **Commands run:** `sed` reads of eval-pack, enterprise, operator, manifest, and task docs; `node docs-site/sync-docs.mjs`; `rg` checks for new doc links; `npm --prefix docs-site run build`.
- **Test results:** Docs sync emitted `agent-quality-observability-product.md` into VitePress and `/llm`; VitePress build passed.
- **Behavior delta (before/after):** Before: HSM-II had the technical eval-pack schema/scoring contract, but no clear product framing for making enterprise agent observability/evaluation easy to understand. After: `docs/company-os/agent-quality-observability-product.md` defines the "Agent quality cockpit" layer: quality packs, agent health, run stories, failure explanations, promotion gates, enterprise offer, implementation map, and copy blocks.
- **Risks remaining:** This pass is product/docs. The next implementation slice is generating `run_story.md` / `quality_report.md`, emitting failure tags, and surfacing Agent Health in the Company Console.

### Review

- **Would a staff engineer approve this?** Yes as product direction grounded in existing HSM-II primitives, with a clean split between implemented capability and roadmap.
- **If not, what still needs improvement?** Convert the near-term slice into UI and report-generation tasks with tests.

## Current Task

### Task

- **Request:** Turn the cross-company eval-pack idea into a concrete YAML schema and meta-harness scoring contract.
- **Owner:** Codex
- **Start time:** 2026-05-16T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: produce a concrete eval-pack YAML schema plus a meta-harness scoring contract that fits this repo's existing eval architecture.
Risk 1: existing docs already define overlapping concepts -> if this happens: align names and references instead of inventing a parallel model.
Risk 2: schema becomes too abstract to implement -> if this happens: include a minimal runnable example and explicit field semantics.
Risk 3: repo has task-trail conventions I might miss -> if this happens: inspect `tasks/` first and update the closest existing trail file.
Abort if: an existing incompatible production schema requires code migration rather than documentation/design work.

### Plan

- [x] 1) Inspect existing eval/meta-harness docs and pack loader contracts.
- [x] 2) Add a versioned schema artifact for company eval packs.
- [x] 3) Add a Company OS contract doc with YAML example, scorer semantics, aggregation, frontier, and promotion gates.
- [x] 4) Cross-link the contract from canonical eval/world-model docs and hosted-doc manifest.
- [x] 5) Sync docs and run verification checks.

### Verification Evidence

- **Commands run:** `sed`/`rg` reads of eval docs and meta-harness loader/scorer code; `node -e "JSON.parse(...)"`; `python3 scripts/meta-harness/pack_loader.py docs/company-os/examples/company-eval-pack.example.yaml`; `node docs-site/sync-docs.mjs`; `npm --prefix docs-site run build`.
- **Test results:** JSON schema parsed; example YAML pack loaded successfully through the current loader; docs sync emitted the new `eval-pack-and-scoring-contract` VitePress and `/llm` mirrors; VitePress build passed.
- **Behavior delta (before/after):** Before: per-company eval packs existed only as a thin loader contract and chat concept. After: `schemas/company_eval_pack.v1.json`, `docs/company-os/eval-pack-and-scoring-contract.md`, and `docs/company-os/examples/company-eval-pack.example.yaml` define the versioned pack surface, scorer bindings, score aggregation, Pareto/promotion contract, and failure taxonomy.
- **Risks remaining:** Weighted aggregation, slice metrics, richer hard gates, and failure-tag emission are documented as the next implementation slice; current `meta_harness.py` still computes unweighted aggregate means.

### Review

- **Would a staff engineer approve this?** Yes as the concrete schema and scoring contract layer for making eval packs repeatable across companies.
- **If not, what still needs improvement?** Implement weighted/sliced aggregation in `meta_harness.py` and promote the documented failure taxonomy into `summary.json`.

## Current Task

### Task

- **Request:** Plan the remaining Continual Harness implementation work in a well-structured manner.
- **Owner:** Codex
- **Start time:** 2026-05-13T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: add an implementation roadmap for the remaining Continual Harness pieces: LLM Refiner, approval-gated application, and PRM/teacher/SFT co-learning.
Risk 1: jumping straight to auto-apply destabilizes Company OS -> if this happens: gate implementation through schemas, allowlists, tests, and explicit promotion.
Risk 2: PRM/SFT scope balloons beyond current infrastructure -> if this happens: split it into artifact/schema/runner milestones before training.
Risk 3: plan becomes aspirational instead of executable -> if this happens: tie each milestone to files, APIs, commands, and verification evidence.
Abort if: next step requires live production prompt mutation or model training without a review gate.

### Plan

- [x] 1) Locate existing Company OS planning/capability docs.
- [x] 2) Add a milestone implementation plan for LLM Refiner, applier, promotion, online overlays, and PRM/SFT lane.
- [x] 3) Update capability matrix and docs-site manifest.
- [x] 4) Sync docs and verify VitePress build.

### Verification Evidence

- **Commands run:** `sed`/`ls` reads of Company OS planning docs; `node docs-site/sync-docs.mjs`; `npm --prefix docs-site run build`; targeted `rg` checks for plan/capability entries.
- **Test results:** Docs sync emitted `continual-harness-implementation-plan.md` into both VitePress reference docs and `/llm` mirror; VitePress build passed.
- **Behavior delta (before/after):** Before: remaining Continual Harness work lived only in chat. After: `docs/company-os/continual-harness-implementation-plan.md` defines M1-M5 with files, schemas, safety gates, and verification commands; the runtime capability matrix marks trace-to-delta as partial and LLM Refiner/applier/PRM-SFT as planned.
- **Risks remaining:** This turn added the implementation plan, not M1 code. Next executable slice is `company_os_llm_refiner.py` with schema validation and tests.

### Review

- **Would a staff engineer approve this?** Yes as the roadmap and safety contract for implementing the remaining paper-inspired pieces.
- **If not, what still needs improvement?** Start M1 immediately with a JSON schema and test-first LLM Refiner implementation.

## Current Task

### Task

- **Request:** Implement the Continual Harness-inspired loop in HSM-II Company OS agent-chat.
- **Owner:** Codex
- **Start time:** 2026-05-13T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: implement a safe first Company OS loop where live agent-chat observations become normalized refiner traces and structured improvement candidates.
Risk 1: full paper parity is too large for one patch -> if this happens: ship the smallest end-to-end Company OS trace-to-delta slice and document remaining missing paper pieces.
Risk 2: agent-chat trace schema differs from `turns_hsm.jsonl` -> if this happens: add a normalizer instead of forcing eval schema into live chat.
Risk 3: auto-applying harness edits could destabilize live Company OS -> if this happens: write deltas only and require review/re-test before runtime promotion.
Abort if: the change requires unreviewed live prompt mutation or model fine-tuning in this pass.

### Plan

- [x] 1) Read the Continual Harness paper and identify what full parity requires.
- [x] 2) Add test-first Company OS trace normalization and delta generation.
- [x] 3) Wire agent-chat meta-harness candidate runs to emit refiner artifacts.
- [x] 4) Update docs and hosted `/llm` mirrors with honest implementation status.
- [x] 5) Verify tests, Python syntax, and docs build.

### Verification Evidence

- **Commands run:** Downloaded/read `https://arxiv.org/pdf/2605.09998`; `pdftotext` extraction; `python3 scripts/meta-harness/test_company_os_refiner_pass.py`; `python3 scripts/test_refiner_jsonl_pass.py`; `PYTHONPYCACHEPREFIX=/private/tmp/hsm-company-refiner-pyc python3 -m py_compile ...`; `python3 scripts/meta-harness/company_os_refiner_pass.py .meta-harness/candidates/iter00_082600 --out-dir /private/tmp/company-os-refiner-check --W 0 --F 1`; `node docs-site/sync-docs.mjs`; `npm --prefix docs-site run build`.
- **Test results:** New Company OS refiner tests passed; existing eval refiner tests passed; Python compile passed; VitePress build passed. The refiner pass produced `/private/tmp/company-os-refiner-check/company_os_turns.jsonl` and three `company_os_harness_delta_*.json` files from an existing Company OS meta-harness candidate.
- **Behavior delta (before/after):** Before: Company OS agent-chat could observe and score live turns, but did not emit a Continual Harness-style trace/delta artifact. After: each `meta_harness.py` candidate run writes `refiner/company_os_turns.jsonl` and `refiner/company_os_harness_delta_<n>.json` via `company_os_refiner_pass.py`.
- **Risks remaining:** This is still review-only. It does not run an LLM Refiner, apply online harness edits during a live turn, or perform PRM/teacher/SFT model co-learning.

### Review

- **Would a staff engineer approve this?** Yes as the first safe Company OS implementation slice: live observations now become structured improvement candidates without mutating production behavior.
- **If not, what still needs improvement?** Next step is an approval-gated applier that maps reviewed deltas into prompt policy, skill dispatch, runtime guards, or `llm-context` policy and re-runs the meta-harness.

## Current Task

### Task

- **Request:** Read `docs/HSMII_FIELD_COORDINATION.md` and `docs/company-os/world-model-and-intelligence.md`, then fill the coordination contract so models, harnesses, and systems stay structurally aligned.
- **Owner:** Codex
- **Start time:** 2026-05-13T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: read the field/world-model docs and add an implementation-grounded contract that makes model context, harness artifacts, runtime ledger, and DRI governance mutually legible.
Risk 1: docs describe aspirational architecture not backed by code -> if this happens: mark the gap explicitly and add an implementation map rather than pretending it exists.
Risk 2: relevant surface is spread across docs, scripts, Rust, and web code -> if this happens: trace only coordination/intelligence/harness paths needed for this request.
Risk 3: existing uncommitted work overlaps the same docs -> if this happens: preserve existing content and add narrowly scoped sections.
Abort if: alignment requires a large runtime migration rather than documentation/contract clarification and small wiring fixes.

### Plan

- [x] 1) Read the field coordination, world-model, DRI alignment, and eval/meta-harness docs.
- [x] 2) Trace the implemented code/database/UI surfaces for `llm-context`, memory, DRIs, capabilities, governance, and eval artifacts.
- [x] 3) Patch the docs and docs-site manifest so the contract is visible to agents and hosted LLM fetches.
- [x] 4) Verify markdown/sync/build shape and record evidence.

### Verification Evidence

- **Commands run:** `sed` reads for `docs/HSMII_FIELD_COORDINATION.md`, `docs/company-os/world-model-and-intelligence.md`, `docs/company-os/intelligence-layer-dri-alignment.md`, and `docs/EVAL_AND_META_HARNESS.md`; `rg` trace over `llm-context`, `capability_refs`, DRIs, governance, memory, and harness artifacts; `node docs-site/sync-docs.mjs`; `npm --prefix docs-site run build`; targeted `rg`/`ls` checks for generated docs routes.
- **Test results:** VitePress build passed. Docs sync emitted `docs-site/guide/reference/hsmii-field-coordination.md`, `docs-site/public/llm/HSMII_FIELD_COORDINATION.md`, `docs-site/guide/reference/intelligence-layer-dri-alignment.md`, and `docs-site/public/llm/intelligence-layer-dri-alignment.md`.
- **Behavior delta (before/after):** Before: the repo had the core architecture scattered across field, world-model, DRI, and eval docs, but no compact contract tying live model context, runtime ledger, external intelligence, eval artifacts, refiner deltas, and human/DRI gates together. After: `HSMII_FIELD_COORDINATION` defines the cross-component contract and ratchet gates; `world-model-and-intelligence` defines the implemented alignment contract, promotion ladder, and red flags; docs-site mirrors expose both docs to hosted handbook and LLM fetch paths.
- **Risks remaining:** This is architecture/documentation hardening, not a runtime migration. Any future attempt to make eval `best_config.json` affect live agents still needs an explicit runtime mapping and tests.

### Review

- **Would a staff engineer approve this?** Yes for clarifying the implemented system boundary and making it fetchable by models/harness operators.
- **If not, what still needs improvement?** Add a small automated documentation check that asserts the manifest continues to include the field coordination and DRI alignment docs.

## Active Task

### Task

- **Request:** Fix confirmed follow-ups from Sentinel probe: production build blockers, Sentinel telemetry semantics, and strict-mode shared rate-limit path.
- **Owner:** Codex
- **Start time:** 2026-05-13T01:38:00Z
- **Risk level:** medium

### Plan

- [x] 1) Replace dynamic Next route config that blocked production build
- [x] 2) Remove Google Fonts build-time network dependency
- [x] 3) Relabel Sentinel chat telemetry as server-side tool evidence
- [x] 4) Add implemented Upstash REST shared rate-limit path for strict mode
- [x] 5) Verify build, typecheck, and direct/stream Sentinel command shape

### Verification Evidence

- **Commands run:** `npm run build`; `npx tsc -p tsconfig.json --noEmit`; local strict-mode `npm run dev`; local mock Sentinel `node -e ...`; direct and streaming `curl` probes for `sentinel reputation hsm-ii`; `kill 87710 88509`.
- **Test results:** Production Next build passed; standalone TypeScript check passed after build-generated `.next/types` settled; direct agent-chat returned `execution_mode:"server_tool"`, `tool_evidence:true`, `tool_name:"sentinel_reputation"`; streaming NDJSON emitted `phase: sentinel_reputation` then finalized `done` with the same server-tool telemetry.
- **Behavior delta (before/after):** Before: production build failed on dynamic `maxDuration` exports and Google Fonts egress; Sentinel chat telemetry claimed worker evidence; strict-mode rate-limit warning had no implemented shared-store path. After: build passes, fonts are system-local, Sentinel reputation is labeled as server-tool evidence, and strict mode uses Upstash Redis REST when configured while keeping in-process fallback for local single-process use.
- **Risks remaining:** A plain `REDIS_URL` is not used directly by the Next runtime limiter; production should set `UPSTASH_REDIS_REST_URL` and `UPSTASH_REDIS_REST_TOKEN` for shared strict-mode rate limiting.

### Review

- **Would a staff engineer approve this?** Yes for the confirmed probe follow-ups.
- **If not, what still needs improvement?** Add an integration test around the Upstash path with a fake REST server or a real CI secret-backed Upstash instance.

## Current Task

### Task

- **Request:** Fix `scripts/refiner-hsm-eval-smoke.sh` so it only runs when an LLM provider is actually reachable.
- **Owner:** Codex
- **Start time:** 2026-05-13T00:00:00Z
- **Risk level:** medium

### Preflight

Goal: make the refiner smoke script verify provider reachability before running `hsm-eval`, and pass only reachable providers to the eval.
Risk 1: provider checks leak credentials -> if this happens: stop and replace output with redacted status-only probes.
Risk 2: sandbox blocks local/network probes -> if this happens: verify syntax locally and rerun the smoke with approved outside-sandbox provider access.
Risk 3: model resolution picks an Ollama fallback that is not installed -> if this happens: choose the first installed Ollama model when no model override is set.
Abort if: the fix requires changing eval scoring semantics instead of smoke preflight/routing.

### Plan

- [x] 1) Reproduce and isolate the provider reachability failure.
- [x] 2) Patch smoke preflight to load `.env`, probe providers, and constrain provider order.
- [x] 3) Verify syntax and run the smoke path.

### Verification Evidence

- **Commands run:** `bash scripts/refiner-hsm-eval-smoke.sh` in sandbox; `bash -n scripts/refiner-hsm-eval-smoke.sh`; approved outside-sandbox `ollama ps`; approved outside-sandbox `bash scripts/refiner-hsm-eval-smoke.sh`.
- **Test results:** Sandbox run now fails fast with exit `2` when probes cannot reach OpenRouter/Ollama. Outside sandbox, the script detected reachable `openrouter` and `ollama`, set `HSM_LLM_PROVIDER_ORDER=openrouter,ollama`, completed `hsm-eval`, found `target/refiner_hsm_eval_smoke/memory/turns_hsm.jsonl` with 4 lines, and wrote `target/refiner_hsm_eval_smoke/refiner_deltas/harness_delta_4.json`.
- **Behavior delta (before/after):** Before: the script accepted installed Ollama or configured keys even when providers were unreachable, causing a long eval with 100% provider failure. After: it loads relevant `.env` entries, checks provider endpoints first, narrows provider order to reachable providers, and only then runs the live eval/refiner path.
- **Risks remaining:** Network/localhost reachability can differ between sandboxed and unsandboxed execution; the script now reports that distinction by failing during preflight instead of hiding it inside eval retries.

### Review

- **Would a staff engineer approve this?** Yes for the smoke-script contract: provider availability is now verified before the expensive eval path.
- **If not, what still needs improvement?** A future Rust-side health-check subcommand could reuse the production `LlmClient::health_check()` logic directly, but the shell probe is enough for this live smoke.

## Previous Task

### Task

- **Request:** Probe the Sentinel reputation API path and tighten security issues found during the probe.
- **Owner:** Codex
- **Start time:** 2026-05-13T01:30:00Z
- **Risk level:** medium

### Plan

- [x] 1) Preflight risks and locate Sentinel reputation proxy/chat paths
- [x] 2) Start local Company Console with strict mode and probe auth/upstream/method behavior
- [x] 3) Patch concrete Sentinel proxy security gaps
- [x] 4) Verify direct proxy and agent-chat Sentinel command paths
- [x] 5) Stop local probe servers and record evidence

### Verification Evidence

- **Commands run:** `OPERATOR_SECRET=probe-secret HSM_STRICT_SECURITY_MODE=1 HSM_SENTINEL_REPUTATION_URL=http://127.0.0.1:8091 npm run dev`; local `curl` probes for unauthenticated, authenticated missing-upstream, DELETE, arbitrary path, missing query, success via mock upstream, direct `/api/agent-chat-reply`, and streaming `/api/agent-chat-reply/stream`; local mock Sentinel `node -e ...` on `127.0.0.1:8091`; `npx tsc -p tsconfig.json --noEmit`; `npm run build`; `kill 74975 77103`.
- **Test results:** Auth probe returned `401`; missing Sentinel upstream now returns JSON `502`; `DELETE` now returns `405` with `Allow: GET, HEAD`; arbitrary proxy path returns `404`; missing `query` returns `400`; mock success returns `200` with reputation JSON; direct agent-chat and NDJSON stream both returned successful Sentinel reputation payloads. TypeScript check passed.
- **Behavior delta (before/after):** Before: authenticated proxy calls to a down Sentinel upstream produced raw `500`, and the proxy accepted broad HTTP methods/paths. After: the proxy is locked to authenticated `GET`/`HEAD /reputation?query=...`, validates query length/presence, maps upstream failures to controlled `502`, and blocks unsafe methods/unknown paths.
- **Risks remaining:** Full Next build still fails on unrelated existing issues: dynamic `maxDuration` route config in agent-chat routes and blocked Google Fonts fetches from `next/font`.

### Review

- **Would a staff engineer approve this?** Yes for the Sentinel proxy security boundary and probe coverage.
- **If not, what still needs improvement?** Consider changing agent-chat Sentinel telemetry from `execution_mode="worker"` to a clearer server-tool/direct mode, and back strict-mode rate limits with Redis/Upstash before production multi-replica use.

## Previous Task

### Task

- **Request:** Fix Company OS agent-chat meta-harness so pending worker handoffs do not count as grounded completion, and so worker-backed turns are observed through real completion evidence.
- **Owner:** Codex
- **Start time:** 2026-05-13T00:00:00Z
- **Risk level:** medium

### Plan

- [x] 1) Preflight risks and inspect current scorer/stream worker evidence contract
- [x] 2) Add a narrow pending-worker observation path to the meta-harness
- [x] 3) Verify the scorer distinguishes pending handoff from verified completion
- [x] 4) Run the relevant smoke or targeted harness checks and record evidence

### Verification Evidence

- **Commands run:** `PYTHONPYCACHEPREFIX=/private/tmp/hsm-pyc python3 -m py_compile scripts/meta-harness/evaluate_turn.py`; targeted `score_turn` check for pending, misleading-finalized, and verified worker-observation payloads; `bash scripts/company-os-agent-chat-meta-harness-smoke.sh`; `bash scripts/company-os-up.sh`; `lsof -nP -iTCP -sTCP:LISTEN | rg ':(3050|3847|3849|3000|3001)'`.
- **Test results:** Python compile passed. Targeted scorer check returned pending `finalized=False`, `tool_calls=0`, `score=0.4`; misleading pending `finalized=True` envelope with false evidence still returned `finalized=False`; verified worker observation returned `finalized=True`, `tool_calls=3`, `score=1.0`.
- **Behavior delta (before/after):** Before: the meta-harness stopped at pending worker handoff and either over-counted completion in older scorer logic or reported no completion evidence after the stream closed. After: pending handoffs remain non-finalized, and `evaluate_turn.py` keeps observing persisted Company OS worker state, counting completion only when terminal worker status has execution evidence/tool calls.
- **Risks remaining:** Live smoke could not run in-session because Next was not listening on `127.0.0.1:3050`; `company-os-up.sh` could not start the stack because no reachable Postgres endpoint was available and Docker was not installed/running.

### Review

- **Would a staff engineer approve this?** Yes for the harness-side truthfulness fix and local scorer proof.
- **If not, what still needs improvement?** Rerun the full smoke once Postgres/Next are available, then tune `HSM_META_HARNESS_PENDING_WORKER_WAIT_MS` if worker jobs regularly exceed five minutes.

## Previous Task

### Task

- **Request:** Finish the public-facing `company-os-sdk` repo artifact with Python/TS clients, a hand-written OpenAPI spec for the Company OS API, and GitHub org/repo readiness for `hsm-ii`.
- **Owner:** Codex
- **Start time:** 2026-05-12T00:00:00Z
- **Risk level:** medium

### Plan

- [x] 1) Preflight risks and inspect the evidenced Company OS API surface
- [x] 2) Create `company-os-sdk` with OpenAPI spec, docs, and examples
- [x] 3) Add Python and TypeScript clients that call the API
- [x] 4) Verify package syntax/spec shape locally
- [x] 5) Check whether `hsm-ii` org/repo creation can be completed with available GitHub auth

### Verification Evidence

- **Commands run:** `python3 -m compileall` with `PYTHONPYCACHEPREFIX=/private/tmp/company-os-sdk-pyc`, `tsc -p company-os-sdk/typescript/tsconfig.json --noEmit`, `tsc -p company-os-sdk/typescript/tsconfig.json`, Ruby `Psych.load_file` parse of `openapi/company-os.openapi.yaml`, `git init`, `git add .`, `git commit -m "Initial Company OS SDK"`, `git remote add origin https://github.com/HSM-II/Company-OS.git`, `git push -u origin main`, `git commit -m "Explain Company OS product story"`, `git push`, `gh repo view HSM-II/Company-OS --json nameWithOwner,visibility,url,defaultBranchRef`.
- **Test results:** Python files compile; TypeScript typecheck/build passes; OpenAPI YAML parses and contains 19 paths; nested SDK repo is clean at commit `59214f5 Explain Company OS product story`; `origin/main` points at the same commit; GitHub reports `HSM-II/Company-OS` as public with default branch `main`.
- **Behavior delta (before/after):** Before: no standalone public SDK repo artifact was present in the workspace. After: `company-os-sdk/` contains a public OpenAPI spec, Python client, TypeScript client, examples, package metadata, and a deck-style product narrative/docs suite pushed to `https://github.com/HSM-II/Company-OS`.
- **Risks remaining:** The public API still needs a real hosted base URL and token issuance docs; the OpenAPI `servers` block still includes a placeholder hosted URL until that endpoint is finalized.

### Review

- **Would a staff engineer approve this?** Yes for a public SDK repository artifact, API contract scaffold, and product-facing docs.
- **If not, what still needs improvement?** Replace the placeholder hosted API URL, publish the API key request flow, and add verified traction/market metrics before using the deck narrative in external fundraising or sales.

## Previous Task

### Task

- **Request:** Reposition HSM-II as more open-source and enterprise-ready while keeping private code, secrets, hosted operations, and proprietary packs out of the public surface.
- **Owner:** Codex
- **Start time:** 2026-05-12T00:00:00Z
- **Risk level:** medium

### Plan

- [x] 1) Add a public open-source/enterprise boundary document
- [x] 2) Link the positioning from the README and docs-site home
- [x] 3) Include the new page in the docs-site sync manifest
- [x] 4) Verify markdown/docs wiring without disturbing unrelated worktree changes

### Verification Evidence

- **Commands run:** `node docs-site/sync-docs.mjs`, `npm --prefix docs-site run build`, targeted `git diff` / `git status` checks.
- **Test results:** `npm --prefix docs-site run build` passed; VitePress rendered the generated reference pages successfully.
- **Behavior delta (before/after):** Before: public copy emphasized the runtime and action layer but did not clearly explain open-source availability vs private enterprise boundaries. After: README and docs-site home point to a dedicated open-core/enterprise boundary page; docs sync emits a reference route and LLM-readable markdown export for it.
- **Risks remaining:** This is positioning/docs only; a full open-source launch would still benefit from CONTRIBUTING, SECURITY, public API examples, and issue templates.

### Review

- **Would a staff engineer approve this?** Yes for a documentation/positioning pass.
- **If not, what still needs improvement?** Add contribution/security governance docs and concrete API key request flow when the hosted API program is ready.

## Previous Task

### Task

- **Request:** Fix the highest-risk remaining security issue set by closing wildcard-CORS usage and reusing shared server infrastructure where practical.
- **Owner:** Codex
- **Start time:** 2026-05-06T00:00:00Z
- **Risk level:** high

### Plan

- [x] 1) Confirm which `SEC-1`/`SEC-2` routes are already fixed and isolate the remaining live issue
- [x] 2) Add shared explicit-origin CORS helper under `src/server/`
- [x] 3) Migrate the affected Rust servers off wildcard `allow_origin(Any)`
- [x] 4) Verify the targeted binaries compile with the shared helper
- [x] 5) Record what remains after the security pass

### Verification Evidence

- **Commands run:** `sed -n '1,260p' web/company-console/app/api/sentinel/reputation/[[...path]]/route.ts`, `sed -n '1,260p' web/company-console/app/api/companies-sh/install/route.ts`, `sed -n '1,260p' web/company-console/app/api/companies-sh/route.ts`, `sed -n '1,260p' web/company-console/app/api/companies-sh/submit-idea/route.ts`, `rg -n "CorsLayer::new\\(|allow_origin\\(Any\\)|allow_methods\\(Any\\)|allow_headers\\(Any\\)|tower_http::cors::Any" src/main.rs src/bin/teamd.rs src/bin/hsm_api.rs src/bin/personal_agent.rs src/console/mod.rs`, `bash scripts/cargo-reliable.sh check --bin hyper-stigmergy --bin hsm-api --bin teamd --bin personal_agent`
- **Test results:** `bash scripts/cargo-reliable.sh check --bin hyper-stigmergy --bin hsm-api --bin teamd --bin personal_agent` passed. Source grep of the targeted files no longer finds wildcard `allow_origin(Any)` usage.
- **Behavior delta (before/after):** Before: the affected Rust servers either allowed wildcard origins directly or could be switched back to wildcard by `*` in env. After: they all use `src/server/cors.rs`, which refuses wildcard origins structurally and falls back to explicit localhost defaults when env config is invalid or requests `*`.
- **Risks remaining:** `SEC-1` and `SEC-2` were already fixed before this pass; `SEC-4` is stale in the current tree; the remaining backlog is now primarily `QUAL-*`, `PERF-*`, and the broader `ARCH-1`/`ARCH-3` extraction work.

### Review

- **Would a staff engineer approve this?** Yes for the targeted security/shared-infrastructure slice.
- **If not, what still needs improvement?** Extend the shared server infrastructure beyond CORS and continue collapsing duplicated server setup as part of the larger `ARCH-3` effort.

## Current Task

### Task

- **Request:** Run the Harbor OpenRouter free-model eval for `eval/harbor-tasks/hsm-verdict-gate` locally and analyze the result.
- **Owner:** Codex
- **Start time:** 2026-05-21T22:34:00-04:00
- **Risk level:** medium

### Preflight

Goal: run the Harbor `hsm-verdict-gate` task here with an OpenRouter free model and report the real reward/trajectory outcome.
Risk 1: Docker is installed but not running -> if this happens: start Docker/Colima and rerun the helper.
Risk 2: Docker task image lacks agent prerequisites -> if this happens: make the task image self-contained and rerun.
Risk 3: the free OpenRouter model rate-limits -> if this happens: capture the failed job artifact and report the retry command/model.
Abort if: Docker cannot be made available from this machine in-session.

### Plan

- [x] 1) Install/start a Docker-compatible local runtime.
- [x] 2) Fix Docker Compose/Buildx/plugin discovery for Harbor.
- [x] 3) Make the Harbor task image self-contained for `terminus-2` and offline verification.
- [x] 4) Rerun Harbor with OpenRouter free model.
- [x] 5) Inspect reward, verifier logs, and trajectory/result artifacts.

### Verification Evidence

- **Commands run:** `brew install colima docker docker-compose docker-buildx`; `colima start --cpu 2 --memory 4 --disk 20`; `docker compose version`; `docker buildx version`; `bash scripts/harbor-openrouter-free.sh eval/harbor-tasks/hsm-verdict-gate`.
- **Initial result:** Harbor reached the task container build, but `terminus-2` setup failed because the image did not provide `tmux`; the verifier script also depended on network-time installation despite `allow_internet = false`.
- **Fix applied:** `environment/Dockerfile` now bakes in `tmux`, `asciinema`, and `pytest`; `tests/test.sh` now runs local pytest and reliably writes `reward.txt` for pass/fail.
- **Final result:** `bash scripts/harbor-openrouter-free.sh eval/harbor-tasks/hsm-verdict-gate` produced job `jobs/hsm-or-free-223744` with mean reward `1.000`, `n_errors = 0`, and verifier reward `1`.
- **Verifier evidence:** `jobs/hsm-or-free-223744/hsm-verdict-gate__TMmWY33/verifier/test-stdout.txt` shows 4 pytest tests passed.
- **Claude Code attempt:** Installed Claude Code CLI `2.1.148` and ran `bash scripts/harbor-claude-code-openrouter.sh eval/harbor-tasks/hsm-verdict-gate`; after enabling internet and raising memory, job `jobs/harbor-claude-or-230526` reached agent execution but failed with `model_not_found` for the OpenRouter free model, so no `/app/verdict.txt` was created and verifier reward was `0`.

### Review

- **Would a staff engineer approve this?** Yes for turning the eval into a self-contained Harbor task and proving the OpenRouter free-model path works locally.
- **If not, what still needs improvement?** Use a Claude Code-compatible model/provider for the exact `--agent claude-code` route; the OpenRouter free non-Anthropic model works through `terminus-2`, but Claude Code reports it as unavailable.

## Current Task

### Task

- **Request:** Implement the attached Three-Layer Orchestrator methodology into the AI persona assistant contract and evidence UI.
- **Owner:** Codex
- **Start time:** 2026-06-12T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: implement L1 Mechanism Manager, L2 Planners, and L3 Tool Builder/User/Verifier as first-class persona assistant contract concepts with UI and regression coverage.
Risk 1: unrelated dirty worktree changes could be overwritten -> if this happens: patch only the targeted contract/doc/UI/test regions and leave unrelated diffs untouched.
Risk 2: new architecture could duplicate the existing sidecar contract -> if this happens: extend the existing persona_assistant_ops policy and Assistant tab instead of creating a parallel subsystem.
Risk 3: verification may fail from pre-existing stack drift -> if this happens: capture the exact failure and separate it from the new methodology changes.
Abort if: a required file is missing or generated in a way that would require overwriting user work.

### Plan

- [x] 1) Read the attached request and existing persona assistant contract surfaces.
- [x] 2) Add first-class L1/L2/L3 orchestration layers to the Rust production readiness contract.
- [x] 3) Document the Three-Layer Orchestrator methodology for operators.
- [x] 4) Add the methodology to the workspace Assistant evidence UI.
- [x] 5) Extend regression coverage for the new contract terms and artifacts.
- [x] 6) Run focused formatting and verification.

### Verification Evidence

- Added `orchestration_layers` to `src/company_os/production_readiness.rs` under `persona_assistant_ops`, with L1 Mechanism Manager, L2 Planners, and L3 Tool Builder / Tool User / Verifier contracts.
- Each layer now declares responsibilities, local sources, input artifacts, output artifacts, and evidence requirements, including `bead_registry_snapshot.json`, `dag_plan.json`, `worker_outcome_report.json`, and `verifier_verdict.json`.
- Added the flow invariant `l1_define_direct_l2_plan_adapt_l3_execute_report` and blocked no-evidence worker completion via explicit L3 evidence requirements.
- Documented the Three-Layer Orchestrator methodology in `docs/company-os/AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md`, including the PRD -> RFC -> Epics -> Tasks -> AC & Edge Cases DAG and a checkout reliability example.
- Added a compact Three-layer orchestrator block to the `/workspace/files` Assistant inspector tab.
- Extended `web/company-console/scripts/product-surface-contract.test.mjs` so the product contract guards the new L1/L2/L3 terms and evidence artifacts.
- Verification: `rustfmt --edition 2021 src/company_os/production_readiness.rs` passed; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 8/8; `bash scripts/cargo-reliable.sh test -p hyper-stigmergy company_os::production_readiness --lib` passed 4/4; `git diff --check` passed.
- Browser smoke: started Company Console at `http://127.0.0.1:3050`, opened `/workspace/files`, clicked `Assistant`, and verified the rendered panel includes `THREE-LAYER ORCHESTRATOR`, `Mechanism Manager`, `PRD -> RFC -> Epics -> Tasks -> AC & Edge Cases`, `Tool Builder / Tool User / Verifier`, and `worker_outcome_report.json`.
- Red-squigglies: `bash scripts/agent-red-squigglies.sh` still reports the existing onboarding/front-door browser harness warning; this slice did not modify that surface.

### Review

- **Would a staff engineer approve this?** Yes for making the methodology machine-readable, operator-readable, visible in the evidence UI, and protected by focused tests.
- **If not, what still needs improvement?** Persist real `bead_registry_snapshot.json`, `dag_plan.json`, and `worker_outcome_report.json` artifacts from live runs, then wire the verifier gate to reject worker completion without those artifacts.

## Current Task

### Task

- **Request:** Collapse intake into a single normalized Task Envelope, keep beads flat, and push hierarchy into tags/routing/equivalence instead of nested swarms.
- **Owner:** Codex
- **Start time:** 2026-06-12T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: implement the flat Task Envelope intake model so intake channels normalize first, then route/dedupe into flat beads/projects without nested intake swarms.
Risk 1: existing task/bead routing types may already exist under a different name -> if this happens: extend the current Company OS contract instead of creating a competing model.
Risk 2: this could accidentally imply live email/DM/ticket ingestion -> if this happens: land a deterministic contract/scaffold with tests, not fake integrations.
Risk 3: the dirty worktree has unrelated changes -> if this happens: keep edits scoped and avoid reverting anything.
Abort if: implementing the contract requires destructive data migration or changing live customer task data.

### Plan

- [x] 1) Inspect existing bead/orchestrator/intake contract surfaces.
- [x] 2) Add flat Task Envelope intake policy to the production-readiness contract.
- [x] 3) Document graph equivalence, flat beads, and tag/edge hierarchy projections.
- [x] 4) Surface the flat intake model in the workspace Assistant tab.
- [x] 5) Add product-surface regression coverage for the new model.
- [x] 6) Run focused formatting and verification.

### Verification Evidence

- Added `flat_intake` to `src/company_os/production_readiness.rs` under `persona_assistant_ops`, exposing `company_os.task_envelope.v1`.
- The policy now requires every intake adapter (`email`, `dm`, `ticket`, `browser`, `file`, `manual`) to normalize into one envelope with `source`, `source_ref`, `intent`, `priority`, `project_hint`, `customer_hint`, `evidence_refs`, `dedupe_keys`, and `tags`.
- Added equivalence rules for same customer/external ref, URL/file hash, intent/project/embedding, failure mode/surface clusters, and human merge/split override.
- Added graph model rules: beads are flat nodes; hierarchy is projected from tags and typed edges; projects/epics/subtasks/workstreams are views, not nested swarms.
- Blocked anti-patterns including `swarm_per_intake_channel`, duplicated email/DM/ticket routing logic, nested intake swarms, and planner dispatch before equivalence resolution.
- Updated `docs/company-os/AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md` with the flat Task Envelope sequence and graph-unification rationale.
- Added a `Flat task envelope intake` block to `/workspace/files` Assistant inspector with envelope fields, routing flow, and the flat-beads rule.
- Extended `web/company-console/scripts/product-surface-contract.test.mjs` to guard the new intake schema, equivalence/routing artifacts, flat graph model, and UI/doc copy.
- Verification: `rustfmt --edition 2021 src/company_os/production_readiness.rs` passed; `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 8/8; `bash scripts/cargo-reliable.sh test -p hyper-stigmergy company_os::production_readiness --lib` passed 4/4; `git diff --check` passed.
- Browser smoke: `http://127.0.0.1:3050/workspace/files` returned 200; the Assistant tab rendered `FLAT TASK ENVELOPE INTAKE`, `company_os.task_envelope.v1`, `sourceRef`, `dedupeKeys`, `equivalence resolver`, `bead router`, `Beads stay flat`, and `Graph equivalence handles duplicates`.
- Red-squigglies: `bash scripts/agent-red-squigglies.sh` still reports the existing onboarding/front-door browser harness warning; this slice did not modify that surface.

### Review

- **Would a staff engineer approve this?** Yes for the contract/UI/docs slice: it prevents intake-channel swarm proliferation and makes flat beads plus graph equivalence a tested product invariant.
- **If not, what still needs improvement?** Wire live intake adapters to emit `task_envelope.json`, persist `equivalence_report.json`, and apply `graph_unification_patch.json` before creating or linking Company OS tasks.

## Current Task

### Task

- **Request:** Adapt the Company Console UI toward a sleek dark observability-first AI workspace with sessions, prompt command bar, task tree, subagents, background processes, and developer evidence details.
- **Owner:** Codex
- **Start time:** 2026-06-12T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: translate the requested observability-first dark IDE/chat UI direction into the Company Console workspace without breaking the existing task/evidence flows.
Risk 1: the app already has a design system and many dirty changes -> if this happens: make a focused shell/start-page upgrade using existing primitives and leave unrelated surfaces alone.
Risk 2: hierarchical tasks/subagents/background may not all have live backend streams wired here -> if this happens: build the UI projection against existing run/task data and use clearly labeled live/pending states without fake actions.
Risk 3: visual polish can regress layout on small screens -> if this happens: keep fixed panels responsive, use constrained grids, and verify with TypeScript plus browser smoke.
Abort if: the requested UI requires replacing the app shell or destructive navigation/state changes.

### Plan

- [x] 1) Inspect the existing console shell, first-run workspace, styling tokens, and product tests.
- [x] 2) Keep the existing first-run product path and stable test IDs intact.
- [x] 3) Add an observability-first cockpit to `/workspace/start` with sessions, task tree, subagents, background jobs, prompt dispatch, developer details, and run inspector.
- [x] 4) Run TypeScript, product-surface tests, diff hygiene, browser smoke, and red-squigglies.

### Verification Evidence

- Updated `web/company-console/app/components/workspace/FirstRunOnboarding.tsx` with a dark operator cockpit above the existing setup flow.
- Added session rail, navigation chips, live-controls status, expandable task tree, subagent list, background process list, command prompt bar, developer detail rows, run inspector, live timeline, and current task link.
- Preserved stable browser harness anchors: `first-run-title`, `create-company`, `choose-model`, `model-choice-openrouter`, `model-choice-ollama`, `model-choice-ui-only`, `run-proof-demo`, `success-checklist`, `trust-summary`, and `latest-proof-output`.
- Verification: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; `node --test scripts/product-surface-contract.test.mjs` passed 8/8; `git diff --check` passed.
- Browser smoke: opened `http://127.0.0.1:3050/workspace/start` and verified visible signals for `Observability-first workspace`, `Sessions`, `Task tree`, `Subagents`, `Background processes`, `What should we tackle?`, `Run inspector`, `Developer details`, `Success checklist`, and `Why this answer is trustworthy`.
- Browser harness smoke: verified each required first-run `data-testid` appears exactly once and expected user-facing copy is visible.
- Wrote `runs/browser-harness/company-os-first-run-smoke.json`; `bash scripts/agent-red-squigglies.sh` passed.

### Review

- **Would a staff engineer approve this?** Yes for a focused product-surface pass: it upgrades the first workspace impression into the requested observability-first command center while preserving the runnable setup/proof path and browser-harness contracts.
- **If not, what still needs improvement?** Wire the cockpit panels to live agent-run/task-stream collections instead of the current deterministic projection, then add viewport-specific screenshots for tablet/mobile refinements.

## Current Task

### Task

- **Request:** Run an OpenRouter-free-model AgentChat and Company OS UX sweep as a real operator would experience it.
- **Owner:** Codex
- **Start time:** 2026-06-12T00:00:00-04:00
- **Risk level:** medium

### Preflight

Goal: run an OpenRouter-backed AgentChat and Company OS user-experience sweep, ending with fresh run evidence, health status, and a clear pass/fail report.
Risk 1: OpenRouter free model is slow or returns provider errors -> if this happens: capture the exact failing endpoint/report and run one Ollama control only to separate app bugs from provider issues.
Risk 2: stale failed worker runs confuse the result -> if this happens: rely only on fresh timestamps, report files, and run IDs created during this sweep.
Risk 3: localhost/API probes behave differently inside the sandbox -> if this happens: rerun the same check with approved escalation and keep both outcomes in the notes.
Abort if: OpenRouter auth/credits fail on both a direct provider probe and the AgentChat endpoint gate.

### Plan

- [x] 1) Start Company OS with the OpenRouter free-model profile.
- [x] 2) Verify health/runtime endpoints report the expected OpenRouter lane.
- [x] 3) Run AgentChat endpoint and execution-profile smoke checks.
- [x] 4) Dogfood the main workspace UI paths from the in-app browser / local route probes.
- [x] 5) Summarize fresh run IDs, report files, failures, and next fixes.

### Verification Evidence

- Stack launch: `HSM_OPENROUTER_STACK=1` with `openai/gpt-oss-120b:free`; Company OS up on `3847`, Next up on `3050`, chat backend `openrouter`, worker backend `native_hermes`.
- Health/runtime: Rust and Next health endpoints returned `postgres_configured=true`, `postgres_ok=true`, `primary_provider=openrouter`, and UI label `Worker · OpenRouter · openai/gpt-oss-120b:free · ~120B`.
- AgentChat endpoint gate: `HSM_E2E_REPORT_PATH=/tmp/agent-chat-openrouter-endpoint-check.json bash scripts/agent-chat-endpoint-check.sh` passed; report `ok=true`, stream `done_ok=true`, `done_execution_verified=true`, `done_status=success`; fresh dispatch run `6c995f46-1dc8-44f9-953c-3fafc8b52805`.
- Execution profile smoke: `bash scripts/company-os-execution-profile-smoke.sh` passed; execution profile tests 10/10; registry backends included `ax_harness`, `claude_harness`, `native_hermes`, `remote_daemon`, `rlm_repl`; Auto lane emitted `Harness /run`.
- Broader e2e smoke: health, runtime activity, hypergraph, checkout, telemetry append, release, stream runtime/router/lane, and SSE tool events worked. The script's plain chat curl timed out at its hardcoded 30s limit on the OpenRouter free lane, while the longer endpoint gate passed.
- Fresh durable sweep evidence is saved under `runs/openrouter-agentchat-sweep/`.
- Restarted the OpenRouter stack and recaptured `health.json`, `runtime.json`, and `agent-chat-endpoint-check.json`.
- Fresh AgentChat gate report: `ok=true`; run `4b83113e-7d8c-446c-8422-bc086f7679bd`; reply `status=success`, `execution_verified=true`, `worker_evidence=true`; stream `done_status=success`, `done_execution_verified=true`, `event_count=19`.
- Re-ran execution-profile smoke: execution profile tests 10/10; registry backends included `ax_harness`, `claude_harness`, `native_hermes`, `remote_daemon`, `rlm_repl`; Auto emitted `Harness /run`.
- Found and fixed a real UX bug: workspace sidebar SSR showed `Postgres not configured` before client health loaded even though health API was OK. `ConsoleAppShell` now waits for mount and a concrete bad health value before showing the warning.
- Verification after fix: sampled `/workspace/start`, `/workspace/issues`, focused issue URL, `/workspace/files`, agent workspace URL, `/workspace/models`, `/workspace/runs`, `/workspace/trace`, and `/workspace/quality`; all returned 200 and zero matches for known failure strings.
- Verification commands: `npx tsc -p web/company-console/tsconfig.json --noEmit` passed; product + verified-run contract tests passed 12/12.
- Report: `runs/openrouter-agentchat-sweep/REPORT.md`.
2026-07-05 - Market-readiness skill sequence preflight
Goal:    Run the agreed readiness sequence across code review, dogfood, audit, hardening, business positioning, onboarding, frontend polish, and presentation readiness, then report verified findings and next fixes.
Risk 1:  Local services are down -> if this happens: verify static/build/test slices that do not require services and report the exact service blocker.
Risk 2:  Dirty worktree includes unrelated work -> if this happens: inspect and avoid reverting user changes, and separate findings from edits.
Risk 3:  Skill instructions conflict or are too broad -> if this happens: use the minimal applicable guidance and state any skipped scope.
Abort if: A required verification would need destructive cleanup or secret-changing action without explicit approval.

2026-07-05 - Universal Auditor skill preflight
Goal:    Produce an evidence-based Universal Auditor report for the current Company OS / AgentChat system, covering readiness, quality, security/control, UX, and marketability.
Risk 1:  The worktree is broad and dirty -> if this happens: separate verified runtime/test evidence from uncommitted-release risk.
Risk 2:  Recent checks may not cover every live path -> if this happens: state assurance limits rather than overclaiming market readiness.
Risk 3:  Audit scope can balloon into generic advice -> if this happens: keep findings tied to files, commands, and observed behavior.
Abort if: The audit requires destructive cleanup, staging, or changing product behavior.
2026-07-06 - THE WEBSITE copy revamp preflight
Goal: Revamp the static THE WEBSITE copy so a nontechnical visitor understands AgentChat as an AI control room for company work and wants to try it.
Risk 1: Copy becomes too technical -> if this happens: rewrite around outcomes, proof, approvals, and company work instead of internal module names.
Risk 2: Copy becomes too hype-heavy -> if this happens: keep only claims that map to visible Company OS surfaces like AgentChat, Beads, approvals, receipts, memory, and data.
Risk 3: Longer lines break the existing hero/card layout -> if this happens: shorten labels and verify the live page visually.
Abort if: The revamp requires a broad design/CSS rebuild instead of a scoped copy pass.

2026-07-06 - Company OS Scenario Lab implementation preflight
Goal: Build a native Scenario Lab path with Postgres tables, Rust API routes, AgentChat simulate/forecast intent routing, Beads task creation, and a Workspace proof UI.
Risk 1: Existing task/Beads schemas differ from assumptions -> if this happens: use the current `company_tasks` contract and keep scenario links in JSON metadata instead of inventing a parallel task model.
Risk 2: Full MiroFish-style swarm simulation is too broad for one slice -> if this happens: ship deterministic Company OS-native scenario runs with structured agents, events, recommendations, and receipts, leaving MiroFish as an external-adapter follow-up.
Risk 3: AgentChat route has multiple streaming paths -> if this happens: wire the simple command detection into the primary reply route and leave deeper streaming parity as documented follow-up.
Abort if: Implementing this requires copying AGPL MiroFish code directly into the repo.

2026-07-06 - Enterprise AI scenario simulation analysis preflight
Goal: Analyze the Enterprise AI Factory scenario-simulation idea and MiroFish fit for Company OS, ending with a concrete implementation recommendation.
Risk 1: The GitHub repo differs from the name/expectation -> if this happens: base the recommendation on verified repo contents and state the mismatch.
Risk 2: The image suggests broad enterprise architecture but the useful slice is narrower -> if this happens: map only the scenario simulation layer into Company OS without over-scoping infra/data platform work.
Risk 3: Existing Company OS already has overlapping modules -> if this happens: recommend wiring into current memory, policy, Beads, evidence, and eval paths rather than adding a parallel system.
Abort if: Network access blocks repo verification and no local copy exists.

2026-07-06 - Company OS Scenario Lab implementation result
Goal achieved: native Scenario Lab is implemented across schema, Rust API, AgentChat command path, task ledger/bead integration, and Workspace UI.
- Added migration `20260706120000__company_scenario_lab.sql` for `company_scenarios`, `company_scenario_runs`, `company_scenario_events`, and `company_scenario_reports`.
- Added `src/company_os/scenario_lab.rs` with list/create/get/run routes under `/api/company/companies/:company_id/scenarios`.
- Wired the module into the Company OS router and added AgentChat deterministic commands for `simulate`, `forecast`, `scenario`, and `what if`.
- Added `/workspace/scenarios` with proof panels for assumptions, data used, simulated agents, timeline, recommendations, and task beads created.
- Added workspace sidebar and breadcrumb entry for Scenario Lab.
- Did not vendor or copy MiroFish code; the shipped path is native Company OS logic with a future sandboxed adapter lane left explicit in the proof metadata.
- Verification passed: `git diff --check`; `npx tsc -p web/company-console/tsconfig.json --noEmit`; `bash scripts/cargo-reliable.sh check --lib`; `node --test scripts/product-surface-contract.test.mjs` 31/31; `node --test scripts/workspace-page-pattern-contract.test.mjs` 3/3.

2026-07-06 - External memory and loop skill install preflight
Goal: Install the Paperclip para-memory-files skill and codex-loop skill into the repo-local `skills/` tree, then wire root and folder-scoped `AGENTS.md` guidance to make memory and heartbeat behavior discoverable.
Risk 1: Upstream repo layout differs from the requested paths -> if this happens: inspect the fetched repos and add a small wrapper skill only when the intended behavior is clear.
Risk 2: `git subtree add` would merge into a dirty worktree -> if this happens: vendor the relevant skill files from a temp clone and report that true subtree history should wait for a clean tree.
Risk 3: Folder AGENTS files become generic noise -> if this happens: keep them short and scoped to durable rules for `src`, `src/api`, and `web`.
Abort if: Fetching the external repos fails and no local source can verify the skill contents.

2026-07-06 - External memory and loop skill install result
Goal achieved: repo-local memory and heartbeat skills are installed and discoverable from root and folder-scoped agent guidance.
- Added Paperclip `para-memory-files` under `skills/para-memory-files/` with `SKILL.md` and `references/schemas.md`.
- Added `codex-loop` under `skills/codex-loop/` with `SKILL.md`, prompt templates, license, example PRD, and agent config.
- Updated root `AGENTS.md` with a `Memory And Heartbeat Skills` section that points to both skills and clarifies repo memory vs Company OS runtime memory.
- Added scoped agent guidance at `src/AGENTS.md`, `src/api/AGENTS.md`, and `web/AGENTS.md`.
- Did not run literal `git subtree add` because the worktree was already dirty and subtree would perform merge/commit-like operations; the upstream skill files were fetched and vendored safely instead.
- Verification passed: installed file listing, guidance `rg` check, `git diff --check`, and `bash scripts/agent-red-squigglies.sh`.

2026-07-06 - Skill verification sequence result
Goal achieved: ran the requested verification sequence over the memory/loop skill install and the product confidence path.
- `effective-agent-skills`: removed the human-facing `skills/codex-loop/README.md`, confirmed skill folder names match frontmatter names, no scripts are present, no install/changelog docs remain, and referenced files exist.
- `folder-specific-claude-and-agents-md`: reviewed root and scoped `AGENTS.md`; kept repo-standard direct `AGENTS.md` files rather than CLAUDE symlinks because this repo declares root `AGENTS.md` as canonical for Codex/Claude/Cursor.
- `requesting-code-review`: static scan found no secret assignment patterns or dangerous code patterns in this slice; JSON/frontmatter parsing passed; independent subagent reviewer was not spawned because current tool policy requires explicit user delegation permission.
- `universal-auditor`: qualified-green result for the skill/AGENTS slice; main residual risk is broad dirty worktree scope, not the skill install itself.
- `dogfood`: browser sweep passed for `/workspace/start`, `/workspace/beads`, `/workspace/pixels`, `/workspace/scenarios`, `/workspace/business-data`, `/workspace/settings`, and THE WEBSITE; all returned 200 with no failure strings and no missing resources after fixing the stale API/migration issue.
- `audit`: targeted technical audit passed for this slice via route probes, TypeScript, workspace/product contracts, and accessibility/focus contract coverage; THE WEBSITE still emits WebGL GPU performance warnings from the animated hero.
- `systematic-debugging`: found Scenario Lab and Business Data UI 404s caused by a stale Rust API plus a non-additive migration over the older `company_customers` table; patched `20260706124500__company_business_data_layer.sql` to add missing columns with `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` and backfill `external_id` from `external_ref`.
- Verification passed: `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false`; `node --test web/company-console/scripts/workspace-page-pattern-contract.test.mjs` 5/5; `node --test web/company-console/scripts/product-surface-contract.test.mjs` 31/31; `bash scripts/cargo-reliable.sh check --lib`; `git diff --check`; `bash scripts/agent-red-squigglies.sh`.

2026-07-06 - Dirty tree commit consolidation preflight
Goal: inspect the current dirty tree, group related Company OS / AgentChat / website / skill changes, run focused checks, stage only the intended files, and create a clean commit.
Risk 1: broad dirty tree mixes unrelated edits -> if this happens: group by feature surface and leave any unrelated file unstaged with a clear note.
Risk 2: live-route verification changed migrations after previous checks -> if this happens: rerun Rust/TS/contract checks before committing.
Risk 3: staging misses new untracked feature files -> if this happens: use explicit path groups and verify `git status --short` before commit.
Abort if: any required check fails or a changed file cannot be explained by the current Company OS / AgentChat / website / skill work.
