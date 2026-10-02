# omp² shape review: Company OS harness at HEAD c8ca7073 (2026-10-01)

**Scope.** This review follows the omp² brief: structure, state, runtime, control plane, inference, tools, interface, quality, extensibility and stack. HEAD has not moved since the 09-29, 09-30 and 10-01 reviews, so this report builds on them. They are cited as `[H-09-30]` (`HARNESS_SYSTEMS_REVIEW_2026-09-30.md`), `[COS-10-01]` (`COMPANY_OS_SYSTEMS_REVIEW_2026-10-01.md`) and `[REPO-10-01]` (`REPO_STRUCTURE_REVIEW_2026-10-01.md`).

**New in this pass.** Two read-only sweeps, which read only via `git show HEAD:`:
- extension state, the rewind semantics, and the inventory of stores and globals;
- the console as a controller, and the transcript protocol.

I also re-read the carried-over P0 lines myself (marked **[v]**).

**Not done.** The structure/god-file sweep and the inference/compat sweep were stopped before they returned, because the usage limit was reached. §1 and §5 therefore rest on the earlier reports and the file-size census, not on fresh reading. Nothing was built, run or tested.

---

### 1. One-line verdict

This is **omp1 with an omp² kernel sitting unused beside it**. The effects layer (claim-before-execute WAL, sealed guardrail contract, RLS ledger) is omp²-grade. The session layer is still a while-loop that rebuilds every turn from 20 text rows. `session_kernel`, which already implements the journal, rewind and fork correctly, has no production callers.

### 2. Envelope scorecard

| Stress case | Supported by structure? | Evidence | Gap |
|---|---|---|---|
| Multiplexed workspace | Partial | Postgres aggregates under RLS. Process globals: `harness/thread_workspace.rs:65` `ACTIVE_ROOT`, `tools/browser_tools.rs:27` `LAST_BROWSER_SESSION`, `detached_work.rs:40` `HOST` | Process-wide mutable state shared by every agent. The executor control token is shared too [REPO-10-01 N1]. |
| Remote driver | No | `cli-proxy-server.ts:8-20` **[v]** injects the host bearer for any 32+ character token. CLI grant bookkeeping is TS memory (`cli-auth-broker.ts:30,37`). | No per-device identity on main. The fix sits on unmerged branches. |
| Spectator | Partial | `run_steer.rs:1276` attach SSE over `hsm-session-mux`, with explicit `Gap`/`Closed`, receipted | Covers only coding-worker and PTY lanes. Chat has no stream: the observer is a no-op (`http_companies.rs:5474` **[v]**). No viewer-only principal or scope. |
| Factorio | No | Kill switch not read by chat **[v]** (0 hits in `http_companies.rs` and `agent_chat_queue.rs`). Self-decidable approvals (`tool_call_approvals.rs:344-353` **[v]**). HITL self-promotion (`hitl_scheduler.rs:39,989` **[v]**). | Each autonomy gate has an open second path. |

### 3. Five consequences audit

1. **One authoritative session: FAIL.**
   - There are at least 7 stores for one chat turn: `chat_thread_messages`, `run_execution_events`, `company_tool_cycle_checkpoints`, `agent_runs`, `agent_run_traces`, `DialogueStore` NDJSON, and prompt receipts. Only `chat_thread_messages` is folded back into the turn, and only as `LIMIT 20` text (`http_companies.rs:5054` **[v]**).
   - Every turn starts from `DurableTurnCursor::fresh()` (`:5424` **[v]**).
2. **Trusted control plane: PARTIAL.**
   - Rust admission is real.
   - The Next server authors the tool policy (`agent-chat-server.ts:2745-2800`) and runs intent routing that has no Rust equivalent (`:287-655`).
   - The Next server owns the run `loop_state` transition table (`runtime-contract.ts:176`) and the content-safety policy.
3. **Bounded work: PARTIAL.**
   - In place: per-turn cap, 32 calls, run-tree USD ceiling, `AbortOnDrop`.
   - Missing:
     - The handler has no settle-on-drop, so the thread wedges for at least an hour (`agent_chat_queue.rs:313-324`) [H-09-30 R9]. There is still no spawn or Drop guard in `http_companies.rs` **[v]**.
     - `ToolContext` carries no cancellation token.
     - Chat is not registered with `run_steer`.
4. **Explicit compatibility: FAIL.**
   - `ProviderCapabilityRegistry::new` is called only in tests (`session_kernel/capability.rs:371-430` **[v]**).
   - The production `HttpChatService` sends no `tool_choice` (0 hits **[v]**) and detects truncation only from `"length"` (`agent_transport_adapter.rs:1174` **[v]**).
   - There are two codec stacks, and the root crate does not depend on `hsm-agent-provider-http` [H-09-30].
5. **Views are projections: FAIL.**
   - The console invents its own sequence (`WorkspaceRightRail.tsx:1777`), dedups on `text.slice(0,40)`, creates tasks and persists turns from the client (`use-agent-chat-session-controller.ts:~175-212`), and writes `agent_chat_turns.jsonl` (`agent-chat-continual-stack.ts:381`).
   - The Rust `personal_agent` TUI (`tui_codex_style.rs:585`) owns its own message vector and agent loop.

### 4. Structure map

| Module | Responsibility | Owns truth? | Risk |
|---|---|---|---|
| `crates/company-os-core`, guardrail contract, `tool_cycle_journal.rs` | Effects admission and WAL | Yes (effects) | Low. This is the best seam in the tree. |
| `crates/hsm-agent-runtime/src/session_kernel` | Journal fold, rewind, fork, DirectorStack, JobRegistry, capability registry | Designed to, but no production callers | **High.** The right design is sitting unused. |
| `src/company_os/http_companies.rs` (6.1k lines) | AgentChat route, history rebuild, settle, PINNED tool list | De facto session owner | **High.** Route plus policy plus state in one file. |
| `src/company_os/agent_transport_adapter.rs` | Production provider codec | Owns inference | High. This is the second codec. |
| `src/personal/enhanced_agent.rs` (5.2k lines) | Worker lane loop: scrapes JSON from prose, in-loop policy | Owns its conversation in memory | High. This is a second agent loop [H-09-30 §3a]. |
| `src/tools/registry.rs` (10k lines), `tools/mod.rs` | Tool registry, effect classes, schemas | Yes (tool policy) | High. God file. Effect class is assigned by name (`mod.rs:625` **[v]**). |
| `src/main.rs` (15k lines), `http_worker.rs` (9.2k), `http_ops.rs` (8.9k) | Composition plus routes plus lifecycle | Mixed | God files. Not re-classified this pass. |
| `extension_*` (Postgres `company_extension_state`) | Extension KV with CAS | Yes, as a **flat latest-value** store | **Medium-high.** Breaks under fork (see §6). |
| `DialogueStore` (`dialogue_store.rs`) | Hash-chained NDJSON conversation | Yes, for the CLI/coder path only | A third conversation authority. Rewind moves a leaf pointer. |
| `web/company-console` server TS (`agent-chat-server.ts` 4,989 lines, `agent-chat-stream-server.ts` 3,074) | Intent routing, tool policy, safety, narrator LLM, loop-state table, CLI grants | **Yes, sole authority for several decisions** | **High.** This is the second control plane. |
| `src/api/mod.rs` + `harness/approval.rs` JSON store | `hsm_api`/`personal_agent` approvals | A second approval authority [H-09-30 C3] | Medium. It is an omp1 shadow. |

### 5. Critical findings (severity-ordered)

1. **P0: Approvals are self-decidable.**
   - Where: `tool_call_approvals.rs:344-353` **[v]**.
   - The separation check compares a `run:<uuid>` requester with the actor's principal name, so it never fires. `required_authority` is written only by a test (`:618` **[v]**).
   - Failure mode: any `company_os:tools` principal approves its own effects.
   - Fix: derive `required_authority` from the effect class when the request is created. The decider must be a `human_membership` principal, enforced in SQL.
2. **P0: Effect class is laundered by the dyn wrapper.**
   - Where: `tools/mod.rs:625-626` **[v]** classes `company_tool_call` and `company_tools_batch` as `database_mutation`.
   - Fix: take the stricter of the wrapper's class and the target descriptor's class.
3. **P0: Unreviewed instruction-plane writes.**
   - Where: `agents.rs:2218-2225,2484` **[v]** treats a note as an overlay based on caller-set `meta.kind`, with no promote check.
   - Fix: an append-only overlay event table, with the renderer reading only promoted rows.
4. **P0: Autonomy self-promotes.**
   - Where: `hitl_scheduler.rs:39,989` **[v]**. Three self-recorded overrides flip the mode to auto, which maps to Allow.
   - Fix: a learned flip only writes a proposal, and a human approves it.
5. **P0: Stop does not stop chat.** The kill switch, `lock_company_capacity_tx` and `cancel_requested_at` have 0 hits in the chat lane **[v]**.
   - Fix: one company-rooted cancellation tree that every lane registers with.
6. **P0: The cli-proxy lends the host bearer.**
   - Where: `cli-proxy-server.ts:8-20` **[v]**.
   - Nuance: it also forwards the caller's token as `x-hsm-principal-token`, so exposure depends on which host routes ignore that header. Cross-tenant listing comes from [REPO-09-30 C1] and was not re-probed.
   - Fix: the per-device CLI grant (spec fe62907e), and delete the proxy bearer path.
7. **P0 (availability): No settle-on-drop.** A disconnect leaves the run `running`, and the thread then refuses new turns until the reaper (at least 3600s) [H-09-30 R9].
8. **P1: Session state is not derivable.**
   - Where: no-op observer `http_companies.rs:5474`, `LIMIT 20` at `:5054`, `fresh()` at `:5424` **[v]**.
   - Fix: replace the observer with a `SessionEvent` journal appender via `src/company_os/session_kernel.rs`.
9. **P1 (new): Extension state is a flat, non-rewindable store.**
   - The primary key is `(company, extension, namespace, key)`, with no session, run or seq column (`migrations/20260811072000__extension_state_and_artifacts.sql:9-22`). Writes are CAS in place (`extension_state.rs:364-520`).
   - Receipts omit the value (`extension_state.rs:238-272`), so the state cannot be rebuilt from events.
   - Effects deduplicate on `(company, extension, idempotency_key)` (`extension_effects.rs:598-625`), which is not fork-scoped.
   - The SDK has no state API (`hsm-extension-sdk/src/lib.rs:182-190`). This is exactly the Pi failure mode.
   - Fix: make extension state a session-journal event kind, keyed by session and seq, and fold it in `SessionAggregate`.
10. **P1 (new): The console is a second control plane.**
    - TS is the sole authority for intent routing (`agent-chat-server.ts:287-655`), chat-to-task mutation parsing (`:715-1150`), and the run loop-state transition table (`runtime-contract.ts:176`).
    - TS authors the tool policy (`:2745-2800`). It runs a narrator LLM and a direct-provider LLM with its own retry (`agent-chat-stream-server.ts:1340-1360`).
    - The passport policy lists differ between TS and Rust (`company-passport.ts:620-640` vs `http_onboarding.rs:484-492`, where TS omits `publish_campaign` and `payout`).
    - Fix: move each of these into Rust behind one route. The console only renders.
11. **P1 (new): Three conversation authorities, and the kernel's rewind is the only real one.**
    - `DialogueStore` rewind moves `active_leaf` (`dialogue_store.rs:349-358`), and fork copies a prefix (`:391-428`).
    - `session_kernel` rewind re-replays the journal (`aggregate.rs:496-517`), which is correct, and is unused.
    - AgentChat has neither.
12. **P1: One inference codec, wired capabilities, typed stop reasons.** Unchanged [H-09-30 §5].
13. **P1: Worker lane is a second loop.** It scrapes `{"tool":…}` from prose (`enhanced_agent.rs:4477-4505`) [H-09-30 W1-W3].

### 6. State and rewind proof points: what breaks today

- **Rewinding a chat thread:** there is no operation for it. Rewind and fork are `PreviewOnly` (`operator.rs:324,366,373` **[v]**).
- **A fork that replays an extension effect** hits the prior idempotency row and gets no fresh effect. Extension KV keeps its post-fork values, while `session:read` shows the rewound dialogue (`dialogue_api.rs:698-710`). The extension sees conversation A and state B.
- **Detached tool calls** in the process-global `HOST` (`detached_work.rs:40`) survive a rewind and land in the wrong branch.
- **These globals are wrong after a fork:**
  - live MCP sessions keyed by `(company, name)` (`mcp_lifecycle.rs:95`), shared across forks;
  - `ACTIVE_ROOT` and `LAST_BROWSER_SESSION`;
  - the steer `SESSIONS`, `BOUNDARIES` and `OUTPUTS` maps (`run_steer.rs:134,147,971`).
- **Resuming after a restart:** turn N+1 sees 20 text rows. Tool calls, refusals, truncation and compaction are lost.
- **Tests:** no fork, rewind or replay test combines extensions, subagents or todos with a production AgentChat path. The kernel's rewind/fork test uses `Label` events only (`aggregate.rs:732-762`).

### 7. Code quality gates (before claiming omp²)

1. Main passes its own gates. `company-os-mutation-auth-inventory.mjs --check` and `…receipt-coverage.mjs --check` exit 1 on a clean export [REPO-10-01].
2. All sqlx test targets are required in CI. Today 43 of 46 never run [REPO-09-30 C3].
3. The root crate compiles with tests on the integration branch. The fixes on the 43 unmerged branches are UNCOMPILED there.
4. A regression test per P0 that fails with the fix removed: settle-on-drop, `AbortOnDrop`, the approval decider, the overlay promote check, and the kill switch in chat.
5. A fork/rewind property test that runs on the production chat path with an effectful tool and an extension state write. It must assert no re-issued effect and that the state equals the fold.
6. Deletions:
   - the `src/api` + `harness/approval.rs` approval store;
   - the second codec, or `HttpChatService` becomes a thin shell over provider-http;
   - the worker JSON scraper;
   - `edit_resolve_apply`/`pi_edit` as separate edit primitives;
   - the global runtime SSE stream.

### 8. Ranked work list

1. **Merge train, not another review.** Land `red-ci-gates`, then `cli-human-grants`, then one integration branch carrying the cos-delta P0 fixes (`fix/cos-review-gaps-2026-10-01` ⊇ `fix/cos-delta-p0s`) [REPO-10-01].
2. Settle-on-drop in AgentChat (P0 #7).
3. Human-only deciders as SQL invariants, and effect class from the target (P0 #1, #2, #4).
4. One instruction plane, from promoted overlay events only (P0 #3).
5. One company-rooted cancellation tree (P0 #5).
6. **Wire `session_kernel` into AgentChat.** Make the observer the journal appender, use a thread-stable session id, and make `chat_thread_messages` a projection.
7. Put extension state into the journal as session-keyed events, and scope extension effect idempotency by branch.
8. Move console decisions into Rust: intent routing, tool policy, loop-state table, safety, passport policy. Generate the TS types from Rust. The console becomes a reducer over one `after_seq` stream.
9. One codec over provider-http, with `ProviderCapabilityRegistry` loaded from a declarative rule file.
10. Retire the worker loop onto `ProviderTurnExecutor`.

### 9. Explicit non-goals observed (what this tree optimizes for that omp² does not)

- **Breadth of subsystems over state truth:** about 740k lines of Rust, research modules (hyper_stigmergy, kuramoto, mirofish, dspy, gepa) compiled into the monolith, and 40+ crates.
- **More fix branches than merges.** Each review spawns another branch, and main does not move.
- **Console UX that works by owning decisions** (intent regexes, a narrator LLM, client-side task creation) instead of projecting host state.
- **A large tool surface:** 22 pinned tools against 8 the contract allows, plus catalog and MCP tools, with no schema validator.
- **Governance policy expressed as prompt text** (fences, refusal prose, overlays) where it should be a type or a constraint.

---

*Company OS requires complexity to be owned once, in the core, so every view and extension is a projection — not a participant in truth.*
