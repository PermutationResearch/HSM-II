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

## Pi Durable primitives

- Storage and checkpoints persist interrupted execution.
- `resume()` schedules unfinished work after reopening.
- `requestId` deduplicates submissions when a caller supplies a stable ID. This
  interactive sketch does not deduplicate repeated human input.
- `fork` branches a conversation at an entry.
- `watchEvents` observes conversation events; this sketch prints final text.

The SQLite node adapter needs `node:sqlite` (Node ≥ 22.19). Alternate SQLite or
JSONL adapters must also place authoritative history outside worktrees.

Run `bun run test` for local storage/recovery tests (the script invokes Node).
No model credentials or live
provider calls are required.
