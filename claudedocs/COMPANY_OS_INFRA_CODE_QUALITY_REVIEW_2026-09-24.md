# Company OS: hostile infra + code-quality review (2026-09-24)

**Scope and method.**
- Reviewed `main` at `6e38ceb8`, which became `54b82903` during the review ("Record LLM prompt cache usage", made by another session).
- The working tree is shared and dirty (173 entries). Another session has an **uncommitted** move of `src/honcho/` → `src/plugins/memory/honcho/`. A Codex app-server session was also editing while this review ran: `agent_chat_completion.rs`, `tests/company_os_routes.rs`, `human_preferences/`, and migration `20260924020000`.
- Six read-only reviewers (Sonnet) covered infra, structure, execution, memory, context and DB/tests. I then re-checked every P0 and most P1s against the code and the live process table.
- The reviewers' transcripts contain zero Edit or Write calls.
- Nothing was built, run, or tested. The launcher behaviour is traced from code plus read-only `ps` and `lsof` of the running stack. CI results for HEAD are unverifiable: local `main` is 43 commits ahead of `origin/main`, and `gh` returns 404 under the current account.
- This builds on `COMPANY_OS_HOSTILE_REVIEW_2026-09-22.md` and `COMPANY_OS_MARKET_REVIEW_2026-09-23.md`. Each prior claim was re-verified here rather than copied.

---

## Verdict

**The infra is not boring. The structure is a single crate with a plugin label. The kernel's quality is uneven: good ledger code sits next to unsafe execution plumbing.**

**Infra:**
- One command does start and reuse the stack. The launcher lock is real, and the console binds to localhost.
- `company-os down` cannot stop what `up` started: the detached supervisor restarts every child it kills.
- The readiness budget is being silently reverted from 240 s to 30 s in the working tree.
- The console's working directory changes after its first crash-restart.
- That working directory drives the worker's workspace root, the sandbox's writable root, and the approval store's location.

**Structure:**
- The kernel is `src/company_os`: 516 files, about 472k LOC. It imports the legacy `personal::EnhancedPersonalAgent` directly. The vendored `hermes-bridge` is linked unconditionally.
- The memory port trait that exists (`MemoryAdapter`) has zero callers.
- The 15 "plugin ring" features gate routes, not compilation.
- 45 of 113 top-level modules (about 40k LOC) are unreachable from `hsm_console`.

**Kernel quality:**
- The Postgres parts are solid: event-sourced task state with version checks, a lease-owned jobs table, hash-checked edits with a publication guard, and a replay-checked `memory_revs` ledger.
- The execution path around them is weak:
  - The approval store sits inside the agent's own writable workspace.
  - File tools have no jail by default.
  - The busiest model lane sends every tool round with swapped roles.
  - No lane uses prompt caching.
  - 1,402 `#[sqlx::test]` functions exist, but no CI job with a database runs them.

---

## Map

### Process graph (default `./company-os`)

```
./company-os                      node shim, UNTRACKED (not in any commit)
└─ bash scripts/company-os        MODIFIED; up|web|desktop|down|status
   ├─ up  → scripts/company-os-agentchat.sh   (readiness wrapper, MODIFIED)
   │        ├─ reuse if curl /api/company/health + /api/agent-chat-runtime OK
   │        └─ else: bash company-os-up.sh >"$STACK_LOG" 2>&1 &   (:317, truncates)
   │             trap cleanup INT TERM (:326) — no EXIT trap; fail() never kills STACK_PID
   │             poll 1 s × WAIT_SECS (:46 = 30 on disk, 240 at HEAD); then exit 0 → supervisor PPID=1
   │   scripts/company-os-up.sh  (1,660 lines, 136 env vars; the real supervisor)
   │        ├─ lock ~/.hsmii/company-os-<PORT>.launcher.lock/owner.pid  (keyed by port, not by DB)
   │        ├─ Postgres: $URL | Docker | Homebrew (:669-721; installs neither)
   │        ├─ cd $ROOT (:77) → cargo build + hsm_console --port 3847 (127.0.0.1)   [migrations on boot]
   │        ├─ beads projection/outbox workers (node, pid files; only if .env.br-bv.local)
   │        ├─ cd web/company-console (:1629) → `next dev -H 127.0.0.1 -p 3050`, HSM_OPERATOR_AUTH_OPEN=1 (:1641-1643)
   │        └─ supervise_company_os_children: while true, backoff 1→30 s, restarts console/Next/beads (:1451-1535)
   │             ↳ restarted hsm_console inherits cwd = web/company-console
   ├─ desktop → scripts/company-os-desktop.sh (UNTRACKED) → Zeron app
   │             Zeron itself spawns `scripts/company-os --no-open` (apps/zeron/src/main.rs:388-393); Darwin/arm64 only
   └─ down → agentchat.sh --stop → stop_repo_listeners (:211-227): lsof 5 ports, kill repo pids
              never reads owner.pid, never signals the supervisor, never stops Postgres/beads/ollama
```

Live, read-only evidence:
- Supervisor PID 19774 has PPID 1 and has been up 2 days 3 hours.
- Its child `hsm_console` (PID 22900) has been up 1 day 4 hours, so the child has been restarted at least once.
- The restarted child's cwd is `…/web/company-console`.

### `src/` buckets (top-level modules, compile-reachability from `src/bin/hsm_console.rs`)

| Bucket | Modules | LOC (approx) |
|---|---|---|
| Kernel (reachable) | `company_os` (472k), `tools` (49k), `harness` (23k), `llm`, `lcm`, `memory`, `skill*`, `persistence`, `runtime_control`, `council`, `consensus`… | ~590k |
| Open path | `console`, `observability`, `telemetry`, `policy_config`, `control_loop_metrics`, `personal` (12.6k; the legacy CLI-agent bundle *is* the default worker) | ~16k |
| Reachable research (pulled in through `personal`) | `eval`, `hyper_stigmergy`, `rlm`, `rlm_v2`, `federation`, `prolog_engine`, `ouroboros_compat`, `pi_ai_compat` | ~25.6k |
| Unreachable research | `autocontext`, `cass`, `dks`, `dream`, `mirofish`, `kuramoto`, `navigation`, `team_api`, `tenant`… (22 modules) | ~30.1k |
| Unreachable junk | `delegation`, `communication`, `loop_main`, `metrics`, 4× credentials systems, top-level `auth`, `scheduler`, `vault`… (22 modules) | ~10.1k |
| Plugins | `plugins::memory::honcho` (uncommitted move), `paperclip` (properly cfg-gated), `database` (legacy-roodb) | — |
| Vendor linked into the product | `external_integrations/hermes/hermes-bridge` (non-optional dependency, `Cargo.toml:61`) | — |

Method: grep-based use-graph over `crate::X`, `hyper_stigmergy::X` and `super::X`, collapsed to top-level modules.
- **Blind spot:** there are 73 `pub use` blocks in `lib.rs`, so a bare re-exported symbol can hide a use.
- **Spot checks:** `delegation`, `communication` and `loop_main` have 0 inbound references. `kuramoto` has one, from `src/bin/deep_test.rs`.
- **Difference from the prior review:** the 09-22 review counted 77 unreachable modules. Its definition was runtime-invocation; this one is compile-reachability, which gives 45.

### Honcho / HSM-II reachability from `company-os`

- **What it is.** "Honcho" here is **not** a Plastic Labs Honcho client. It is an in-process "Honcho-inspired" psych-profile deriver (`src/plugins/memory/honcho/mod.rs:1-5`) that calls local Ollama every `HSM_HONCHO_INTERVAL` turns (default 10) and writes JSON under `~/.hsmii/honcho/peers/<peer_id>.json`.
- **Compiled in, runtime-gated.** It is compiled into `hsm_console`, and the only importer on the open path is `EnhancedPersonalAgent` (`enhanced_agent.rs:846,2182`). The gate is the runtime flag `HSM_HONCHO`, default off.
- **At HEAD**, `load_or_create_memory` ran **unconditionally** on every `EnhancedPersonalAgent::initialize`, and the peer representation was injected into the system prompt when present. The uncommitted move gates both.
- **HTTP surface:** `/api/honcho/*` exists only in `personal_agent`, which requires the `legacy-binaries` feature.
- **Not in use here:** no `~/.hsmii/honcho` directory exists on this machine.
- **HSM-II research stack:** `hyper_stigmergy`, `rlm`, `prolog`, `federation` and `eval` are compile-reachable only because `personal` imports them for the default worker.

---

## P0 / P1 / P2

Every P0 below was re-verified in this session. The reviewer column says where each P1/P2 came from; ✔ means I re-checked it.

### P0

**P0-1: The agent can write its own approvals.** ✔
- **Where:**
  - `src/harness/control_plane.rs:34-36` sets the state dir to the **relative** path `.hsmii/runtime`; `:44` sets `approvals.json`.
  - `src/harness/approval.rs:73-90` (`evaluate_or_queue`): a stored `rules[].outcome` wins. Otherwise it queues and returns ``approval required for `{key}`; use /approve … allow <key>`` to the model.
  - `save()` is a non-atomic `fs::write` read-modify-write.
  - `src/tools/registry.rs:3199-3201` uses this for every `ToolPolicyDisposition::Prompt`.
- **Failure:**
  - The store resolves against the process cwd.
  - The default worker's workspace root is also `current_dir()` (`src/company_os/http_worker.rs:7187-7196`).
  - The Seatbelt profile grants read/write on cwd (`src/harness/posix_sandbox.rs:187-190,229`).
  - `.hsmii` is not in `deny_untrusted_workspace_path` (`src/tools/security.rs:611-640`).
  - So a denied call hands the model the exact key, and the model can write `{key, outcome:"allow"}` into a file inside its own workspace, then retry.
  - Live: `.hsmii/runtime/approvals.json` is 29,602 bytes, mode 0644, at the repo root.
  - Not exploited in this session (read-only review).
- **How it gets built:** a CLI convenience (`personal_agent`'s `/approve`) is reused as server policy, and a relative default path "works" when run from the repo root.
- **Fix:**
  - Land `f711b35d` (approvals moved to the ledger; branch `fix/review-p0s`, unmerged).
  - Until then, give the state dir an absolute path outside every workspace, and add `.hsmii` to both denylists.
- **Test:** a Prompt-disposition tool call is refused. The agent then writes an Allow rule through the `write` and `bash` tools. The retry must still be refused.

**P0-2: `company-os down` does not stop the stack.** ✔
- **Where:** `scripts/company-os-agentchat.sh:211-227` (`stop_repo_listeners`) against `scripts/company-os-up.sh:1451-1535` (`supervise_company_os_children`, `while true`).
- **Failure:**
  - `down` kills the port listeners. The detached supervisor (PPID 1) restarts them after 1 s of backoff.
  - The lock's `owner.pid` names the supervisor but is used only for acquisition.
  - Postgres, beads workers and ollama are never stopped.
  - Ctrl-C is unreachable in the default browser-open flow, because `agentchat.sh` has already exited.
- **How it gets built:** teardown is written against whatever `lsof` can see, not against the process that owns the graph.
- **Fix:** `down` TERMs `owner.pid`. The supervisor's own EXIT trap (`stop_console`, `up.sh:1185`) already tears down every child. Fall back to the ports only when the lock is stale.
- **Test:** real `up`, then `down`. Assert `kill -0 owner.pid` fails and no port re-opens within 35 s. There is none today. `company-os-launcher.test.sh` mocks `curl`, and `company-os-supervision.test.mjs` only signals the supervisor directly.

**P0-3: CI never runs the kernel's database tests.** ✔
- **Where:** there are 1,402 `#[sqlx::test]` functions in 226 files under `src/`.
  - `.github/workflows/company-os.yml` (the only job with `DATABASE_URL`, `:321-332`) runs `test --lib harness_constitution` (a name filter), the `company_os_sacred_loops` script and `webauthn_human_approval`.
  - The unfiltered `cargo test --lib` in `.github/workflows/ci-cognitive-infra.yml:126` has **no database service and no `DATABASE_URL`**.
  - Everything else is `cargo check --all-targets` (compile only).
- **Failure:** every "tested" claim for jobs, leases, approvals, memory review and task state is unproven.
  - `sqlx::test` needs `DATABASE_URL`, so those functions fail in that job or are never reached.
  - That job's results cannot be read: `gh` returns 404, and local `main` is 43 commits ahead of `origin`.
- **How it gets built:** idiomatic inline `#[sqlx::test]`, plus a CI list that was written when the module count was small.
- **Fix:** run `cargo-reliable.sh test --lib` against the Postgres service, sharded if linking needs it. Add a coverage-contract assertion that every `#[sqlx::test]` module falls inside an executed filter.
- **Test:** `company-os-ci-coverage-contract.test.mjs` fails when a `#[sqlx::test]` file is not covered.

**P0-4: The default worker lane sends every tool round with swapped roles.** ✔
- **Where:** `src/personal/enhanced_agent.rs:3124-3125, 3133-3134, 3153-3154, 3181-3182` push `("user", q)` and then `("assistant", r)` as **two** tuples. `src/ollama_client.rs:1145-1147` reads the history as `(user_msg, assistant_msg)` **pairs**.
- **Failure:** on every multi-round tool loop of the busiest lane, the literal strings `"user"` and `"assistant"` are sent as message content, and every real message shifts one slot.
- **How it gets built:** a role-tagged push pattern was copied into a positional-pair API. The correct form exists at `:2864-3060`.
- **Fix:** `f164ea5e` on `feat/harness-token-efficiency`, unmerged.
- **Test:** build the history after two tool rounds and assert that no message content equals `"user"` or `"assistant"`. Prove it goes red with one site reverted.

### P1

| # | path:symbol | Failure | Usual cause | Fix | Test | Src |
|---|---|---|---|---|---|---|
| 1 | `scripts/company-os-up.sh:77` (`cd $ROOT`), `:1629` (`cd $CC`), `:1484` (restart) | A restarted `hsm_console` inherits cwd `web/company-console`. The default worker workspace root (`http_worker.rs:7187-7196`), the Seatbelt read/write root and the relative `.hsmii/runtime` store all move. Pending approvals and rules vanish; workers now "work" in the console app. **Live: PID 22900 cwd = `web/company-console`.** | Spawning children from a shell whose cwd was changed for another child | Spawn every child in `(cd "$ROOT" && exec …)`. Resolve an absolute data dir at boot. Never derive policy from `current_dir()` | Supervision test: kill the console, assert the restarted child's cwd equals `$ROOT`. Unit test: `RuntimeConfig.state_dir.is_absolute()` | ✔ |
| 2 | `backups/hsm_company_os_20260922T004132.sql` (6.15 GB), `data/`, `world_state.bincode` at the repo root | On a first start the worker's workspace root is the checkout, so a tenant-A run can read a **plaintext multi-tenant `pg_dump`** through `read` or `bash`. This bypasses RLS entirely | Ops artefacts parked in the repo because it is gitignored | Move backups to `$HSMII_HOME/backups` (0700). Make the worker root a per-run clone, never the checkout | Worker run with the default root: `read backups/*.sql` must be refused | ✔ |
| 3 | `src/harness/thread_workspace.rs:33,85-91,212-224`; `src/tools/security.rs:555-596` | Workspace off by default (`HSM_THREAD_WORKSPACE`). Subagent runs pass `None` (`http_worker.rs:7189-7190`), so `resolve_tool_fs_path` returns any path. The denylist omits `~/.hsmii` (operator secret, credentials key, run-capability signing key) and `~/.config/gh` | Opt-in jail kept for developer convenience | Strict by default. No root means refuse. Add `.hsmii` and `.config/gh` | With empty env, `read ~/.hsmii/company-os-run-capability-signing.key` is refused | ✔ (exploit not executed) |
| 4 | `src/personal/enhanced_agent.rs:1738-1741` → process-global `ACTIVE_ROOT` (`thread_workspace.rs:37`) | Concurrent worker turns overwrite each other's jail root. The race-free `with_tool_workspace_root` (`:148-156`, tested at `:280-308`) is unused here | A global added first; the task-local API came later and never replaced it | Use the task-local scope | Two concurrent `handle_message` calls with different roots: no cross-read | exec reviewer, ✔ call site |
| 5 | `scripts/company-os-agentchat.sh:46` | Uncommitted edit reverts `WAIT_SECS` from 240 to 30. With `fail()` not killing `STACK_PID` and only an `INT TERM` trap (`:326`), a cold build is orphaned and a second start races it. `:317` truncates the first build's log | Shared-tree edits with no floor asserted | Keep 240, or signal readiness over a file descriptor. Add an EXIT trap. Append to the log | Assert the default is ≥ 240 in a test | ✔ |
| 6 | `src/company_os/mod.rs:414`, `native_runtime_adapter.rs:20`, `company_ralph.rs:24`, `trace_router.rs:219`; `crates/hsm-agent-adapters/src/ports.rs:63` | The kernel depends on the concrete `personal::EnhancedPersonalAgent` and `memory::HybridMemory`. The existing `MemoryAdapter` port (search-only) has **0 callers**. `hermes_bridge` is linked unconditionally (`Cargo.toml:61`, `enhanced_agent.rs:34`) | The legacy CLI agent became the default worker "for now" | Kernel calls go through `MemoryAdapter` and a `Worker` trait. Put `personal`, `hermes-bridge` and the research tree behind a cargo feature | `cargo tree -e no-dev -p hyper-stigmergy --no-default-features` shows no `hermes-bridge`. `grep -c personal:: src/company_os` = 0 | ✔ |
| 7 | `src/company_os/http_api/families.rs` (15 gates) against `src/company_os/mod.rs` (0 family gates); `src/tools/mod.rs:1441,1477,1487` | A "plugin" feature removes routes only. The module bodies and 12 of 15 families' tools stay compiled and registered | Surface gate shipped first (the Cargo.toml comment admits it) | Gate the `mod` declarations. Gate `register_all_tools` per family | Core-only build: a family type symbol must be absent | ✔ |
| 8 | `web/company-console/app/lib/agent-chat-server.ts:2306,2388`; `enhanced_agent.rs:3816-3828`; `crates/hsm-agent-provider-http/src/anthropic.rs:141-152`; `src/llm/client.rs:1618-1655` | No lane sends `cache_control`. The Console prompt has `Today is ${now}` in its **first sentence**. The worker's system prompt embeds a per-query ranked tool list with `[score=x]`, so every message has a unique prefix. `54b82903` now records cache tokens that will read 0 | Cache accounting added before the cache layout | Stable-first layout plus a breakpoint (branch `079a8dd0`/`9b7e3d6b`/`65c8675d`, flags default off). Move ranked tools after the breakpoint | Two turns 61 s apart must be byte-identical through the breakpoint | ✔ |
| 9 | `src/ollama_client.rs:1124-1190`, `src/llm/client.rs:1618-1655` | Reasoning, thinking and tool blocks are dropped across turns (the worker's tuple type has no slot; the gateway has no replay). AgentChat does preserve them (`executor.rs:994-1029`) | String-pair history API | Port `0ec8eb45` (not type-checked). Mirror the Anthropic replay from `anthropic.rs:99-129` | A round-trip test keeps signed thinking | context reviewer |
| 10 | `migrations/20250401120000__company_os.sql:78-90` (`governance_events_stored`) | No `seq`, no `UNIQUE(aggregate, version)`. Readers order by `created_at`, which ties under concurrency. Task state does this correctly (`company_task_state_events_aggregate_version_uq`) | First migration predates the aggregate pattern | Add `(company_id, seq bigserial)` and move the ordering call sites to it | Concurrent inserts give a strict total order | DB reviewer |
| 11 | `src/tools/shell_tools.rs:16` | Tool output is truncated inline at 100 KB. No path + size + tail offload on main (it exists on the branch, `95806595`) | Truncate first, offload never | Land the offload | A 1 MB output leaves a file path plus a tail in context | exec reviewer |

### P2

| path:symbol | Failure | Fix | Src |
|---|---|---|---|
| `src/tools/registry.rs:26,2497,2506`; `enhanced_agent.rs:3830-3834` | `HashMap` registry. `list_tools`/`get_schemas` return in iteration order, and the worker's fallback `take(rank_cap)` picks *which* tools are visible nondeterministically per process | `BTreeMap`, or sort | ✔ |
| `src/tools/registry.rs:270` (`execute(&self, params: Value)`) | Tool arguments are hand-parsed from `Value` and never validated against `parameters_schema()` | Validate before dispatch | exec |
| `src/tools/background_job_tool.rs:279`; `src/company_os/background_jobs.rs:558` | Delayed jobs `sleep` in-process. A crash marks them `Lost`, and they are never re-armed. The lease and `deliver_at` columns already exist | Sweep due `Scheduled` rows | exec |
| `migrations/20260915020000__background_jobs.sql` | No partial unique "one active job per slot". The cap is an advisory-lock count, which is race-safe, but it allows N same-slot jobs | Add it if the product wants the invariant | DB |
| `src/company_os/company_memory.rs:1140-1153`; `memory_review.rs:548-572` | Archive then hard-delete of a *committed* memory needs only the operator role, with no distinct reviewer (candidate approval does block self-review, `:313-319`) | Reuse the distinct-actor check | memory |
| `src/tools/company_tool_http.rs:73-77,135-139` | The bearer is gated by `ambient_bearer_admitted`; `x-hsm-principal-token` is attached unconditionally | Same gate | memory (not re-checked) |
| `src/company_os/company_memory_hybrid.rs:254-286,327,355,2441` | Vectors are written into the ledger row (bumping `updated_at`, no `model_id`). Embedding clients are `reqwest::Client::new()` with no timeout, fire-and-forget | Side table. Client with a timeout | memory + DB |
| `src/personal/enhanced_agent.rs:3126-3129` | Worker tool output is re-injected raw through `format!`. The Console lane fences it (`prompt-data-fence.ts`) | Reuse the fence | context |
| `src/company_os/trace2skill_bridge.rs:131-162` | `UnknownTool` falls into generic `tool_failure`, so harness bugs are not counted as such | Add an explicit class | DB |
| `company-os-api.bearer` (repo root) | A stale 65-byte bearer is committed in `75fef3884`/`78329726a` (branch `wip/working-tree-snapshot-20260731`, local only). It is **not** the live token: the live one is `~/.hsmii/company-os-api.bearer`, a different hash. The infra reviewer's "live token committed" P0 was wrong | Delete the file and the branch. Add a secret scan | ✔ |
| `external/company-os-desktop/crates/harness/src/company_auth.rs:1314-1340` | Desktop and web share `~/.hsmii/company-os-active-company.env` (good). With no active selection, the desktop falls back to env `HSM_COMPANY_ID` or a repo `.env.br-bv.local` found via compile-time `CARGO_MANIFEST_DIR`, while the web console has none, so the two can bind different companies | Require the active binding. Drop the compile-time path | ✔ |
| `src/harness/unified_memory.rs:321` | Unversioned `CREATE TABLE IF NOT EXISTS` against a `PgPool`, bypassing `_sqlx_migrations`. Zero callers today | Delete | DB |

**Explicitly not a finding.** "`python -c` escapes the sandbox" does not hold. The Seatbelt profile is `(deny default)` (`posix_sandbox.rs:218-232`), so interpreters inside `bash -c` get nothing bash does not. The boundary is the *roots it grants* (P1-1, P1-2, P0-1), not the argv policy (Permissive by default, `bash_policy.rs:9,31`, which is an audit label only).

---

## §7 checklist

| Mistake | Y/N | Evidence |
|---|---|---|
| God `src/` with plugins mixed into kernel | **Y** | `src/company_os` 516 files / 472k LOC; kernel → `personal::EnhancedPersonalAgent` (4 sites); `hermes-bridge` non-optional |
| Second memory system accidentally on the write path | **N** (Honcho off) / *adjacent Y* | `HSM_HONCHO` default off. But `~/.hsmii/MEMORY.md`/`USER.md` are injected unconditionally (`enhanced_agent.rs:773-785,1146-1163`), and vectors are written into ledger rows |
| System prompt used as permission layer | **Partial** | Skill routing explicitly disclaims authority (`agent_chat_skill_routing.rs:441,712`). The "never claim a send without a delivery receipt" rule (`prompt_prefix.rs:20`) has no code cross-check found (UNVERIFIED). The approval gate's *enforcement* is code, but its store is agent-writable (P0-1) |
| `.sh` is the public UX | **Y** | node shim → 3 bash layers; `company-os-up.sh` is 1,660 lines with 136 env vars |
| Docker required for hello-world | **N** | Homebrew Postgres fallback. The launcher installs neither (`up.sh:669-721`) |
| Eval harness wired into prod by import | **Y (compile) / N (routes)** | `src/eval` (11.5k LOC) is compile-reachable through `personal`; no route |
| Tool schema dump of every MCP server | **Partial** | AgentChat defers (turn 1 = `tool_search`, `executor.rs:285,723-738`). The worker registers MCP tools into `ToolRegistry` (`mcp_bridge.rs:376-410`) and ranks them into the prompt |
| Truncate logs instead of files | **Y** | `shell_tools.rs:16` truncates at 100 KB inline; no offload on main |
| Drop reasoning items | **Y** (worker, gateway) | `ollama_client.rs:1124-1190`, `llm/client.rs:1618-1655` |
| Shared VM / shared FS undocumented | **Y** | Global `ACTIVE_ROOT`; cwd-relative state; worker root = checkout; cwd drift after restart |
| Hand-written migrations in app code with no version table | **N** | `sqlx::migrate!` + `_sqlx_migrations` + an unpublished-migration guard (`crates/company-os-core/src/database.rs:95-137`); the one exception has no callers |
| `SELECT *` current_memory treated as SoR | **N** | Not found. `memory_revs` is append-only with a mutation-forbid trigger |
| Desktop and web use different workspace ids | **N** (P2 fallback) | Shared active binding file; the fallback diverges |
| Tests that only assert "model would have…" | **N** (not exhaustive) | 0 hits for `MockLlm`/`FakeLlm`/`scripted_response` |

---

## Dead / move / keep

Top-level modules, compile-reachability. The per-module inventory with LOC is in the structure reviewer's output. The groups:

| Verdict | Modules | ~LOC |
|---|---|---|
| **Delete** (0 inbound, or only dead binaries) | `analysis`, `clean`, `communication`, `conductor`, `delegation`, `disk_backed_vector_index`, `dspy_session`, `experiment`, `loop_main` (+ `LoopRuntime` re-export), `metrics`, `optimizer`, `reward`, `transaction_layer`, `world_controller`, `gepa`, `harness/unified_memory.rs::init_db` | ~4.8k |
| **Consolidate or delete** (duplicates of live `company_os` equivalents) | `credential_broker`, `credential_vault`, `credential_verifier`, `creds` (four credential systems), top-level `auth` (teamd only), top-level `scheduler` (integration_test only), `vault` | ~5.6k |
| **Move to `plugins/` or a research crate** (unreachable) | `autocontext`, `autonomous_team`, `batch_runner`, `bench`, `cass`, `dks`, `dream`, `dream_advisor`, `dspy`, `investigation_engine`, `kuramoto`, `metrics_dks_ext`, `mirofish`, `navigation`, `optimize_anything`, `outcome_inference`, `prolog_embedding_bridge`, `reasoning_braid`, `team_api`, `tenant`, `usage_tracker`, `tui_codex_style` | ~30.1k |
| **Move after cutting the `personal` fan-out** (reachable only through the legacy worker) | `eval`, `federation`, `hyper_stigmergy`, `ouroboros_compat`, `pi_ai_compat`, `prolog_engine`, `rlm`, `rlm_v2`, `plugins::memory::honcho`, `hermes-bridge` | ~25.6k |
| **Keep, gated** | `paperclip` (cfg), `database` (legacy-roodb), `email` (email-imap) | — |
| **Keep, split** | `personal` (12.6k; it *is* the default worker; split the worker core from the research imports), `company_os` (the six largest files are 5–10k lines each: `vcs_broker`, `http_worker`, `http_ops`, `work_package_api`, `http_companies`, `coding_worker_runtime`) | — |
| **Keep** | `tools`, `harness`, `llm`, `lcm`, `memory`, `skill*`, `persistence`, `runtime_control`, `console`, `observability`, `telemetry`, `policy_config`, `fs_atomic`, `flags`, `council`, `consensus`, … | — |
| **Dead config** | `config/hsm_harness.example.json`, `config/company-os-execution-harness.json`, `config/company-os-harness-constitution.json`: zero loaders in `.rs/.ts/.sh`. `config/company_os_harness/` is loaded only by an ops script. The root `config.json` is ambiguous | — |
| **Doc drift** | `src/personal/integrated_agent.rs:12` claims AutoContext and CASS are in the live chat path; both have 0 inbound references outside dead code | — |

---

## Honcho decision: **delete** (from this tree)

- It is not Honcho. It is an in-house psych-profile deriver that writes LLM output straight into `UserRepresentation`/`HybridMemory` with **no `evidence_ids` and no replay predicate** (`inference_worker.rs:175-213`). That is the opposite of the discipline `memory_review.rs`/`governance_revisions.rs` now enforce.
- Its storage is keyed by a free-string `msg.user_id` with no `company_id` (`enhanced_agent.rs:2195`, `inference_worker.rs:41`). Turning it on in a multi-tenant console is a cross-company bleed.
- A runtime env flag is not a plugin boundary. The kernel still imports it (`enhanced_agent.rs:846,2182`), which is exactly the §2 mistake. Nothing on the open path depends on it, and no `~/.hsmii/honcho` data exists.
- If real Honcho is wanted later, write a `MemoryAdapter` implementation (the port already exists at `crates/hsm-agent-adapters/src/ports.rs:63`, search-only) behind a cargo feature. Keyed by `(company_id, principal)`, with retrieval only and no SoR writes.
- The uncommitted `src/plugins/memory/honcho` move is fine as an interim containment step. It is not the end state.

---

## Test gaps (§6)

| Required test | Status | Evidence |
|---|---|---|
| Open path: up → URL 200 → down, no orphans | **MISSING** | `company-os-launcher.test.sh` mocks `curl`; `company-os-supervision.test.mjs` SIGTERMs the supervisor directly; nothing runs `down` against a live `supervise_company_os_children` |
| Job: backgrounds, second turn does not poll, result injected | **PARTIAL** | `background_jobs.rs::completion_survives_restart_with_its_delivery_receipt`, `detached_work/durable.rs::completed_result_survives_reconstruction_without_reexecution`; no end-to-end "lands → tick claims → next turn contains it". Neither runs in CI (P0-3) |
| Edit: two sessions cannot clobber | **EXISTS, not run in CI** | `agent_file_leases.rs::{conflict_matrix_and_case_insensitive_identity, stale_fence_cannot_release_or_renew_a_successor, rename_cannot_evade_a_lease_on_either_side}`; `file_tools.rs::stale_edit_preserves_another_writers_update` (the second writer is a raw `fs::write`) |
| Replay: events alone rebuild session state | **PARTIAL** | `crates/hsm-agent-runtime/tests/diagnostics_contract.rs::pure_projection_has_versioned_init_apply_view_and_watermark` covers the run-summary projection only |
| Memory adapter mocked, kernel passes with memory=noop | **MISSING** | No noop memory; the kernel does not depend on the port (P1-6) |
| Cache: two turns, identical prefix bytes through the breakpoint | **MISSING** | `prompt_prefix.rs:105-159` hashes the system literal only; there is no breakpoint to test (P1-8) |
| (added) Approval store not writable by the agent | **MISSING** | P0-1 |
| (added) Restarted child keeps cwd = `$ROOT` | **MISSING** | P1-1 |
| (added) Every `#[sqlx::test]` file is inside an executed CI filter | **MISSING** | P0-3 |

---

## Do not do

1. **Do not rewrite in a new framework** (Temporal, a Go supervisor, a new agent SDK). The Postgres layer is the asset: aggregate versions, leases, publication guards, `memory_revs`. Every P0 here is a plumbing defect around it that a rewrite would re-create, and each is fixable in a few hundred lines.
2. **Do not merge the memories.** Folding Honcho, `HybridMemory`, `MEMORY.md`, vectors and `memory_revs` into one "unified memory" (`src/harness/unified_memory.rs` already tried) destroys the one property that matters: `memory_revs` is replay-checked SoR and everything else is a cache. Keep one SoR and put caches behind `MemoryAdapter`.
3. **Do not "just add middleware".** No new approval, jail or cache middleware layer on top of `ToolRegistry`. A new layer cannot fix the P0s because each is a *default*: a relative state dir, a jail that is off, cwd inherited from the wrong shell, an unsorted registry. Change the defaults and delete the fallbacks. Do not wrap them.

---

**Not verified in this session:** no builds, tests or launcher runs. The approval self-write (P0-1) and the secret read (P1-3) are traced from code, not exploited. CI state for HEAD is unknown (43 commits unpushed; `gh` 404). P2 rows marked with a reviewer name were not re-checked by me. The live `approvals.json` contents were not read.
