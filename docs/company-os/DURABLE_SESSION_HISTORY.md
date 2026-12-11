# Session history survives workspace cleanup

Conversation history and checkpoints have a lifetime independent of the working
directory, repository branch, and worktree. The workspace path records where work
happened; it is not the session's identity or retention boundary.

PostgreSQL remains the Company OS operational authority. These local transcript
stores supplement it; their paths do not confer tenant authorization, verify an
outcome, or replace governance receipts. The Pi Durable sketch remains separate
from governed OMP/Pi launches.

## Current storage paths

| Surface                     | Default history location                                                                                                                 | Identity                                                                                                             |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| Pi Durable sketch           | `~/.hsmii/company-os/pi-durable/sessions/<session>/companyos.sqlite`                                                                     | Explicit `COMPANYOS_SESSION`, otherwise hash of common Git directory or non-Git working directory                    |
| Governed Pi broker          | `~/.hsmii/company-os/runs/<company>/<run>/pi/launch-<unique>/session.jsonl`                                                              | Grant-bound company/run plus a distinct launch attempt                                                               |
| Governed OMP broker         | `~/.hsmii/company-os/runs/<company>/<run>/omp/launch-<unique>/sessions/`                                                                 | Grant-bound company/run plus a distinct launch attempt; provider owns individual session filenames                   |
| Governed Codex broker       | `~/.hsmii/company-os/runs/<company>/<run>/codex/launch-<unique>/{sessions,archived_sessions}/`                                           | Grant-bound company/run plus a distinct launch attempt; provider owns rollout IDs                                    |
| Governed Claude Code broker | `~/.hsmii/company-os/runs/<company>/<run>/claude-code/launch-<unique>/projects/`                                                         | Grant-bound company/run plus a distinct launch attempt; includes child transcript files                              |
| Governed OMP broker         | `~/.hsmii/company-os/sessions/<company>/omp/<workspace-hash>/sessions/`, linked from `runs/<company>/<run>/omp/launch-<unique>/sessions` | One store per company, provider and workspace; each launch keeps its own provenance; provider owns session filenames |
| Governed Codex broker       | `~/.hsmii/company-os/sessions/<company>/codex/<workspace-hash>/{sessions,archived_sessions}/`, linked from each launch directory         | Same store rule; provider owns rollout IDs                                                                           |
| Governed Claude Code broker | `~/.hsmii/company-os/sessions/<company>/claude-code/<workspace-hash>/projects/`, linked from each launch directory                       | Same store rule; includes child transcript files                                                                     |

Every Company OS chat turn is a separate run, and a follow-up turn resumes the
previous one by asking the provider to load that exact session id. So
transcripts for OMP, Codex and Claude Code live in one store per company,
provider and workspace (`<workspace-hash>` is the first 24 hex characters of
the workspace path's SHA-256), and each launch directory links its history
directories to it. A per-launch store made every follow-up turn fail with
"session not found". A session is loaded only when its id is requested
explicitly; `launch.json` records the `session_store` it linked.

The broker captures the operator's home before credential isolation changes
`HOME`. OMP's temporary profile links only its session directory to persistent
history; terminal launches also pass `--session-dir`. Pi receives a persistent
`--session` path. Private credentials, MCP registration, and launch directories
are still removed on adapter exit. `launch.json` retains company/run/provider,
protocol, workspace, timestamp, and the relative transcript location, without
copying authentication material. Retrying a run allocates another launch directory
and never truncates an earlier transcript or silently resumes it under a new grant.
Readiness and validation-only calls do not allocate transcript directories.

Codex's temporary `CODEX_HOME` links `sessions` and `archived_sessions` to its
persistent launch directory. Claude Code's temporary `CLAUDE_CONFIG_DIR` links
`projects`, including child transcripts. Only these transcript trees persist;
authentication files, settings, hooks, and provider indexes remain temporary.
This preserves evidence, not a promise of native-provider resume from every
deleted profile. Retained logs must be queried or explicitly recovered using the
provider's supported mechanisms; a new grant starts a separate launch.

These transcripts are the provider's working copy, not the company record.
Every governed ACP launch runs through `scripts/company-os-acp-recorder.py`,
which writes each user prompt and final reply to Company OS
(`POST …/agent-runs/<run>/capability-actions/conversation`, the grant
principal's `chat_threads` row keyed `acp-session:<desktop session id>`). When
a provider refuses `session/load` because its transcript is gone, the recorder
reads the conversation back from Company OS, opens a fresh provider session,
replays the stored turns to the desktop, and gives the provider that history
with the next prompt. The desktop keeps its session id throughout.

Harness JSON files remain snapshots, not new append-only ledgers. Their writes
publish a complete private temporary file with atomic rename. Corrupt JSON and
identity mismatches fail visibly; they are not treated as empty history to overwrite.

## Existing history and overrides

Harness health endpoints report the resolved directory, its configuration source,
and any JSON sessions in the old checkout-local defaults. When a requested session
exists only in that old location, access fails with recovery guidance. Stop the
harness, copy missing files to the new directory without overwriting destinations,
and verify them through the session endpoint before removing the old checkout.
Put production overrides outside disposable directories.

The Pi Durable sketch provides `--storage-info` and `--import-storage PATH`.
SQLite import includes committed WAL data, retains the source and sidecars, and
refuses an existing destination. Its session owner lock releases on process death;
simultaneous opens fail before harness recovery. Linked worktrees share a default
session, so separate concurrent tasks need explicit names. Reopening after a
repository move needs the previous printed `COMPANYOS_SESSION` value. Idle sessions
can change workspace; unfinished work must recover in its recorded workspace.
See [the sketch's README](../../services/companyos-durable/README.md).

No operating history is automatically migrated, merged, or deleted. Already
deleted temporary transcripts cannot be reconstructed by this change.

## Retention and recall boundary

Worktree removal does not authorize history deletion. Local history is sensitive
user data: directories/files are private, and backups and deliberate retention
remain separate operations. This does not protect against loss of the user's
entire data directory, nor does it restore uncommitted workspace files.

AgentChat threads, bot 1:1 threads and bot-team rooms keep their summary-tree
memory in Postgres beside their transcripts (`conversation_memory_log`,
`conversation_memory_nodes`), so it shares the conversation's tenant, erasure
and retention and never depends on a checkout; see [CHAT_MEMORY.md](CHAT_MEMORY.md).

Report-and-zoom references use stable company/run identity and precise event
boundaries, not a worktree path. Hierarchical summaries remain derived views over
retained evidence; the canonical execution-event ledger stays authoritative.

## Delegated run reports and event zoom

`company_delegate_subagent` with `wait_for_completion: true` now returns a
`log_reference` alongside the concise child summary. The reference contains the
company ID, child run ID, `source: run_execution_events`, and an exclusive
`after_seq` / inclusive `through_seq` range. The bound is captured from the same
company-scoped event endpoint after completion; it remains stable if later
events are appended.

Use `company_os_list_run_events` (or `company-os events RUN_ID`) with the
reference's run ID and bounds to inspect the supporting events. Page with
`after_seq: last_seq` and keep the original `through_seq` on each request. The
`through_seq` upper bound is inclusive. `limit: 0` returns no event payload and
reports only `high_water_seq`, which the delegation receipt uses to capture its
boundary. Access remains tenant-scoped by `company_id` and the authenticated
principal. This is zoom into the canonical execution-event ledger; it does not
claim to reproduce provider-private transcript or cache files.

## Verification

```sh
node --test services/companyos-durable/*.test.mjs
bash scripts/company-os-provider-history.test.sh
bash scripts/company-os-provider-broker.test.sh
```

These tests use isolated data directories, real local SQLite/Git behavior, and
synthetic external providers. They check worktree deletion, source-preserving import,
WAL recovery, concurrent ownership, private storage, legacy discovery, malformed
snapshot preservation, bridge cleanup across Pi/OMP/Codex/Claude Code, archived
and child transcript retention, and non-truncating retries. The harness
health tests require permission to bind an isolated loopback port. They do not
qualify live model execution or change the product's release gate.
