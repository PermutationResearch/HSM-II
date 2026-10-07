# AgentChat memory: OptChat summary tree, no compaction

AgentChat (`POST /api/company/companies/{id}/agent-chat`) no longer gives the
model a window of recent turns, and its executor no longer compacts. Every turn
starts from a view of the thread's **whole** history, built from a binary tree
of one-line summaries, and the model opens any line with a tool. This is
Victor Taelin's [OptChat specification](https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449)
(§2–§7), the same design as the Pi Durable sketch in
[`services/companyos-durable`](../../services/companyos-durable/README.md),
ported onto the host's Postgres authority.

## What changed on the turn path

| Before | Now |
|---|---|
| `SELECT … LIMIT 20` of `chat_thread_messages`; older turns were dropped | every user/assistant message is in the view, older ones coarser |
| raw turns replayed as `restored_transcript` | no restored transcript; the view is in the turn's prompt |
| deferred compaction (extractive summary + LCM gate) and microcompaction | neither is installed; only receipted per-output truncation and the hard-window trim remain |
| no way back to a dropped turn | `chat_zoom(id, n)` opens a line, down to a message whole; `chat_date(id)` dates it |

Code: `src/company_os/chat_memory.rs` (pure tree, view, zoom, prompts),
`src/company_os/chat_memory_store.rs` (Postgres projection, persistence,
compressor driver), `src/tools/chat_memory_tool.rs` (the two tools), wired in
`run_admitted_agent_chat_inner` (`src/company_os/http_companies.rs`).

## Storage

`chat_thread_messages` stays the conversation's authority. Migration
`20261007210000__chat_thread_memory_tree.sql` adds two derived, append-only,
tenant-scoped (FORCE RLS), journaled tables that cascade with the thread:

- `chat_thread_memory_log` — each user/assistant message once, with a dense
  0-based `seq` assigned in projection order under the thread lock. A trigger
  refuses gaps, foreign messages and kind mismatches, so a summary's message
  range never shifts.
- `chat_thread_memory_nodes` — node `(level, idx)` summarizes messages
  `[idx·2^level, (idx+1)·2^level)` in at most 512 bytes; `source` is
  `verbatim`, `compressor` or `fallback`. The insert trigger requires the
  leaf's message or both children, and computes `source_oldest_at` itself.

Retention follows the thread: a line whose oldest message is past
`company_retention_cutoff(company, 'messages')` is neither shown nor zoomable,
so a summary never outlives its sources' retention.

## A turn

1. **Project and load.** New messages get the next `seq`; the log and stored
   nodes are loaded. If this fails, the turn is refused
   (`chat_memory_unavailable`) instead of running without its history.
2. **Render.** The view (128,000-byte budget) tiles the whole log: recent
   messages one per line, older ones merged, the most due pair first. A leaf
   not summarized yet shows a marked head cut of its message
   (`[not summarized yet; chat_zoom(id, 1) opens it]`). If missing parents keep
   the view over budget, the oldest lines are left out with a note.
3. **Prompt.** `VIEW_DOC` + `<chat>…</chat>` precede the company context and
   the new message. The view is added after the typed-combinator controller,
   which would otherwise shred it. The run's effective-prompt receipt binds
   this exact prompt.
4. **Compress alongside the turn.** Short messages, and pairs whose lines fit
   together, become nodes word for word without a model call. The rest go to
   the compressor, which runs concurrently with the turn through the run's own
   company gateway (same spend, budget and tenant scope), journaled under the
   separate session `company-chat-memory-{company}-{run}`. Leaves go in order,
   each with the view so far as context. Merges can run together. The pass
   stops at its call cap or deadline, and starts no call once the turn ends.
   Its summaries serve the following turns.

A failed compressor call leaves its node unbuilt for a later turn. An empty
answer resolves the node with the deterministic cut (`fallback`).

| Variable | Default | Meaning |
|---|---:|---|
| `HSM_CHAT_MEMORY_COMPRESSOR_CALLS` | `8` (max 32) | compressor calls one turn may start; they count against the run's request budget |
| `HSM_CHAT_MEMORY_COMPRESSOR_SECS` | `120` | no compressor call starts after this (capped by the turn timeout) |

## Differences from the specification and the Pi Durable sketch

- A turn never waits for summaries; unsummarized leaves render as marked
  cuts, and the newest messages are usually summarized during the next turn.
- The compressor sees at most the newest 32,000 bytes of the view as context,
  not the whole view, to bound cost on routes without prompt caching.
- The log holds the user's messages and the agent's replies. Tool calls and
  results are not logged yet (they live in `run_execution_events`), so the
  prompts leave out the spec's `tool`/`echo` kinds and tell the agent to say
  in its reply what it learned.
- Not ported: cache breakpoints inside the view (§8), subagents (§9), HTML
  export (§10).

## Not yet on this memory

- Companion threads (`chat_history.rs`) keep their extractive tree; moving them
  onto this one is the next unification step.
- Governed Pi/OMP launches still use their providers' own session handling;
  the plan is for the broker to read this host memory, not a second SQLite one.

## Verification

```sh
bash scripts/cargo-reliable.sh check --lib
DATABASE_URL=postgres://… bash scripts/cargo-reliable.sh test --lib chat_memory
DATABASE_URL=postgres://… bash scripts/cargo-reliable.sh test --test agent_chat_route
```
