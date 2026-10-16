# Conversation memory: one OptChat summary tree, no compaction

Every conversation the product shows is now remembered the same way. AgentChat
threads, a person's 1:1 thread with a bot, and bot-team rooms all keep their
history in Postgres. The model sees it as a view of the **whole** conversation,
built from a binary tree of one-line summaries, and opens any line with
`chat_zoom`. Nothing is compacted away, and no surface keeps a recent-turn
window or a private history of its own.

The design is Victor Taelin's
[OptChat specification](https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449)
(§2–§7). It is the same design as the Pi Durable sketch in
[`services/companyos-durable`](../../services/companyos-durable/README.md),
ported onto the host's Postgres authority. That SQLite sketch is not a product
store; Company OS has one store.

## Surfaces

| Surface | Route | Memory scope | Model sees |
|---|---|---|---|
| Company AgentChat (desktop tab, MCP terminal chat, Console) | `POST …/agent-chat` | `thread` | the thread's view in the turn prompt; `chat_zoom`/`chat_date` |
| Bots 1:1 | `POST …/agent-chat` with `companion_agent_id` | `thread`: the caller's single thread with that bot | the same view, speaking as the bot (persona from the roster in the turn instructions) |
| Console companion transcript | `POST …/companion-history` `load` | the same `thread` | `context.summary_context` is the thread's view |
| Bot-team rooms | `POST …/agent-channels/{id}/group-turns` → one task run per member | `room` | the room's view, rendered when the member's run starts; room-scoped `chat_zoom`/`chat_date` |

**AgentChat.** The route used to load the last 20 thread messages and drop
everything older, then compact the transcript inside the turn. Now:
- it builds no restored transcript;
- the executor installs no deferred-compaction lane and no microcompaction;
- only the receipted per-output truncation and the hard-window trim remain.

**Bots 1:1.** `companion_agent_id` (aliases `bot_agent_id`, `companionAgentId`)
resolves the caller's companion thread with that roster bot. This is the thread
`/companion-history` opens, so the desktop Bots tab, the Console companion and
AgentChat share one thread and one memory per (person, bot). The turn runs as
an ordinary governed AgentChat run, with admission, receipts and the company
model. The bot's name, title, role, briefing and capabilities go into the
turn's instructions; the system prompt stays the fixed cache prefix. A bot
thread whose bot has left the roster is refused, never answered under a
generic identity.

**Thread ownership.** A companion thread opens only for its owner. Any
same-company caller used to be able to name one by `thread_id`; with a
whole-history view plus zoom, that would hand over the person's entire history.

**Rooms.**
- Each member's group-turn task carries only the latest human message. The
  member's run renders the room's view when it starts, so it includes the
  replies other members have already posted.
- The run gets `chat_zoom`/`chat_date` scoped to that room, and it builds
  missing room summaries alongside its turn.
- A run resolves its room the same way the reply projection does: from the
  room message whose `group_task` ref names the task and the agent. The run's
  agent must still be an active member.

## Storage

The source tables stay the conversation's authority: `chat_thread_messages`
for threads, `agent_channel_messages` for rooms. Migration
`20261007210000__conversation_memory_tree.sql` adds two derived tables. Both
are append-only, tenant-scoped with FORCE RLS, journaled, and cascade with the
thread or room and its messages:

- `conversation_memory_log`: each source message once, with a dense 0-based
  `seq` per `(scope_kind, scope_id)`. The sequence is assigned in projection
  order under the scope's row lock. A trigger refuses gaps, foreign messages
  and kind mismatches, so a summary's message range never shifts. In a room,
  people are `user` and bot members are `talk`, and each message reads as
  `speaker: body`.
- `conversation_memory_nodes`: node `(level, idx)` summarizes messages
  `[idx·2^level, (idx+1)·2^level)` in at most 512 bytes. `source` is
  `verbatim`, `compressor` or `fallback`. The insert trigger requires the leaf's
  message or both children, and it computes `source_oldest_at` itself.

**Visibility** is applied at every read, because summaries are insert-only.
A line is hidden, and a zoom into it is refused, when:
- its oldest message is past `company_retention_cutoff(company, 'messages')`;
- its oldest message is past any `retention_reclaimed` cutoff already run;
- (rooms) it covers a message that moderation hid or expired.

Nothing new is ever summarized over a hidden message.

The extractive pairwise trees are legacy:
- **Rooms:** the old room tree's reader and per-message writer are gone.
- **Companion threads:** the old tree still grows. Every assistant message
  still writes `chat_thread_summary_nodes` (`chat_history::append_message`
  calls `append_pairwise_summaries_tx`), because the companion-history `expand`
  and zoom operations still read it (`zoom_summary_tx`). The model never sees
  it: `POST …/companion-history` `load` replaces `summary_context` with the
  OptChat view. Retiring the writer means moving `expand` onto
  `conversation_memory_nodes` first.

## A turn

1. **Project and load.** New messages get the next `seq`, and the log and stored
   nodes are loaded. If this fails, the AgentChat turn is refused
   (`chat_memory_unavailable`) instead of running without its history. A room
   member's run says so in its prompt and answers only the latest message.
2. **Render.** The view has a 128,000-byte budget and tiles the whole log:
   recent messages one per line, older ones merged, the most due pair first.
   - A leaf not summarized yet shows a marked head cut of its message.
   - The budget counts rendered bytes (every `id+n|line` and its newline, plus
     the `<chat>` wrapper). Merging is batched as in
     [optchat.v1.json](optchat.v1.json): once the view passes the budget with
     every visible line built, the most due pairs (by their last message) merge
     until it is at most half; between batches lines only append.
   - If missing parents keep the view over budget, the oldest lines are left
     out with a note.
3. **Prompt.** `VIEW_DOC` (or `ROOM_VIEW_DOC`) plus `<chat>…</chat>` precede
   the company context and the new message. In AgentChat the view is added
   after the typed-combinator controller, which would otherwise shred it, and
   the run's effective-prompt receipt binds the exact prompt.
4. **Compress alongside the turn.** Short messages, and pairs whose lines fit
   together, become nodes word for word with no model call. The rest go to the
   compressor, which runs concurrently with the turn, under the run's own
   governance:
   - **AgentChat** sends plain provider attempts through the run's company
     gateway, journaled under the separate session
     `company-chat-memory-{company}-{run}`.
   - **Room members** use the worker's `LlmClient` inside the member run's
     gateway scope and host model binding.

   Leaves go in order, each with the view so far as context, and merges can run
   together. The pass stops at its call cap or deadline and starts no call once
   the turn ends. Its summaries serve the following turns. A failed call leaves
   its node unbuilt for a later turn; an empty answer resolves it with the
   deterministic cut (`fallback`).

| Variable | Default | Meaning |
|---|---:|---|
| `HSM_CHAT_MEMORY_COMPRESSOR_CALLS` | `8` (max 32) | compressor calls one turn may start; they count against the run's request budget |
| `HSM_CHAT_MEMORY_COMPRESSOR_SECS` | `120` | no compressor call starts after this (capped by the turn timeout) |

## Desktop client contract

The desktop app's source is not in this repository, so these are the calls it
must make; nothing here changes the desktop by itself.

- **Bots 1:1:** tapping a bot calls `POST …/agent-chat` with
  `companion_agent_id` (and the returned `thread_id` afterwards). It must not
  open a local model chat that writes no server history. A local-only mode, if
  kept at all, must be labelled ephemeral.
- **Sessions:** the Sessions tab is a cache of server `thread_id`s and their
  metadata. Opening a session loads it from the server. History never lives
  only on disk.
- **Groups:** `POST …/agent-channels/{id}/group-turns` as today; context now
  comes from the room memory.

## Differences from the specification and the Pi Durable sketch

- A turn never waits for summaries. Unsummarized leaves render as marked cuts,
  and the newest messages are usually summarized during the next turn.
- The compressor sees at most the newest 32,000 bytes of the view as context,
  not the whole view, to bound cost on routes without prompt caching.
- Thread logs hold the user's messages and the agent's replies. Tool calls and
  results are not logged yet (they live in `run_execution_events`), so the
  prompts leave out the spec's `tool`/`echo` kinds and tell the agent to say in
  its reply what it learned.
- Not ported: cache breakpoints inside the view (§8), subagents (§9), HTML
  export (§10).

## Still to move

- **The Console companion stream** (`web/company-console/app/lib/agent-chat-stream-server.ts`)
  still runs its own `runtime/v1` turn. It now draws on the shared view, but
  caps it to 6 KB, and its model has no `chat_zoom`. It should call
  `/agent-chat` with `companion_agent_id`, which retires the `runtime/v1`
  private history.
- **Governed Pi/OMP/Codex/Claude Code launches** keep their providers' own
  session files as a working copy. The broker's ACP recorder writes each user
  prompt and final reply into this host memory (a `chat_threads` row keyed
  `acp-session:<id>` for the grant's principal) and rebuilds a lost provider
  session from it; see `DURABLE_SESSION_HISTORY.md`. Tool calls inside those
  sessions are still recorded as digests only.

## Verification

```sh
bash scripts/cargo-reliable.sh check --lib
DATABASE_URL=postgres://… bash scripts/cargo-reliable.sh test --lib -- chat_memory chat_history group_task_room
DATABASE_URL=postgres://… bash scripts/cargo-reliable.sh test --test agent_chat_route
```
