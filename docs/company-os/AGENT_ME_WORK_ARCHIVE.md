# Agent-Me combined work archive

The work archive makes Claude Code, Codex, OMP/Pi, archived thread databases,
and saved work searchable from Agent-Me. It is separate from confirmed personal
memory. Generated text retains its author role; database-only user projections
remain unknown-authored because their original session metadata is absent.

## Build

Unlock the existing `AI-History-Vault.sparsebundle` in Finder. The default mount
is `/Volumes/AI History Vault`. Use a fresh output directory outside any checkout:

```bash
python3 scripts/agent_me_work_archive.py \
  --history-kit "$HOME/ai-history-kit" \
  --output '/Volumes/AI History Vault/agent-me/work-YYYY-MM-DD'
```

The existing local ai-history-kit supplies Claude/Codex attribution and compressed
rollout readers. Its normal tool-output clipping is disabled for this archive.
The OMP and Codex thread-database adapters are repository scripts. Large thread
databases use private temporary read-only processing snapshots when local space
allows. The live Codex capture is retained in encrypted `raw-snapshots/` with a
verified receipt, fixing the capture cutoff across resumes. Exact completed
database snapshots are reused by digest. Raw sources stay unchanged.

Inputs include current native sessions; the September LaCie archive; relevant
Claude/Codex transcript tar files in dated Mac Storage Archive directories; the
vault's native copies and thread snapshots; and all legacy normalized conversations, including older events in sessions
that also have current native files. A late rescue pass also reads the older August
normalized archive, October scratchpads, and whitelisted OMP prompt/recap/title
tables through a WAL-aware read-only connection. OMP auth/configuration databases
are excluded. Exact file copies and repeated event content
are skipped while their origin references are retained.

The saved-work importer adds skills, plans, memory notes, task artifacts,
visualizations, current and archived generated-file references, and the archived
Hearth OMP prototype, OMP extension source, and OMP blob references. It does not execute skills or apply prototype patches.
Text and code are indexed in full, with redaction. Images and other binary assets
are catalogued by reference; their pixels and contents are not interpreted.
Coverage evidence records missing scoped roots and deliberate exclusions.

## Completion and recovery

A successful build writes `IMPORT.json` with `completed: true`, SQLite quick-check
results, source counts, and the final SHA-256. `work-index.sqlite3` is mode 0600.
Full text is retained in ordered chunks, and `record_origins` links conversation
IDs to original files or archive members. Source data is never modified.

An interrupted candidate can be continued with the same arguments plus
`--resume`. Known inputs whose modification times predate the original build are
reused; changed inputs are read again. Vault mirrors can also reuse an already
indexed canonical digest declared by the existing catalogue when size/time
metadata agrees. These catalogue-based reuses have a separate receipt counter
and are not claims that every mirror payload was reread. Resume is for a candidate that is **not attached to a running app**.
The build uses WAL/NORMAL with coarse automatic checkpoints. Finalization
requires a successful truncating checkpoint and DELETE journal mode before
verification and hashing; never remove sidecars by hand. An OS crash or power
failure may lose recent candidate commits, so interrupted candidates must be
recovered and verified, or rebuilt. Never attach an incomplete build.
Build a fresh version for future refreshes rather than mutating an index that
Agent-Me has opened with immutable/read-only access.

The corpus builder now creates the FTS table with `detail=full`, so SQLite can
rank search results by term frequency. Existing and resumed older candidates
retain their original FTS settings; attaching or resuming them does not fix
their ranking. To obtain ranked results, build a fresh candidate from the
original sources and verify it before changing the configured index path and
digest. Do not rebuild from `documents.excerpt`: excerpts can be truncated and
do not contain all indexed text. Preserve the previous index and source data.

## Attach to Agent-Me

After successful verification, preserve the existing private environment and
update these keys in Agent-Me's ignored `private/personal.env`:

```text
PERSONAL_CORPUS_INDEX=<absolute completed work-index.sqlite3 path>
PERSONAL_CORPUS_SHA256=<IMPORT.json sha256>
PERSONAL_CORPUS_INCLUDE_WORK=true
PERSONAL_CORPUS_CHAT_ENABLED=true
PERSONAL_CORPUS_RESULT_LIMIT=10
PERSONAL_CORPUS_EXCERPT_CHARS=2000
```

Restart the loopback-only backend. Authenticate with the existing workspace token
and check `/api/v1/personal/corpus/status`, search, and private chat. The status
must report verified, all-events scope, and enabled chat grounding. Public chat
must continue to exclude the private archive. No personal entry is created or
confirmed by corpus retrieval. The initial index uses local full-text search;
this build does not create embeddings or train a model. If a model provider is
configured, retrieved excerpts are sent to that provider by Agent-Me's existing
private-chat path.

Keep the vault mounted while using the archive. To restore the earlier setup,
restore the prior private environment and restart the backend. Existing personal
entries and the earlier owner-only index are preserved.

## Focused checks

```bash
python3 -m unittest \
  tests.test_ai_conversation_corpus \
  tests.test_codex_thread_history_source \
  tests.test_agent_me_work_archive \
  tests.test_agent_me_saved_work \
  tests.test_agent_me_archive_rescue \
  tests.test_agent_me_sqlite_staging \
  tests.test_agent_me_work_archive_cli
```
