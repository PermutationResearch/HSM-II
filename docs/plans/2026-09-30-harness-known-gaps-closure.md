# Harness known-gaps closure plan (2026-09-30)

**Source:**
- the review `claudedocs/HARNESS_SYSTEMS_REVIEW_2026-09-30.md` (untracked);
- the atlas list `KNOWN_GAPS` in `web_interface/company-os-harness-atlas.js`.

**Base:** `main` at `9bbde2c6`.

**Completion rule:** a gap is closed only when all of the following hold:
1. Its fix has landed.
2. A regression test was shown to fail without the fix.
3. The listed verification command passed in the session that claims it.
4. The atlas entry was removed, or its row was flipped back to native, in the same change. The atlas test enforces the counts.

## Wave 0: preconditions (blocking)

Nothing in waves 1–3 can be verified until these hold.

1. **Disk and memory.**
   - As of 2026-09-30, free disk is 1.9 GiB and swap is 5.3 of 6 GiB.
   - A root `cargo check --lib --tests` needs about 10 GiB free and no concurrent rustc from other sessions (see memory `reference-swap-eats-disk-root-test-check`).
   - Free space by moving passive data to `/Volumes/LaCie` as verified tars. Never delete work. The user approves what moves.
2. **Main must compile.** `f35634e7`, `984452f0` and `c60a41c1` merged into `main` without a root-crate compile. Every wave branches from `main`, so first run:
   - `bash scripts/cargo-reliable.sh check --lib --tests`
   - the transport and runtime suites (`cargo test -p hsm-agent-transport -p hsm-agent-runtime`)

   Fix whatever is red on its own branch before starting wave 1.
3. **Isolation.** Each wave works in its own worktree under `.claude/worktrees/harness-gaps-w<N>`. Each has a disk watchdog that polls every 3 s or less, with a 1.2 GiB floor.

## Wave 1: small, independent fixes

Branch: `fix/harness-gaps-wave1`. One commit per gap.

| Gap | Change | Red-first test | Files |
|---|---|---|---|
| **G1 settle-on-drop** (P0) | `post_agent_chat` spawns `run_admitted_agent_chat` (turn, settle, release, governance refusal) as one owned `tokio::spawn` task and awaits its `JoinHandle`. `ConsoleState` is `Clone`, and the body and message are owned. A client disconnect then no longer drops the turn: it completes and settles. Explicit cancellation stays with run steering (G6). | A pure tokio test: dropping the outer handler future must not drop the spawned turn future, and the settle marker is observed afterwards. Plus a sqlx test: after a dropped request the thread accepts a new `claim`. | `src/company_os/http_companies.rs` (4600, 4922) |
| **G3 advertised = executable** (P1) | 1. Filter `agent_chat_tool_names(...)` through `tool_decision_from_contract` and keep only `Allow`.<br>2. In the transport executor, do not call `tool_loop.complete` for a policy `not_started` result. `ToolLoopGuard::admit` takes `&self`, so an uncompleted token records nothing.<br>3. Until G7 exists, contract `Prompt` refusal text says approval is unavailable in this route instead of "do not retry until granted".<br>4. Drop the duplicate `failed` ToolResult event after `blocked`. | `stack.rs`: three identical denied calls, where the turn completes and no `tool_loop_detected` fires (red today). A route test where the model-visible set is a subset of the contract allow-set. | `crates/hsm-agent-transport/src/executor.rs` (1070, 1144-1173, 1314), `src/company_os/http_companies.rs` (4543, 5353), `src/company_os/effective_guardrails.rs` |
| **G4 runtime feed scope** (P1) | Add `company_id` to `CompletionEvent` at publish time, and add `GET /api/company/companies/:company_id/runtime/events/stream` under `require_company_read_principal`, filtering server-side by `company_id`. Events with no company never reach a company stream. Move the Console consumers and `forwardRuntimeSseAsNdjson` (which also sends no bearer today), then delete the global route. | An HTTP test: principal A's stream receives none of company B's events, and an unscoped event reaches no company stream. | `src/runtime_control.rs` (44, 602), `src/company_os/http_ops.rs` (4928), `web/company-console/app/lib/agent-chat-stream-server.ts` (1031), and the Console runtime consumers |
| **G5 container hardening** (P1) | Add the following flags:<br>- `--user <host uid:gid>`, so the bind stays writable without root<br>- `--read-only` with `--tmpfs /tmp`<br>- `--cap-drop ALL`<br>- an image pinned by `@sha256:` digest; `HSM_DOCKER_IMAGE` may override only with another digest<br><br>Also replace `alpine:latest` in `apple_container_tool.rs`. | Unit tests over the generated docker argv, asserting each flag and refusing a tag-only override. One live `docker run` smoke on the dev machine, if Docker is available. | `src/harness/docker_bash.rs`, `src/tools/apple_container_tool.rs`, `src/company_os/extension_host_dispatch.rs` |
| **G9a worker hardening** (P1, interim) | 1. `extract_tool_call_json` accepts a tool call only when the whole response (or one fenced block) is a single JSON object. Delete the anywhere-in-prose regex.<br>2. Fence tool output with the adapter's `fence_tool_result`.<br>3. Label harness nudges as harness text, not operator speech. | Prose that quotes `{"tool":...}` is not executed (red today). A tool output containing the fence marker cannot close it. | `src/personal/enhanced_agent.rs` (3367, 4477-4505), `src/company_os/agent_transport_adapter.rs` (1255) |
| **G6a steer chat runs** (P1, first slice) | Register each AgentChat turn's cancel source with `run_steer::register_with_cancel` (model: `coding_worker_runtime.rs:2954`) so that operator Interrupt and StopTask reach a live chat turn. | An interrupt test: a live chat turn is cancelled and settled as `cancelled`. | `src/company_os/http_companies.rs`, `src/company_os/run_steer.rs` |

**G3b, pending evidence:** by reading, the baseline contract has no decision for `tool_search`, so the executor refuses it. Deferred tools can then never activate in a company without a runtime policy, and `canonical_agent_chat_route_preserves_authority_journals_and_settlement` should be red at `main`. First confirm by running that test. If confirmed, allow `tool_search` on the AgentChat route. After G3 it can only activate contract-executable schemas, so it grants no authority. It needs its own red-first test.

**Verification:**
- root `cargo check --lib --tests`
- `cargo test -p hsm-agent-transport`
- the new sqlx tests
- `node --test scripts/company-os-harness-atlas.test.mjs`
- `bash scripts/agent-red-squigglies.sh`

**Atlas:** remove G1, G3, G4 and G5. Flip `permissions` to native only when G7 lands. G9a narrows the worker-loop entry but does not remove it. G6a narrows the cancellation entry.

## Wave 2: session foundation (sequential; each step needs a design review)

Branch per step. These change durable state, so a design note comes first and the user reviews it before any migration.

1. **G2 SessionEvent journal** (P0).
   - Add `session_journal(company_id, session_id, seq, kind, payload, digest_prev)` with RLS. Check the existing migration versions first.
   - Session id = thread id (`company-chat-{company}-{thread}`), and run ids are sub-keys. This fixes the S10 split identity.
   - Replace the no-op observer at `http_companies.rs:5474` with an appender. This makes the `blocked` and `output_truncated` signals durable.
   - Restore turn N+1 with `SessionAggregate::replay` over the journal instead of `chat_thread_messages LIMIT 20`. Use `DurableTurnCursor::from_last_allocated`.
   - `chat_thread_messages` becomes a projection written from the fold.
   - *Test:* a turn with tool calls, then the next turn sees the tool call and result items (red today).
2. **G6b cancellation tree** (P1).
   - Add `CancellationToken` and a deadline to `hsm_agent_tools::ToolContext`.
   - `AbortOnDrop` journals `ToolCancelled { effect: Unknown }`.
   - Map the facade's mutating timeouts to `ToolExecution::unknown`.
   - `plan_resume` surfaces dangling claims at the next admission.
   - Subagent runs are cancelled by `root_run_id` cascade.
   - Remove the 60 s registry deadline versus the 900 s wait mismatch.
   - Depends on G2 for journaling.
3. **G7 one arbiter** (P1).
   - Wire `session_kernel::DirectorStack` as the only seam between proposed calls and admission. It consults the sealed contract and the approval ledger only.
   - Prompt parks a journaled frame keyed by an approval id the ledger issues; a grant resumes it.
   - Move the worker's hard-coded blocklist and aliases into contract data.
   - Delete the constant engines that duplicate "deny unclassified mutation".
   - Depends on G2.

**Atlas:** closing G2 flips `resume` (and `branching` once fork materialises) back to native. G6b flips `live-steering`. G7 flips `permissions`.

## Wave 3: consolidation (independent of each other, after wave 2)

- **G8 one provider codec** (P1).
  - `HttpChatService` becomes transport-only over the `hsm-agent-provider-http` codecs.
  - Populate `ProviderCapabilityRegistry` from a checked-in table, and refuse `Unknown` on governed runs.
  - Stop reasons become typed `BoundaryOutcome` values, as truncated, refused, or context exceeded.
  - Context rejection forces compaction over the pending tail, then retries once.
  - Normalise tool arguments that are not an object before journaling (fixes the Anthropic replay 400).
  - Delete the string-matching quirk sites.
- **G9b one agent loop** (P1). Move `process_with_hermes` onto `ProviderTurnExecutor` with native tool calls. The worker keeps its stable call identity and private provider recovery as executor inputs. Delete the text-JSON protocol.
- **G10 edit and schemas** (P1).
  - Route `edit_resolve_apply` and `pi_edit` through the single governed edit: exactly one match, digest, atomic publish.
  - Replace `object_schema()` (about 80 call sites) with schemars-derived argument structs.
  - The registry validates arguments against the schema before dispatch.
  - Add a test that fails on any unclassified tool.
- **G11 trust as data** (P1).
  - Add provenance and trust fields to `ToolExecution` and `ChatMessage`, and a session taint input to `ToolPolicy::decide`.
  - An effect after untrusted input in the same turn requires approval.
  - Detached landings reuse the blanket `<<<` break.

## Tracking

- Create one Beads epic labelled `runtime-expansion` with one child per gap (G1–G11), using `node scripts/br-governed.mjs`. This is not done yet; it needs user go-ahead because the ledger is shared.
- Each closing commit updates the atlas in the same change, so the public page cannot drift from the code.

## Risks

- **A compile-blocked session writes Rust anyway.** That is the failure that produced three uncompiled merges. Response: no wave-1 commit is called a fix until the verification commands have run. Uncompiled work is labelled `wip(...)` and never merged.
- **Shared tree conflicts.** `http_companies.rs` and `enhanced_agent.rs` are large, shared files. Response: worktrees only, stage own hunks only, and `node scripts/shared-tree-doctor.mjs --attribute` before any commit.
- **G4 breaks Console live views.** Response: add the scoped route and migrate the consumers first; delete the global route last, in the same PR.
