# companyos-durable

Shared normal-machine runtime on [Pi Durable](https://earendil.com/posts/pi-durable/),
with terminal and HTTP transports. Conversation
history and execution checkpoints live in a private per-user SQLite file outside
the checkout. Removing a worktree does not remove the conversation.

This is separate from the Company OS control plane. It runs on a normal machine
with Node ≥ 22.19, without Cloudflare. Export/import moves complete sessions
between machines; it does not synchronize simultaneous writers or provide Company
OS tenant authorization. Cloudflare is a future host, not a requirement or a
verified target of this package.

## Run

```sh
cd services/companyos-durable
bun install
node main.mjs
echo "summarize ./README.md" | node main.mjs
```

`runtime.mjs` owns Harness startup, recovery, memory hooks, submission and
authoritative answer retrieval. `node-host.mjs` supplies upstream Node SQLite,
process ownership, execution environment, models and tools. `main.mjs` and
`server.mjs` use that same runtime. `memory-core.mjs` contains the memory algorithm
without Node or Cloudflare imports; `memory.mjs` supplies its Node SQLite factory.
A future host implements `acquire()` returning storage, memory, execution env,
agent, optional root configuration, and resource cleanup. It must preserve the
same memory-store SQL contract, ownership and checkpoint semantics.
The memory store contract is synchronous `exec(sql)` and
`prepare(sql).get(...params)/all(...params)/run(...params)`, including SQL
transactions. Cloudflare's storage API will require an adapter for this contract.

For a persistent local HTTP process:

```sh
COMPANYOS_SESSION=release-review COMPANYOS_HTTP_TOKEN="$LOCAL_CHAT_TOKEN" node server.mjs
```

Set `LOCAL_CHAT_TOKEN` to a private token of at least 16 characters. The service
binds only to `127.0.0.1`, on `COMPANYOS_HTTP_PORT` (default 8787). All routes require
`Authorization: Bearer <token>`. `GET /status` returns runtime status, `GET /view`
returns the memory view, `GET /memory/tree` returns `{ tree, openui }` (a read-only
snapshot of the summary tree's view lines and a `MemoryTree` visual built from it;
see `memory-tree-visual.mjs`; no model call), and `POST /chat` accepts
`{"content":"your message","requestId":"stable-client-request-id"}`. The response
contains the durable submission status and final `text`. Reusing a request ID
recovers the original submission, including after restarting the process; do not
reuse it for different input. Requests are limited to 100,000 bytes and 16 pending
submissions, which the runtime executes serially. A disconnected HTTP client does
not erase its admitted work. Terminal and HTTP processes cannot own the same
session concurrently; stop one before reopening it with the other.

## Move a complete session to another normal machine

Stop its terminal or HTTP process, then export both databases:

```sh
COMPANYOS_SESSION=release-review node main.mjs --export-session /absolute/backups/release-review
```

Copy the entire directory to the destination machine and import into an empty
session:

```sh
COMPANYOS_SESSION=release-review node main.mjs --import-session /absolute/backups/release-review
COMPANYOS_SESSION=release-review node main.mjs
```

The versioned bundle contains SQLite snapshots of execution records/checkpoints
and OptChat messages, summary nodes, projection cursor, selected view and frozen
turns, plus SHA-256 checksums. It retains the source and refuses to replace either
destination database. It requires the pinned Pi Durable 1.0.0 schema/version.
Credentials and workspace files are not supplied by the transfer mechanism;
history includes whatever text was previously recorded. Unfinished tasks still
require their original workspace and compatible tools/extensions to resume.

If publication was interrupted, startup refuses the incomplete pair. Run
`node main.mjs --recover-import` with the same session/storage settings to verify
the retained staged copies and finish publication. A checksum mismatch fails
without deleting history. Export/import needs sole session ownership; copying
live database files manually does not provide the same guarantee.

This bundle is currently for normal machines. A future Cloudflare adapter also
needs a host-native importer; copying these SQLite files into a Durable Object
has not been implemented or tested. The existing Cloudflare branch remains
separate and has not been switched to this shared runtime.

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
- **View.** A list of tree lines covering the whole chat: recent messages one per line,
  older ones coarser. Its budget counts the rendered `<chat>` block (line labels,
  newlines and wrapper). Once it passes 128,000 bytes, one batch merges the most due
  pairs, by the age of each pair's last message, until it is at most 64,000 bytes.
  A batch waiting on unbuilt parents stays active, also across reopen; one with no
  sibling pair left ends. Between batches lines only append, so its start stays
  stable between turns. The compressor's context is this view merged further
  (16,000–32,000 bytes), re-derived whenever the view merges. The selected layout persists across reopen and
  transfer; older memory databases acquire a saved layout on their first reopen.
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

Not ported: the spec's provider cache breakpoints inside the view (§8) and HTML export (§10).
Native subagents use isolated summary trees as described below.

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

## Durable subagents and workflows

The terminal and HTTP runtime provide native orchestration inspired by
[tintinweb/pi-subagents](https://github.com/tintinweb/pi-subagents). Its coding-agent
extension API differs from Pi Durable; this package implements the capabilities
against durable conversations, tasks and documents instead of loading that extension.

### Agents, ownership and memory

`Agent({prompt, subagent_type?, name?, model?, tools?, run_in_background?, resume?,
isolation?, schedule?})` starts an isolated conversation. Background execution is
the default; `run_in_background:false` returns the final result inline. Models use
`{provider,modelId}`. `get_subagent_result({id,wait?})`,
`steer_subagent({id,message})`, `stop_subagent({id})` and `list_subagents({})`
manage children by ID or name. `list_subagent_types({})` discovers configured types.

Spawn, steering and notification admission IDs survive process restarts. Background
completion is delivered as a durable parent follow-up; `notify:false` suppresses
that follow-up when a workflow joins its children. Four children can run across the
fleet at once; extra admissions fail explicitly rather than silently queueing.

Each child has a separate OptChat log, summary tree, projection cursor and frozen
turns in namespaced tables in the existing memory database. Restart and complete
session export/import retain these tables. Children do not inherit parent context.
Host adapters with memory must provide `memoryForConversation(id)`; a missing
isolated store aborts child preparation before sending a raw transcript.

### Custom agent files and nested delegation

The Node launcher discovers `.agents/agents/*.md` and `.pi/agents/*.md` under
`COMPANYOS_CWD`, plus `~/.agents/agents/*.md` and `~/.pi/agent/agents/*.md`.
Project definitions override global definitions, and `.pi` overrides `.agents`.
Types are addressed case-insensitively. The built-in `general-purpose` type needs
no file. Definitions are loaded at startup; reopen after editing them.

```markdown
---
name: reviewer
model: openrouter/openai/gpt-oss-120b:free
tools: [read, Agent, get_subagent_result, steer_subagent, stop_subagent, list_subagents]
disallowed_tools: [bash]
allowed_subagents: [reader]
max_depth: 2
---
Review the assigned changes. Delegate focused reading to reader when useful.
Return findings with file locations and evidence.
```

The body supplies instructions. Supported frontmatter is YAML scalar values and
string lists, including multiline lists; complex YAML structures are unsupported.
Supported behavior fields are `name`, `model`, `tools`, `disallowed_tools`,
`allowed_subagents` and `max_depth` (camelCase equivalents also accepted).
Thinking-level and colored-badge fields are not applied.

Nested delegation is off by default. `allowed_subagents` opts a definition in;
children can start only allowlisted types, within the default maximum depth of two.
They can inspect, steer or stop only their own children. Tool selection remains
bounded by the parent's available tools. Explicit tool lists must include the
needed delegation tools. When a parent finishes or stops, its live descendants
are stopped and joined. The root FleetView can observe all descendants.

### Worktree isolation

`Agent({prompt:"Implement the change", isolation:"worktree"})` creates a Git
worktree from committed `HEAD`, on a deterministic `codex/subagent-*` branch under
the session's persistent data directory. Agent tools run with that worktree as
cwd. Dirty source-checkout changes are not copied. Replay reuses the same worktree,
and resuming a child keeps its workspace and existing files.

Worktrees and branches remain after completion. This runtime does not auto-commit,
merge, remove or discard agent edits. Worktree isolation changes tool cwd; it is
not an operating-system filesystem sandbox. A configured data directory inside
the source checkout is refused for worktrees. History transfer includes worktree
references, not workspace files; separately preserve/copy the Git repository and
worktree files when moving an unfinished session.

### FleetView

In terminal chat, `/agents` opens a live fleet screen. At an empty prompt, Down or
Left opens it directly. Up/Down selects `main` or an agent; Enter opens the live
transcript. In the viewer, Up/Down or PageUp/PageDown scrolls; the bottom follows
new content, while scrolling up pauses following. Enter composes steering for a
running child, and a second Enter sends it. Escape cancels composition, returns to
the list, then exits the fleet. Press `x` twice to stop a viewed child. Completed
agents remain available for inspection. The screen restores the previous terminal
and keyboard state on exit and strips control sequences from transcript text.

Authenticated HTTP hosts expose `GET /agents`, `GET /agents/<id>` for the latest
200 transcript entries, and `POST /agents/control` with `{id,action:"steer",message,
requestId}` or `{id,action:"stop"}`. Steering requires a stable request ID. These
routes use the same Bearer token and loopback binding as `/chat`.

### Scheduling

Pass `schedule` to `Agent`, or call `schedule_subagent`. Formats are `"+10m"` for a
one-shot, an ISO timestamp with timezone, `"5m"` for a recurring interval, or a
six-field UTC cron expression such as `"0 0 9 * * 1"`. Explicit objects `{at}`, `{every}`
and `{cron}` are also accepted. Minimum interval is one second.

Schedules are persisted session documents and fire while the session process is
running. Reopening catches up one missed occurrence; recurring intervals coalesce
missed fires. Each occurrence admits a fresh child with a deterministic request ID;
recovery after admission does not create another child. Named recurring agents get
unique occurrence aliases while the schedule keeps the original name. Foreground
execution and `resume` are refused for scheduled agents.

Use `list_subagent_schedules({})`, `cancel_subagent_schedule({id})`, terminal
`/schedules`, or authenticated `GET /schedules`. Cancellation joins any already
claimed admission batch, then prevents future fires; admitted children continue.
Capacity/admission errors remain visible on the schedule and retry on later ticks.
Closing the runtime joins its active scheduler tick before closing storage. This
is a session scheduler, not an always-on daemon: a stopped terminal or HTTP process
cannot execute a scheduled job until reopened.

### JavaScript and declarative workflows

`SubagentWorkflow({script,args?,max_workers?})` executes inline async JavaScript in
a worker-thread VM with finite wall time and memory limits. Only serialized JSON
crosses the VM boundary. Scripts have no host functions, modules, filesystem or
network access; `Date`, `Math.random`, dynamic code generation and imports are
unavailable. Tool execution by agents remains subject to their normal permissions.

The script can call `agent(prompt,options)`, `parallel(thunks)`,
`pipeline(items,...stages)`, `phase(title)` and `log(message)`, and read `args`.
Agent options include `label`, `name`, `agentType`, `model`, `tools` and `isolation`.
Agent calls return final text, or null for an unsuccessful child. `budget.total`
is null because this harness has no token-budget directive. A script may declare
`export const meta = {...}`. Phases and logs are returned in the workflow result.

```js
SubagentWorkflow({args:{files:["auth.mjs","storage.mjs"]}, max_workers:2, script:`
  export const meta = {name:"review"};
  phase("review");
  return await pipeline(args.files,
    file => agent("Inspect " + file, {agentType:"reader"}),
    findings => agent("Review these findings: " + findings));
`})
```

Pipelines advance each item as soon as its stage finishes; there is no sibling
barrier. Agent concurrency and total admissions are bounded. Durable memo records
reuse children on replay, reject changed replay specifications, and retain finished
workflow results. Errors, deadlines and parent cancellation terminate the worker
and stop/join its admitted children; un-awaited agent calls fail explicitly.

Existing `SubagentWorkflow({stages:[{agents:[{prompt,name?,model?,tools?}]}],
max_workers?})` declarative workflows remain supported. Their stages have barriers,
and a failed batch ends downstream execution after joining its admitted children.

Remaining upstream differences: saved workflow files, nested `workflow()`
composition, schema/gate/resume workflow options, workflow inspector cards, fuzzy
model names, context forks, skill preloading, agent mentions, separate widgets and
Pi event-bus RPC are not implemented. Unsupported Agent/workflow options fail
explicitly. Workflow tools execute in the calling turn rather than a detached
workflow card. This is capability support with documented differences, not a claim
that every upstream script or UI behavior runs unchanged.
