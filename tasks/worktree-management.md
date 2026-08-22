# Worktree management plan (2026-06-03)

**State:** `main` @ `0a2afb2`, in sync with `origin/main`, **250 dirty paths** (82 modified + 168 untracked).
**Diff size:** ~83 tracked files, +8905 / −6603 lines (excluding untracked).
**Risk:** One giant commit would be unreviewable; mixed concerns block bisect and rollback.

---

## Gap analysis — `origin/main` vs local worktree (2026-06-03)

### The headline

**Two different products share one directory.**

| | **`origin/main` (committed)** | **Local worktree (uncommitted)** |
|--|-------------------------------|----------------------------------|
| `http_api.rs` | **11,160 lines** monolith | **6,309 lines** + 36 extracted modules |
| New migrations (May–Jun 2026) | **0** of 13 | **13** untracked |
| `memory_arbitrator`, `snapshot_service`, `trace_router`, … | **Absent** | Present + router-mounted |
| `company-os-truth.json`, `COMPLETE_COMPANY_OS.md` | **Absent** | Written, untracked |
| Sacred loop tests + script | **Absent** | Present, untracked |
| `company-os-harness.sh`, `company-os-truth.sh` | **Absent** | Present, untracked |
| `RuntimeConsolePanel`, `DbCxoPanel` | **Absent** | Present, untracked |

If you clone from GitHub and run `main`, you get the **older monolith**.
If you run from **this machine's dirty tree**, you get the **native Company OS expansion** — but nothing is backed up in git yet.

**Why it feels chaotic:** multiple agent sessions added slices (snapshots, policy, trace router, console UI, harness scripts, docs, SDK) without landing commits. The *docs* describe the new product; *git* still reflects the old one.

---

### Status legend

| Tag | Meaning |
|-----|---------|
| **MAIN** | On `origin/main` today |
| **WT-DEFAULT** | In worktree; on default path when compiled + Postgres migrated |
| **WT-OPT-IN** | In worktree; wired but needs env flag |
| **WT-SERVICE** | In worktree; API boundary — needs external process/URL |
| **WT-API-ONLY** | In worktree; HTTP/tools exist; console UI missing or thin |
| **WT-STUB** | In worktree; status adapter / contract only — not full executor |
| **WT-UNTRACKED** | Exists only as `??` in git |
| **NOT-USED** | Deliberately off or never integrated |

---

### Layer-by-layer: where we are vs what the worktree added

#### 1. Database / migrations

| Item | Status | Used? | Why / gap |
|------|--------|-------|-----------|
| Migrations through `20260521120000` | **MAIN** | Yes | memory retrieval, dead_star, eval fixtures, execution log |
| 13 migrations (`20260524*` … `20260603*`) | **WT-UNTRACKED** | Only if you run worktree binary against migrated DB | policy deltas, snapshots, trace_router, schema_catalog, run_execution_events, promotion registry — **no CI/teammate gets these tables** |
| Sacred loop integration tests | **WT-UNTRACKED** | Locally when `HSM_SACRED_LOOPS_TEST=1` | Proof exists; not in repo |

**Verdict:** The closed-loop spine is **built locally, uncommitted**. Running worktree code against an old DB → missing-table errors.

---

#### 2. HTTP / Rust backend

| Item | Status | Used? | Why / gap |
|------|--------|-------|-----------|
| Monolithic `http_api.rs` | **MAIN** | Yes (remote) | All routes in one file |
| Split: `http_worker`, `http_tasks`, `http_goals`, `http_governance`, `http_helpers` | **WT-UNTRACKED** | Worktree only | Refactor for maintainability + NIF boundary; not merged |
| `execute_worker_inner` / `native_api` | **WT-UNTRACKED** | Worktree only | Library extraction for future Rustler; zero remote value until committed |
| `memory_arbitrator` | **WT-UNTRACKED** | **WT-DEFAULT** when module + migration present | Canonical memory writes; replaces ad-hoc paths in monolith |
| `runtime_policy_*` (deltas, activation, apply) | **WT-UNTRACKED** | **WT-OPT-IN** until delta promoted | Eval → governance → active policy loop |
| `run_execution_events` | **WT-UNTRACKED** | **WT-DEFAULT** | Typed action events; SDK exposes; agent-chat uses |
| `snapshot_service` | **WT-UNTRACKED** | **WT-DEFAULT** API | Tools + SDK call it; **no dedicated console page** |
| `gepa_service` | **WT-UNTRACKED** | **WT-SERVICE** | Routes exist; needs `HSM_GEPA_SERVICE_URL` or returns 503 |
| `promotion_registry` | **WT-UNTRACKED** | **WT-API-ONLY** | A/B over snapshots; SDK has methods; **no console UI** |
| `trace_router` | **WT-UNTRACKED** | **WT-OPT-IN** (`HSM_TRACE_ROUTER`) | Train/activate/route; sacred loop tests it |
| `trace_skill_promotion` / `trace2skill_bridge` | **WT-UNTRACKED** | **WT-DEFAULT** when traces flush | Promotion still needs human/verifier gate |
| `db_intelligence` / `cxo_insights` | **WT-UNTRACKED** | **WT-OPT-IN** (sensitive) | `DbCxoPanel` in console — **panel is untracked** |
| `schema_catalog` | **WT-UNTRACKED** | **WT-DEFAULT** tools | Agent SQL tools; gated by permissions |
| `document_parse` / `pdf_text` / `colgrep_bridge` | **WT-UNTRACKED** | **WT-OPT-IN** | Needs parsers on PATH / ColGREP installed |
| `runtime_console` | **WT-UNTRACKED** | **WT-DEFAULT** | Optional lane badges — honest about what's off |
| `runtime_mesh` | **WT-UNTRACKED** | **WT-API-ONLY** | Laptop orchestrates GPU executor — no default mesh deployed |
| `intelligence_operator` | **WT-UNTRACKED** | Partial | Composed intel routes; not primary UI path |
| `context_map_peek/promotion` | **WT-UNTRACKED** | **WT-API-ONLY** | Proposal lane; not operator-default |
| `agent_definitions` | **WT-UNTRACKED** | **WT-API-ONLY** | Markdown agents; SDK parser; limited console surfacing |
| `python_ffi` / `asupersync_region` / `structured_runtime` | **WT-UNTRACKED** | **WT-STUB** | Status + contract; not linked executors |
| `dead_star`, `sentinel`, `eval_packs`, `connectors` | **MAIN** (+ modified in WT) | Yes | Were on main; worktree extends connectors/triggers docs |
| `trigger_delivery` automation | Modified in WT | **WT-DEFAULT** when DB up | Poll/schedule/webhook delivery wired in worktree |

**Verdict:** ~36 modules are **real and router-mounted locally** but **invisible to git remote**. The monolith on main likely still contains overlapping logic inline — worktree **moves** logic out, doesn't always **add** net-new behavior.

---

#### 3. Tools / worker

| Item | Status | Used? | Why / gap |
|------|--------|-------|-----------|
| Native ReAct (`hsm_native_worker`) | **MAIN** + WT defaults | **WT-DEFAULT** via `company-os-up.sh` | Default in `qwen3-ollama.env` |
| RLM REPL + executor | **MAIN** | **WT-OPT-IN** | `HSM_EXECUTOR=1`; OpenRouter stack forces it |
| `company_*` core tools (tasks, memory) | **MAIN** | Yes | Extended in WT with snapshot/workflow/browser tools |
| `company_dynamic_workflow_run` | **WT** (extracted to `dynamic_workflow.rs`) | **WT-DEFAULT** tool | Plans only — **no workflow executor** consumes plans yet |
| `company_browser_snapshot_capture` | **WT-UNTRACKED** | **WT-SERVICE** | Needs browser shim URL |
| `workspace_colgrep` | **WT-UNTRACKED** | **WT-OPT-IN** | Needs `colgrep` binary + init |
| Ralph loop in worker | Modified | **WT-OPT-IN** | `ralph_iterations` > 0 |
| Trace router backend pick | **WT-UNTRACKED** | **WT-OPT-IN** | Only when env + trained model |

---

#### 4. Console / agent-chat (Next.js)

| Item | Status | Used? | Why / gap |
|------|--------|-------|-----------|
| Agent-chat reply/stream | **MAIN** (modified) | Yes | Core operator path |
| `RuntimeConsolePanel` + runtime page | **WT-UNTRACKED** | Local only | Shows optional lanes — **key for "what's on"** |
| `DbCxoPanel` | **WT-UNTRACKED** | Local only | DB → CXO intelligence tab |
| Intelligence page extensions | Modified | Partial | Graph tab etc. on main; DB/CXO tab is new file |
| Snapshots / GEPA / promotion experiments UI | **NOT-USED** | No console pages | API + SDK only — **intentional gap** |
| Artifact diff in workspace | Modified | Partial | before/after snapshot fields in run metadata |
| `ReflexQueuePanel` / trace-skill UI | Check if main… | Partial | Promotion queue surfaced |

**Verdict:** Console changes are **split**: agent-chat path modified on main line; **runtime honesty panel and DB/CXO are new and untracked**.

---

#### 5. Scripts / harness / proof

| Script | Status | Used? | Why / gap |
|--------|--------|-------|-----------|
| `company-os-up.sh` | Modified | **WT-DEFAULT** | One-command launch |
| `company-os-harness.sh` | **WT-UNTRACKED** | Local eval profile | Unified smoke/harbor — **not in repo** |
| `company-os-truth.sh` | **WT-UNTRACKED** | Local lint | Validates truth manifest — **not in repo** |
| `company-os-sacred-loops.sh` | **WT-UNTRACKED** | Local proof | 6 integration tests — **not in repo** |
| `company-os-new-operator-smoke.sh` | **WT-UNTRACKED** | Cited in truth.json | Live proof path |
| Nemotron/SGLang/trace-router scripts | **WT-UNTRACKED** | **NOT-USED** default | Experimental lanes |
| Meta-harness promote scripts | **WT-UNTRACKED** | Offline eval | `company_os_promote_runtime_policy.py` etc. |

**Verdict:** The **verification story exists locally** but **CI and collaborators cannot run it** until scripts land.

---

#### 6. Docs / config / skills

| Item | Status | Used? | Why / gap |
|------|--------|-------|-----------|
| `COMPLETE_COMPANY_OS.md`, truth manifest | **WT-UNTRACKED** | Describes **worktree** product | **Overstates what's on `main`** until committed |
| 22+ new `docs/company-os/*.md` | Mostly **WT-UNTRACKED** | Reference | Contract docs ahead of merge |
| `rustler-nif-surface-and-beam-decision.md` | **WT-UNTRACKED** | Decision record | BEAM explicitly **not chosen** |
| Skills (closed-loops, colgrep, document-parsing, …) | **WT-UNTRACKED** | Loaded if in `HSM_SKILL_EXTERNAL_DIRS` | `./skills` prepended by `company-os-up.sh` |
| `config/COMPANY_OS_HARNESS.md`, integrations | **WT-UNTRACKED** | Operator docs | |

---

#### 7. SDK submodule

| Item | Status | Gap |
|------|--------|-----|
| OpenAPI + TS/Python clients | Modified, uncommitted | Snapshot, GEPA, promotion, run events **added in submodule** |
| Parent repo pointer | Still old commit | Remote consumers **don't see new SDK methods** |

---

#### 8. Deliberately NOT used (by design)

| Thing | Why not default |
|-------|-----------------|
| BEAM / Rustler / Elixir | Explicit non-goal; `native_api` is prep only |
| asupersync executor | Stub until eval beats Tokio |
| PyO3 in-process Python | HTTP GEPA safer; feature-gated |
| Dynamic workflow auto-spawn | Plans only — anti-swarm rule |
| OpenHands harness | Replaced by native path |
| GraphJin / OSINT / SGLang | Opt-in intel/model lanes |
| Harbor verifier | Opt-in eval |
| `.recursive/` agent runs | Local session logs — should gitignore |

---

### What "used" actually means (practical test)

| If you… | You get |
|---------|---------|
| Clone `main`, `company-os-up.sh` | Monolith API, no snapshot routes, no sacred loops, no runtime lane panel |
| Run **this worktree** + migrate DB | Full native spine as documented in recap |
| Run worktree **without** new migrations | Runtime errors / missing tables on new routes |
| Enable env flags only | Specific lanes (GEPA URL, browser shim, trace router, RLM) |
| Open console on worktree | Agent-chat works; runtime + DB/CXO tabs **only if untracked files present** |

---

### Recommended reconcile order (analysis → action)

1. **Stop doc drift** — truth manifest should say `"worktree_only": true` until PR1 merges, OR land PR1 immediately.
2. **PR1 migrations** — unblocks everything else; without it worktree code is fragile.
3. **PR2 http split** — clarify what's refactor vs net-new (reduces "why wasn't it used" confusion).
4. **Commit proof scripts** with PR1/PR3 — sacred loops become the definition of "used."
5. **SDK submodule** — commit when snapshot/gepa clients merge.
6. **Console gaps** — snapshots/GEPA/promotion UI can stay API-only until operator asks; document as known.
7. **Gitignore `.recursive/`** — remove noise from 250-path count.

---

## Snapshot before any split

```bash
SHA=$(git stash create "pre-split-$(date +%Y-%m-%d)")
[ -n "$SHA" ] && git update-ref "refs/backup/pre-split-$(date +%s)" "$SHA" && echo "backup ref: $SHA"
```

Do **not** `git stash push` unless you want to hide the working tree — `stash create` preserves the tree as-is.

---

## Hygiene (do first, no product logic)

| Action | Paths | Rationale |
|--------|-------|-----------|
| **Gitignore** | `.recursive/` | Agent run artifacts (22 files, ~88K) — not product source |
| **Decide** | `tasks/todo.md`, `tasks/worktree-management.md` | Local planning; commit only if team wants shared task board |
| **Prune worktrees** | `.claude/worktrees/*` (20+ branches) | Separate from repo commits; `git worktree list` + remove stale |
| **Submodule** | `company-os-sdk` (6 modified files) | Commit inside submodule first, then bump pointer in parent |

Suggested `.gitignore` addition:

```
# Recursive agent run logs (local only)
.recursive/
```

---

## Logical PR stack (recommended order)

Dependencies flow **down** → merge **up**.

```mermaid
flowchart TB
  P1["PR1: migrations + schemas"]
  P2["PR2: http_api split + core routes"]
  P3["PR3: memory arbitrator + policy"]
  P4["PR4: snapshots + GEPA + promotion"]
  P5["PR5: trace router + trace2skill"]
  P6["PR6: intelligence + DB + schema catalog"]
  P7["PR7: console + agent-chat"]
  P8["PR8: harness + scripts + eval"]
  P9["PR9: docs + skills + config truth"]
  P10["PR10: native_api + company_os_native"]

  P1 --> P2 --> P3 --> P4 --> P5 --> P6 --> P7
  P2 --> P8
  P4 --> P8
  P6 --> P7
  P7 --> P9
  P2 --> P10
```

### PR1 — Database foundation
**Title:** `feat(company-os): add migrations for policy, snapshots, traces, schema catalog`

| Include | |
|---------|--|
| `migrations/20260524*.sql` … `20260603120000__snapshot_service_and_promotion_registry.sql` (13 files) |
| `schemas/company_os_*.v1.json` (action_event, agent_definition, dynamic_workflow) |
| `tests/company_os_sacred_loops.rs` (needs migrations) |

**Verify:** `bash scripts/company-os-sacred-loops.sh` (Postgres)

---

### PR2 — HTTP decomposition + worker spine
**Title:** `refactor(company-os): split http_api into domain modules and execute-worker`

| Include | |
|---------|--|
| New: `http_worker.rs`, `http_tasks.rs`, `http_goals.rs`, `http_governance.rs`, `http_helpers.rs` |
| Modified: `http_api.rs`, `mod.rs`, `agent_runs.rs`, `agent_runtime.rs`, `execution_controller.rs` |
| Modified: `rlm_repl.rs`, `worker_lane.rs`, `env_flags.rs`, `run_execution_events.rs` |
| `crates/hsm-api-contract/src/tasks.rs`, `tests/company_os_routes.rs` |

**Verify:** `bash scripts/cargo-reliable.sh check -p hyper-stigmergy`

---

### PR3 — Memory arbitrator + runtime policy
**Title:** `feat(company-os): memory arbitrator and runtime policy activation`

| Include | |
|---------|--|
| `memory_arbitrator.rs`, `runtime_policy_*.rs`, `runtime_policy_apply.rs` |
| Modified: `company_memory.rs`, `memory_engine.rs`, `memory_retrieval.rs` |
| `docs/company-os/memory-arbitration-contract.md`, `runtime-policy-delta-contract.md` |

**Verify:** sacred loop `sacred_loop_memory_roundtrip`, `sacred_loop_runtime_policy_activation`

---

### PR4 — Snapshots, GEPA, promotion registry
**Title:** `feat(company-os): native snapshot service, GEPA bridge, promotion experiments`

| Include | |
|---------|--|
| `snapshot_service.rs`, `gepa_service.rs`, `promotion_registry.rs`, `blob_artifacts.rs` |
| `python_ffi.rs`, `structured_runtime.rs`, `asupersync_region.rs` |
| Tool changes: snapshot/browser tools in `company_os_tools.rs` |
| `company-os-sdk` submodule (snapshot/gepa/promotion client methods) |
| `docs/company-os/native-snapshot-gepa-harness.md` |

**Verify:** `bash scripts/cargo-reliable.sh test snapshot_hash -p hyper-stigmergy --lib`

---

### PR5 — Trace router + trace2skill promotion
**Title:** `feat(company-os): trace router and trace-to-skill promotion`

| Include | |
|---------|--|
| `trace_router.rs`, `trace2skill_bridge.rs`, `trace_skill_promotion.rs` |
| `scripts/trace-router/*`, modified `trace_store.rs` |
| `docs/company-os/trace-router-lane.md`, `trace-to-skill-promotion-contract.md` |

**Verify:** sacred loops trace_skill + trace_router tests

---

### PR6 — Intelligence, DB preview, schema catalog
**Title:** `feat(company-os): DB intelligence, CXO insights, schema catalog`

| Include | |
|---------|--|
| `db_intelligence.rs`, `cxo_insights.rs`, `schema_catalog.rs`, `intelligence_operator.rs` |
| `context_map_peek.rs`, `context_map_promotion.rs` |
| `src/tools/schema_catalog_tools.rs`, `colgrep_bridge.rs`, `document_parse.rs`, `pdf_text.rs` |
| `docs/company-os/db-to-cxo-intelligence.md`, `schema-catalog-agent-tools.md`, `colgrep-workspace-search.md`, `document-parsing.md` |
| `skills/colgrep-company-os/`, `document-parsing-company-os/`, `document-sandbox-company-os/` |

---

### PR7 — Company Console + agent-chat
**Title:** `feat(console): agent-chat stream, runtime panel, intelligence UI`

| Include | |
|---------|--|
| All `web/company-console/` modified + untracked console files (34 paths) |
| `services/agent-chat-harness/` if console-related |

**Verify:** `npx tsc -p web/company-console/tsconfig.json --noEmit`

---

### PR8 — Harness, meta-harness, scripts
**Title:** `chore(harness): company-os harness scripts and meta-harness eval lane`

| Include | |
|---------|--|
| `scripts/company-os-harness.sh`, `scripts/lib/company-os-unified-harness.sh`, `scripts/company-os-*.sh` (new) |
| `scripts/meta-harness/*` (new tests + promote scripts) |
| `scripts/lm-eval-company-os.sh`, `scripts/nemotron-sglang-*`, `scripts/trace-router/*` |
| `services/claude-harness/` changes, `config/COMPANY_OS_HARNESS.md`, `config/gepa-meta-harness-overrides.json` |
| `eval/harbor-tasks/hsm-tool-evidence-gate/` |

**Verify:** `bash scripts/company-os-harness.sh smoke` (if stack up)

---

### PR9 — Docs, truth manifest, skills, config
**Title:** `docs(company-os): complete product map, truth manifest, operator guides`

| Include | |
|---------|--|
| `config/company-os-truth.json`, `scripts/company-os-truth.sh` |
| `docs/company-os/COMPLETE_COMPANY_OS.md`, `CANONICAL_PRODUCT_PATH.md`, `REPO_MAP.md` (if any) |
| Remaining `docs/company-os/*.md` |
| `skills/company-os-closed-loops/`, `skills/context-engineering/*` |
| `AGENTS.md`, `.env.example`, `config/qwen3-ollama.env`, `config/COMPANY_OS_*.md` |

**Verify:** `bash scripts/company-os-truth.sh`

---

### PR10 — Native API extraction (optional, can merge with PR2 or PR4)
**Title:** `feat(company-os): native_api lib boundary and company_os_native crate`

| Include | |
|---------|--|
| `src/company_os/native_api.rs`, `dynamic_workflow.rs` |
| `native/company_os_native/` |
| `Cargo.toml` workspace member |
| `docs/company-os/rustler-nif-surface-and-beam-decision.md` |

**Verify:** `bash scripts/cargo-reliable.sh check -p company_os_native --features nif`

---

## Do NOT commit (unless explicitly product)

| Path | Reason |
|------|--------|
| `.recursive/` | Local agent session logs |
| `tasks/todo.md` | Personal task board (team choice) |
| `.env` | Secrets |
| Stale `.claude/worktrees/*` | Use `git worktree remove`, not commits |

---

## Submodule workflow

`company-os-sdk` has local edits (OpenAPI + Python/TS clients). Order:

1. Commit + push inside `company-os-sdk/`
2. Update submodule pointer in parent PR (PR4 or dedicated SDK PR)

---

## Execution checklist (when approved)

- [ ] Create backup ref (`git stash create`)
- [ ] Add `.recursive/` to `.gitignore`
- [ ] Branch `feat/company-os-migrations` from `main` → PR1 files only → commit → push → PR
- [ ] Repeat for PR2…PR10 off updated `main` (or stack branches if preferred)
- [ ] Run sacred loops after PR1+PR3+PR5 merge
- [ ] Prune stale git worktrees separately

---

## Current branch clutter (informational)

20+ local `claude/*` worktrees under `.claude/worktrees/` — orthogonal to the 250-path dirty tree on `main`. Clean with:

```bash
git worktree list
# git worktree remove .claude/worktrees/<name>  # when sure it's obsolete
```
