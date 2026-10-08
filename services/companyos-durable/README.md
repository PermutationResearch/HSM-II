# companyos-durable

Terminal chat on [Pi Durable](https://earendil.com/posts/pi-durable/). Conversation
history and execution checkpoints live in a private per-user SQLite file outside
the checkout. Removing a worktree does not remove the conversation.

This is a sketch, not the Company OS control plane. It is local to this user's
data store; it does not synchronize history between machines or provide Company
OS tenant authorization.

## Run

```sh
cd services/companyos-durable
bun install
node main.mjs
echo "summarize ./README.md" | node main.mjs
```

Close the process mid-answer and run again: `resume()` continues interrupted work
from its checkpoints, subject to each tool's replay policy.

By default, linked Git worktrees share the session derived from their common Git
directory. Different repositories get different sessions. Outside Git, the session
is derived from the working directory. Set a stable name for separate tasks or to
reopen the same history after moving a repository:

```sh
COMPANYOS_SESSION=release-review node main.mjs
node main.mjs --storage-info
```

The startup banner prints the session name and absolute database path. A session
has one process owner at a time; concurrent opens fail visibly. Ownership releases
automatically when a process exits or crashes. Workspace associations are appended
to the conversation as metadata. Reopening an idle session from another worktree
updates its tool directory; unfinished work must resume from its original workspace
or be left in place while a new session is selected. A retained transcript cannot
recreate files that were never committed or otherwise preserved.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `COMPANYOS_PROVIDER` | `openrouter` | `openrouter`, `deepseek`, or `openai` |
| `COMPANYOS_MODEL` | `$DEFAULT_LLM_MODEL` → `openai/gpt-oss-120b:free` | initial model for a new conversation |
| `COMPANYOS_SESSION` | hash of common Git directory, or non-Git directory | stable identity; choose separate names for concurrent tasks |
| `COMPANYOS_DATA_HOME` | `~/.hsmii/company-os` | absolute persistent data root |
| `COMPANYOS_STORAGE` | `$COMPANYOS_DATA_HOME/pi-durable/sessions/<session>/companyos.sqlite` | explicit file override; relative overrides resolve from startup cwd |
| `COMPANYOS_CWD` | `$PWD` | tool working directory |
| `COMPANYOS_COMPACT_MODEL` | `COMPANYOS_MODEL` | memory compressor model on the same provider; choose a cheap but competent one |

Provider keys come from the standard environment variables (`OPENROUTER_API_KEY`,
`DEEPSEEK_API_KEY`, `OPENAI_API_KEY`); this launcher does not store them.

Keep custom data roots and storage overrides outside disposable checkouts. They
are explicit operator choices; the default does not write history into cwd. Local
history is private user data, not a disposable cache. Deleting a worktree does not
authorize deleting it; retention/deletion and backups are separate operations.

## Recover the previous checkout-local default

If `companyos.sqlite` exists in the startup or tool directory, the new default
refuses to silently start an empty conversation. Stop the old process, then import:

```sh
node main.mjs --import-storage /absolute/old/worktree/companyos.sqlite
```

Import uses SQLite's backup API, including committed WAL data, and retains the
source database and sidecars. An existing destination is never overwritten. Use a
different `COMPANYOS_SESSION` to import another old conversation. Verify the
imported history before removing the old checkout. `COMPANYOS_STORAGE` can also
explicitly reopen the old file, but keeping it there retains the deletion risk.

## Summary-tree memory

The chat never ends, and the model never sees the raw transcript. This is a port of
Victor Taelin's [OptChat specification](https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449)
(§2–§7) onto Pi Durable; [ericjuta/omp-optchat](https://github.com/ericjuta/omp-optchat)
is the same idea as an OMP plugin. The Company OS host runs the same memory for
AgentChat threads in Postgres, without compaction:
[CHAT_MEMORY.md](../../docs/company-os/CHAT_MEMORY.md).

- **Log.** Every user message, reply (`talk`), tool call (`tool`) and tool result
  (`echo`) is appended, each capped at 30,000 characters (head and tail, with a
  `[… N characters cut …]` note), to
  `companyos.memory.sqlite` beside the conversation, under the same ownership lock.
  Reasoning is not logged. The log is a projection of the Pi Durable transcript with a
  cursor committed in the same transaction, so a crash is caught up on the next turn.
  A projection failure after an answer (for example a SQLite error) is reported on stderr
  and the chat continues; the next run retries it before it starts.
- **Binding.** The memory records the conversation entries its cursor stands for (the
  newest projected entry and the first one, by id and content digest). On open, before
  any compressor call, those entries must still be in the conversation. If not (the
  conversation was imported or restored from a backup next to a leftover
  `companyos.memory.sqlite`, or the file is not a memory database), the memory is never
  mixed with the new history and never deleted: it is renamed to
  `companyos.memory.sqlite.stale-<UTC timestamp>` (with its `-wal`/`-shm` sidecars), a
  warning names it, and a fresh memory is rebuilt from the conversation. The
  conversation file is only read. A memory written before bindings existed is adopted
  if its newest logged message still comes from the same entry, and bound from then on.
  Rebuilding was chosen over refusing to start: the stale file is kept, so nothing is
  lost, and the chat stays usable. Delete `*.stale-*` files yourself once you no longer
  need them.
- **Tree.** A background compressor builds a binary tree of ≤512-byte summaries:
  each message, then each adjacent pair, and so on. Short messages and pairs that fit
  are kept verbatim, without a model call. Messages are compressed one at a time, in
  order, with the view so far as context. A failed node retries every 10 seconds and
  reports each failure with its attempt count. Summaries are insert-only and every
  turn waits for all of them, so after 10 failed attempts the node is resolved without
  the compressor: a deterministic cut of its input (head of both halves for a merge,
  ending in `[cut: the compressor kept failing]`). The trade-off: a provider outage
  longer than about 100 seconds degrades the summaries it spans instead of blocking
  the chat; `zoom` still opens the verbatim log (itself capped as above). A summary
  over the 512-byte limit after the compressor's retries is cut to the limit.
- **View.** A 128,000-byte list of tree lines covering the whole chat: recent messages
  one per line, older ones coarser. It only appends and merges the most due pair, so its
  start stays stable between turns.
- **Turns.** Each run's requests are `[system] [view + your message] [this run's steps]`.
  A run waits until every view line is a summary (it prints a notice) instead of
  showing unsummarized text, and the view is frozen per run, so a resumed run sends
  the same bytes. Pi Durable's own compaction is turned off.
- **Tools.** `zoom(id, n)` opens line `id+n` into its two halves; `zoom(id, 1)` returns
  the message whole. `date(id)` gives its time.
- **Commands.** `/memory` prints status; `/view` prints what the model sees; `/world` lists accepted living-world definitions.

If memory cannot build a turn's context, the run is aborted and settles unanswered:
Pi Durable would otherwise send the unmodified request with the raw transcript.

The first start on an existing conversation projects its whole history, and the first
turn waits for that history to be summarized (about two compressor calls per long
message). `--import-storage` copies only the conversation; its memory is rebuilt the
same way. The compressor sends historical text to the configured provider.

Not ported: the spec's provider cache breakpoints inside the view (§8), subagents (§9),
and HTML export (§10).

## Living world

Company OS keeps an append-only ledger of its living world (small checked
function definitions people request, accept, call, repair and roll back; see
`docs/company-os/LIVING_WORLD.md`). The sketch can copy that ledger, read-only,
into the memory log as messages of kind `world`, so the agent remembers what the
world holds and why and can `zoom` into it like any other message:

```text
world: accepted invoice-total v2 by alice
world: invoice-total call failed: division by zero (args [10,0])
```

Off by default. To turn it on:

```sh
COMPANYOS_WORLD_SYNC=1 \
HSM_COMPANY_ID=... HSM_PRINCIPAL_TOKEN=... HSM_COMPANY_API_BEARER_TOKEN=... \
node main.mjs          # HSM_COMPANY_API_BASE defaults to http://127.0.0.1:3847
```

Before each run builds its view, the sketch fetches the 100 most recent events
(`GET .../world/events`) and appends the new ones. Each event becomes at most one
message, keyed by its event id; the key is stored in the same transaction as the
message, so restarts and overlapping windows never duplicate it. An unreachable
Company OS, an HTTP error or a bad answer prints one short warning per outage and
the turn continues. Credentials come from the environment only and are never
printed or stored. A memory file written before this feature upgrades in place
(a new `keys` table; no existing table changes).

`/world` lists the accepted definitions (`GET .../world`). It needs the same three
credentials but not `COMPANYOS_WORLD_SYNC`. The sketch only ever issues these two
GETs: there is no Company OS governance plane here, so it cannot request, propose,
accept or call anything in the world. Postgres stays the authority; the log is a
view. Events older than the window that arrived while the sketch was not running
are not backfilled.

## Pi Durable primitives

- Storage and checkpoints persist interrupted execution.
- `resume()` schedules unfinished work after reopening.
- `requestId` deduplicates submissions when a caller supplies a stable ID. This
  interactive sketch does not deduplicate repeated human input.
- `fork` branches a conversation at an entry.
- `watchEvents` observes conversation events; this sketch prints final text.

The SQLite node adapter needs `node:sqlite` (Node ≥ 22.19). Alternate SQLite or
JSONL adapters must also place authoritative history outside worktrees.

Run `bun run test` for local storage/recovery and memory tests (the script invokes Node).
The memory tests drive a real Harness with pi-ai's faux provider.
No model credentials or live
provider calls are required.
