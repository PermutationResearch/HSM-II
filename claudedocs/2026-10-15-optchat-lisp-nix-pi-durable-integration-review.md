# OptChat, Living World (Lisp), Nix and Pi Durable: integration review

Date: 2026-10-15. Reviewed ref: `origin/main` 11cd0c4a. The local checkout's branch
`feat/durable-chat-summary-memory` is 667 commits behind `origin/main` and was not used.

Read-only review. No code was changed.

## Verdict

The **governance spine is sound**: every effect is checked in layers.
1. A signed run grant sets the ceiling, derived from the task `step_policy`.
2. The world adds its own standing grants.
3. DB triggers allow only a human to decide.
4. Pi Durable authorizes and settles every Company OS call.

The weak points are elsewhere, in four places:

1. **Pi Durable's tool list does not match the grant it receives.** A normal bot task can call almost none of the Company OS tools the Worker advertises.
2. **There are three OptChat ports.** Only the JS one follows the current algorithm, and the shared contract tests check constants, not behaviour.
3. **Memory is not shared.** OptChat logs, Pi Durable memory and world events never reach company memory, search or intelligence signals. What one agent learns stays inside that agent.
4. **The docs and agent guidance lag the code.** For example, the MCP operating contract steers agents to the JSON application kernel and never mentions the Lisp world.

Nix is a working opt-in pilot, but no hook, script, CI job or worker uses it.

## How the pieces actually connect today

```text
                 Human (Console /workspace/world, Zeron desktop*)          *native code not in this repo
                        │ owner/admin decides definitions, grants
                        ▼
  ┌──────────────────────── Company OS (Rust, Postgres = authority) ────────────────────────┐
  │ task(step_policy) ─▶ run grant (signed ceiling) ─▶ capability-actions authorize/settle  │
  │        │                                                                                 │
  │        ├─ /world/*  ── crates/company-os-world (Lisp kernel, fuel-bounded, no I/O)      │
  │        │     └─ company_world_events ─▶ /world/projection ─┐                             │
  │        │     └─ call failure ─▶ world_repairs ─▶ Beads (opt-in worker, never run live)   │
  │        ├─ /extensions/applications ── JSON application kernel (separate, unrelated)      │
  │        ├─ POST …/agent-chat ── chat_memory.rs (Rust OptChat port, re-folds every turn)   │
  │        └─ external adapter runtime=pi_durable ──POST /wake──┐                            │
  │                                                              │                           │
  │ company_memory_entries / search / intelligence_signals  ◀── nothing from the boxes above │
  └──────────────────────────────────────────────────────────────┼───────────────────────────┘
                                                                 ▼
         Pi Durable Worker/DO (TS OptChat port, world tools, steward observer) ◀─┘ projection
         Terminal durable (JS OptChat reference, opt-in world sync, no Company OS governance)
         Nix dev shell (pinned toolchain; nothing invokes it)
```

## Findings by severity

Labels: **[V]** = I re-checked the code myself. **[A]** = reported by a trace agent with file:line evidence, but not re-checked by me.

### High

1. **Pi Durable advertises tools its grant forbids.** [V]
   - The base grant's `mcp_tools` leave out `company_os_call_tool` (`crates/company-os-run-capability/src/lib.rs:558-575`).
   - Its scopes are only `company_os:tasks` and `company_os:provider_evidence` (`:593-596`).
   - Its `risk_ceiling` is 0.65 (`:629`).
   - The Worker calls `company_os_call_tool` at risk 0.7 (`services/companyos-pi-durable/src/agent.ts:365-370`).
   - `company_os:tools` and the world tools are added only when the task is world-origin (`desktop.rs:29-57`).
   - Result: a bot on an ordinary task can effectively describe tools and nothing more.
   - Fix: define a Pi tool and scope profile in the issuer, or cut the Worker's tool set to the grant. Then add a test that runs the Worker against the real Rust grant.
2. **A denial that carries an approval request is treated as final.** [V]
   - The host answers a ceiling denial with `200 deny` plus `approval_request_id` and a `decide_path` (`src/company_os/run_capability_actions.rs:1840-1852`).
   - The TS client keeps the id but classifies it as `deny` (`services/companyos-pi-durable/src/company-os.ts:290-298`). So no approval pause is recorded and no continuation follows.
   - A self-update hitting this path marks its version `rejected` [A] (`self-update.ts:342`).
   - Fix: treat `deny` + `approval_request_id` as `require_approval`.
3. **Self-update cannot work for bot agents.** [V; cause corrected on 2026-10-15 during the fix]
   - Correction: the name regex is not the cause. A bot's Durable Object is *addressed* as `bot:<company>:<agent>`, but `wake` names it `bot-<agent uuid>`, which passes `AGENT_NAME`.
   - The real cause: a version is activated only by the operator route `/agents/:name/self-updates/:v/activate`. That route addresses objects by name (`idFromName(name)`), so it can never reach a bot's object, and it is off by default (`ALLOW_LEGACY_OPERATOR_AGENTS`). Nothing re-asks for approval on a bot wake. So a bot could propose, and a person could approve, but the version could never activate.
   - Fix applied on `fix/pi-durable-grant-contract`: bots are no longer offered `self_update_*`, and the governance prompt no longer describes it to them.
4. **Two application kernels, and the agent guidance points away from one of them.** [V]
   - The Lisp world (`/world/*`, `crates/company-os-world`) and the JSON application kernel (`/extensions/applications`) share no storage, grants or approvals.
   - Neither doc mentions the other.
   - The MCP operating contract says "do not invent a Lisp worker", and its only application lane is `company_os_application` (`services/company-os-mcp-server/src/operating-contract.ts:3-5`). It never mentions the world tools.
   - Fix: add a decision table for when to use each kernel to both docs and to the operating contract.
5. **No live end-to-end world repair cycle has run.** [A]
   - The repair loop is closed in code: failure → episode → Beads → candidate → human decision → verification → settlement.
   - But `artifacts/world-repair/VERIFICATION.md` disclaims a live cycle, and `PENDING_PI_WAKE.md` is on HOLD.

### Medium

6. **The three OptChat ports diverge.** [V for Rust ranking, single ceiling and bare-byte counting; A for TS]
   - JS (`memory-core.mjs`) follows the current design:
     - It ranks pairs by their last message, `(T-last)/2^l`.
     - It reduces in batches from 128K down to 64K.
     - It counts rendered view bytes.
     - It persists the view and keeps a 32K compactor view.
   - TS (`optchat/memory.ts:467-494`) and Rust (`chat_memory.rs:309-337`) differ:
     - They rank pairs by their first message, `/2^(l+2)`.
     - They merge against a single ceiling.
     - They count bare text bytes.
   - Effect: once over budget, every append rewrites old prefix lines. This defeats the prompt cache.
   - Rust also re-folds from message 0 every turn instead of persisting the layout.
   - The parked design in memory `optchat-unify-parked-2026-10-14` is still valid.
7. **The contract tests do not test behaviour.** [A]
   - `optchat.v1.json` has no fields for ranking, batch target, compactor budget or tool names.
   - The TS "world key" test compares the JSON to a literal copy of itself.
   - Rust has no conformance test.
8. **The contract file contradicts the code about Rust.** [V]
   - `optchat.v1.json` calls the server's `chat_thread_summary_nodes` "not OptChat" and lists only the two JS/TS implementations.
   - But `chat_memory.rs` is a live OptChat port. It serves `POST …/agent-chat` and bot-team rooms [A for the call sites].
9. **The legacy summary tree still grows.** [V]
   - `CHAT_MEMORY.md:83-87` says companion threads "write no new `chat_thread_summary_nodes`".
   - But `chat_history.rs:513-514` still calls `append_pairwise_summaries_tx` on every assistant message.
   - `http_companies.rs:5034` then overwrites `summary_context` with the new view. The writes are wasted.
10. **Memory is isolated.** [V]
    - `conversation_memory_*` is referenced only by `chat_memory_store.rs` and its test.
    - Pi Durable has no memory-search or memory-append tool.
    - `persist_signals` (`intelligence_signals.rs:117`) has no caller anywhere.
    - World events never reach company memory, search or signals.
    - This is the main "not interconnected" gap. Two pieces of HSM-II intelligence, memory and signals, are not fed by any of the new subsystems.
11. **Pi Durable sits outside the runtime manifest and reports no cost.** [A]
    - It runs only through the generic external adapter (`runtime=pi_durable`), with `emits_usage_or_cost:false`.
    - Its model is pinned in `wrangler.toml` and must match the agent config exactly.
    - Its API key is a Worker secret, not a vault credential.
    - Wake `context`, `skills` and `instructions_bundle` are sent but ignored.
12. **Duplicated runtimes.** [A]
    - `services/companyos-durable` (terminal) and `services/companyos-pi-durable` (Cloudflare) each carry their own OptChat, prompts and world sync.
    - They pin `@earendil-works/pi-ai` 1.0.0 and 1.0.4 respectively [V].
    - The terminal's "Company OS tool gate" is a local model judge, not Company OS governance.
13. **The HSM-II research core is live in one place only.** [A]
    - The native worker's `EnhancedPersonalAgent` (`http_worker.rs:6836`) keeps a per-`HSMII_HOME` file hypergraph with no tenant, beside the Postgres ledger.
    - `operating-loop.md` promises Council/Debate, a framing gate and `phase_failure` hypergraph signals. None of these exist in `company_os`.

### Low

14. **Nix is not wired in.** [V]
    - Only `scripts/dev-shell.sh`, its test and `scripts/agent-bin/git` reference it.
    - Its versions (Rust 1.95, Node 24, Python 3.13) match nothing else [A]:
      - The MSRV is 1.84.
      - CI uses floating `stable` (plus 1.97 in one job), Node 22 and Python 3.11.
      - Docker uses `rust:1.93`.
      - No `rust-toolchain.toml` or `.nvmrc` exists.
      - `companyos-pi-durable` has no `engines` field, no pinned wrangler and no CI job.
15. **Stale docs.** [V/A]
    - `LIVING_WORLD.md` and `LIVING_WORLD_INTEGRATION.md` still say "plan", "unmerged" and `feat/living-world`. They list the world projection and the steward as TODO, but both are built. The steward is now observer-only.
    - `LIVING_WORLD.md` names `tests/company_os_living_world.rs`, which does not exist.
    - `OPTCHAT_CACHE.md` describes the JS gaps that 0784b69a closed.
    - `PI_DURABLE_OBJECT.md` calls the terminal port "a sketch with no summary tree".
    - The Pi Durable README says 80 tests; 101 ran.
16. **Gating leak.** [A] `mod world_http` is ungated, and core settlement code calls into it. This bends the PLUGIN_RING "flat families" rule.
17. **Unused alias.** [A] `company_world_repair` is in the world grant, but no MCP tool exists for it.

## What is solid

- **Grant layering:** the task `step_policy` derives the grant ceiling (`world_builder_capability.rs`, `agent_runs.rs:628`), and the world's standing grants and DB decider triggers sit on top.
- **Pi Durable authority path:** every effectful Company OS call goes authorize → bound call → settle. Interrupted approved calls become `uncertain` and are never replayed.
- **World projection into OptChat:** both agent ports do it idempotently, keyed `world:<event id>`, with the cursor committed in the same transaction.
- **Living world in `full`:** it is a workspace member, behind `living-world` (R2b), and Console routes all hit existing Rust handlers.

## Verification run in this review

| Check | Result |
|---|---|
| `services/companyos-pi-durable`: `npx vitest run` (clean `origin/main` worktree) | **101/101 passed**, 10 files |
| `services/companyos-pi-durable`: `npx tsc --noEmit` | passed (exit 0) |
| `services/companyos-durable`: `node --test *.test.mjs` | **118/118 passed** |
| Rust (`cargo check`/`test`) | **not run**: `/` has 4.3 GiB free, and Rust builds are serialized on this machine |
| Live Worker ↔ host, live repair cycle, provider cache hits | not run (no deployment exists) |

The green JS/TS suites do not cover findings 1–3 or 6–7. Their fake host returns 403/202 where the real host returns `200 deny`, and the contract tests do not exercise ranking.

## Recommended order

1. **Pi Durable ↔ grant contract** (findings 1–3). It is small and security-relevant, and the Worker is useless for normal tasks without it.
2. **OptChat unification** (findings 6–9). Use the parked design plus a shared golden fixture, and fix the contract file and `CHAT_MEMORY.md`.
3. **Agent guidance and docs truth pass** (findings 4, 15): a decision table for world vs application kernel, and status refreshes.
4. **Decided 2026-10-15: memory bridge** (finding 10). Should OptChat nodes, Pi Durable summaries and world events feed `company_memory_entries`, search and `intelligence_signals`? Through a governed append, or a promotion step?
5. **Decision needed: the HSM-II file world** (finding 13). Make it per-company and ledger-backed, or disable it in the Company OS path. Then amend `operating-loop.md`.
6. **Nix**: adopt the flake in hooks and CI, or add `rust-toolchain.toml`, `.nvmrc` and `engines` and keep Nix optional.

## Decision: memory bridge (2026-10-15)

Project company-relevant **outcomes** into company memory, search and signals. Do not feed them raw traces.

| Source | Rule |
|---|---|
| OptChat summaries | Stay runtime memory. At most, project a short "what changed for the company" slice, attributed to the run and its principal. Never copy the tree. |
| Pi Durable history | Same. Company OS already holds the run receipt and the receipts of its effects. |
| World events | Become a company event (receipted, principal-attributed) only when they change company state. |

Signals must be actionable: "task failed for reason X" or "approval pending".

State on `origin/main`:
- Already true: world mutations write governed receipts (`world_http.rs` → `record_governed_receipt_tx`).
- Gaps:
  - `persist_signals` has no caller.
  - The intelligence snapshot reads no world or run outcomes.
  - No run-outcome projection into memory exists.
