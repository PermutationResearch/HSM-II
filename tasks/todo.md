# Task Plan Board

Use this file for every non-trivial task before implementation starts.

## Workflow

1. Write a plan with checkable items.
2. Confirm the plan with the operator before coding.
3. Mark progress as items complete.
4. Record verification evidence before marking done.
5. Add a short review section at the end.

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
