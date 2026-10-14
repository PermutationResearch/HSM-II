# Company OS as a session server (2026-10-07)

**Status:** design note, awaiting user review. No code has changed for it yet.

**Model:** OpenCode's `opencode serve`. One headless HTTP server owns sessions. Any number of clients attach to the same session, leave, and come back. Sessions hold history, todos and status. Clients abort, list, and fork sessions through a typed API.

**Base:** branch `feat/durable-chat-summary-memory` at `6ce7227d`.

## Target

1. `hsm_console` is the only process that runs an AgentChat turn.
2. Posting a message returns at once with a run id. The turn runs to settlement whether or not anyone is watching.
3. Every session has one durable, ordered event log. A client reads it from any sequence number, then tails it live.
4. Clients (Console, terminal, Tern, Zeron, MCP, SDK) render the log and post inputs. None of them runs the agent loop.
5. The session API is described by a generated OpenAPI document, and the TypeScript and Python clients are generated from it.
6. `company-os serve` starts the server without the Next app.

## What exists today

| Piece | State | Evidence |
|---|---|---|
| Server-side turn that survives disconnect | **Landed, unverified.** Turn, settle and release run as one spawned task. The handler still awaits it and returns the reply in the HTTP response. | `src/company_os/http_companies.rs` `run_admitted_agent_chat` (5238), wave-1 commits `76e4d0ac`, `3074db5d` |
| Input queue per thread | `enqueue`, `obtain`, `respond` operations on `POST .../agent-chat`; `agent_chat_queue::{enqueue, claim, release, settle}` | `http_companies.rs` 4922-4960, `src/company_os/agent_chat_queue.rs` |
| Interrupt a live chat turn | Chat turns register with run steering | `http_companies.rs` 5738 `register_with_cancel` |
| Abort, pause, resume a run | Durable, cascades to child runs | `runtime_control_http.rs` (`/agent-runs/:id/control`), `http_ops.rs` pause/resume |
| Live view of a run | SSE `runs/:id/attach`. Scrollback is in process memory, has no cursor, and returns 409 after the run ends. | `run_steer.rs` 1159-1276, `crates/hsm-session-mux` |
| Cursor-resumable SSE | `surfaces/stream` honours `Last-Event-ID`, sends a snapshot after compaction, and re-checks authorization per batch. It carries surface documents, not agent output. | `src/company_os/surfaces.rs` 1001-1116 |
| Chat history | `chat_thread_messages`; turn N+1 reads the last 20 rows as text only. The append-only transcript and summary tree in `chat_history.rs` exist server-side. | `http_companies.rs` ~5492, `src/company_os/chat_history.rs`, migration `20261004010000` |
| Second turn loop | The Console chat runs its own turn engine inside Next, tied to one POST response. | `web/company-console/app/api/agent-chat-reply/stream/route.ts`, `app/lib/agent-chat-stream-server.ts` |
| Thin terminal client | `company-os chat` posts to the Rust route and waits for the whole reply. It streams nothing. | `services/company-os-mcp-server/src/terminal-chat.ts` 150 |
| Local durable chat | Per-user SQLite, one owning process, no tenant auth. Its README calls it a sketch, not the control plane. | `services/companyos-durable/README.md` |
| OpenAPI and SDKs | Hand-written spec of about 36 paths. Hand-written TS and Python clients. | `company-os-sdk/openapi/company-os.openapi.yaml` |

## Decisions to review

**D1. One turn loop, in Rust.** The Next turn engine stops being authoritative. The Console chat posts to the session API and renders its event stream. Next keeps only page rendering and a pass-through proxy. This is the "no duplicate authoritative execution loop" rule of `hsm-th1`, applied to chat.

**D2. Session = chat thread.** The session id is the thread id. Runs are sub-keys of a session. This is the identity rule already chosen for G2 (`hsm-harness-known-gaps-tmdw.3`).

**D3. One event log, shared with G2.** The session event log *is* the G2 `session_journal(company_id, session_id, seq, kind, payload, digest_prev)` with RLS. Do not build a second table. Event kinds the clients need on top of G2's: `input.queued`, `turn.started`, `text.delta` (coalesced), `tool.call`, `tool.result`, `turn.settled`, `status.changed`, `todo.updated`.

- `text.delta` rows are coalesced before they are written: flush on a byte or time bound (proposal: 2 KiB or 250 ms). A per-token write is too many rows; a turn-end write gives no live view.
- `chat_thread_messages` becomes a projection of the log, as G2 already plans.

**D4. Asynchronous submit.** `POST /api/company/companies/:company_id/sessions/:session_id/messages` returns `202 { run_id, seq }` after enqueue and claim. The spawned task from G1 keeps running; the handler stops awaiting it. The existing synchronous `POST .../agent-chat` stays as a compatibility wrapper that submits, then waits on the log for `turn.settled`.

**D5. Resumable stream.** `GET .../sessions/:session_id/events` is SSE over the log. It reads `Last-Event-ID` or `?after_seq=`, replays from Postgres, then tails an in-process broadcast. It follows the `surfaces/stream` rules: an explicit `gap` event, a snapshot after compaction, authorization re-checked per batch, and a heartbeat. Because replay comes from Postgres, it works after the run ends and after a server restart. `runs/:id/attach` stays for raw PTY bytes.

**D6. List, status, todos.**
- `GET .../sessions?status=busy|idle|waiting|error` lists sessions. Status is derived from `agent_runs` plus the input queue, using `run_status.rs` as the only authority.
- `GET .../sessions/:id` returns the folded state: status, active run, queued inputs, todos.
- Todos are `todo.updated` events folded into a list. No new table.

**D7. Abort and fork by session.**
- `POST .../sessions/:id/abort` resolves the active run and calls the existing control path (`interrupt`, then `stop_task`).
- `POST .../sessions/:id/fork { at_seq }` creates a new thread whose log starts from a copy of the source log up to `at_seq`, with a `forked_from` event. It replaces the filesystem dialogue fork for chat sessions.

**D8. Clients.**
- Console chat: D1.
- `company-os chat` (`terminal-chat.ts`): submit, then follow the SSE stream. Ctrl-C detaches; `/abort` aborts. Re-running with `--session` reattaches.
- Tern and Zeron: use the same CLI or SDK calls.
- Out of scope: `scripts/company-os-chat.mjs` launches the OMP coding TUI as an external worker. That is a different agent (a coding worker with its own loop, governed by run admission). It does not become a session client in this plan.

**D9. `services/companyos-durable`.** Freeze it as a local sketch. Its summary-tree memory goes to the server's `chat_history.rs` summary nodes, folded from the session log, instead of a per-user SQLite file. **Needs your decision:** this sets aside the direction of the current branch.

**D10. Generated contract.** Generate OpenAPI 3.1 for the session surface first, from Rust types in `hsm-api-contract`, and serve it at `GET /api/company/openapi.json`. Generate the TS and Python clients from it, with a typed SSE reader. A regeneration-drift check goes into `scripts/check-before-push.sh`. Widening generation to every route is `hsm-canonical-rust-openapi-ts-contracts-23wy`; publishing it for outside agents is `hsm-external-agent-access-r14t.2`. Choose `utoipa` or `aide` after a spike against the axum version in `Cargo.lock`, using the library's current docs.

**D11. `company-os serve`.** A subcommand in `scripts/company-os` that starts Postgres and `hsm_console` with `--bind` and `--port`, skips Next, and prints the base URL and the OpenAPI URL. Auth stays the existing principal model; `serve` adds no new auth.

## Order and dependencies

| Step | Work | Depends on |
|---|---|---|
| 0 | Main compiles; free disk | `hsm-harness-known-gaps-tmdw.1` |
| 1 | Session event log (G2) with the D3 event kinds | step 0, `tmdw.3` design review (this note covers the client-facing half) |
| 2 | Async submit + resumable SSE (D4, D5) | step 1 |
| 3 | List, status, todos, abort, fork by session (D6, D7) | step 1 |
| 4 | Terminal client on the session API (D8) | step 2 |
| 5 | Console chat on the session API; retire the Next turn loop (D1) | steps 2, 3 |
| 6 | Generated spec and SDKs for the session surface (D10) | step 2 |
| 7 | `company-os serve` (D11) | none; can land any time |

Step 4 comes before step 5 on purpose: the terminal client is small and already a thin client, so it proves the API before the large Console migration.

## Verification per step

- Step 2: an HTTP test where a client disconnects mid-turn, reconnects with `Last-Event-ID`, and receives every later event exactly once, ending in `turn.settled`. A second test reconnects after a simulated restart and replays from Postgres. Both must fail on today's code.
- Step 3: a fork test where the child session's next turn sees the parent's tool results up to `at_seq` and nothing after.
- Step 5: the existing Console contract tests (`agent-chat-turn-engine.test.mjs`, `agent-chat-client-stream.test.mjs`, `agent-chat-runtime-boundary.test.mjs`) are rewritten against the session API and stay green; `npm --prefix web/company-console run build` passes.
- Every step: `bash scripts/cargo-reliable.sh check --lib --tests` and `bash scripts/agent-red-squigglies.sh`.

## Open questions

1. D9: retire the local SQLite durable chat in favour of the server log?
2. D1: keep the Next engine as a fallback behind a flag during step 5, or cut it over in one change?
3. D3: is a 2 KiB / 250 ms coalescing bound acceptable for live text, given the Postgres write rate it implies?

## Risks

- **Main does not compile.** Wave-1 changes merged uncompiled. Response: nothing past step 0 is called done until the root check has run in the claiming session.
- **Write load from deltas.** Response: coalescing bound in D3, plus a load test before the Console cutover.
- **Large shared files.** `http_companies.rs` and `agent-chat-stream-server.ts` are edited by other sessions. Response: new routes go in a new `src/company_os/sessions_http.rs`; work in worktrees; stage own hunks only.
