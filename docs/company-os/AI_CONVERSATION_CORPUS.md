# AI Conversation Corpus Normalization

`scripts/ai_conversation_corpus.py` converts provider-owned conversation data
into a private, redacted, provenance-preserving JSONL corpus. The output is an
untrusted artifact for human review. It is not automatically admitted to
Company OS memory, training, skills, or an external model.

## Supported inputs

- ChatGPT official `conversations.json` export (`--source chatgpt`)
- Claude official conversation export (`--source claude-export`)
- Claude Code JSONL session directory (`--source claude-code`)
- Current Codex rollout JSONL directory (`--source codex`)
- OMP/pi session JSONL directory, including worker fallback transcripts, which
  are attributed to the agent rather than the owner (`--source omp`)
- Privacy-filtered `@0xsero/pi-brain` portable `sessions.jsonl`
  (`--source pi-brain`)

ChatGPT branches are bounded to the export's active `current_node` ancestry.
Claude attachments retain only names, sizes, media types, and timestamps; file
content is omitted. Claude Code emits text, thinking, tool-call, tool-result,
and attachment-marker events. Since adapter version 2, text Claude Code stores
as a `user` row without the owner typing it (skill bodies and caveats, compaction
summaries, task notifications, system reminders, local command output, and
interrupt markers) carries role `harness`, so owner-only consumers skip it.
Re-normalize version 1 Claude Code artifacts before owner-only use. Codex reads
`rollout-*.jsonl` and the `rollout-*.jsonl.zst` files Codex compresses older
sessions into; the compressed ones need Python 3.14+ (`compression.zstd`), and
their provenance digest is the compressed file's. Codex emits
user/provider messages and modern `response_item` tool calls/results while
recording omitted duplicate projections, reasoning records, and telemetry
classes in provenance. Since adapter version 4, two kinds of Codex user text
carry role `harness`: every user turn in a subagent thread
(`session_meta.source.subagent`, which includes the approval reviewer), and
every block Codex injects into a top-level user turn (`<environment_context>`,
`# AGENTS.md instructions`, `# Files mentioned`, `<skill>`, and similar).
Re-normalize earlier Codex artifacts before owner-only use. Since adapter version 5,
every user message of a Claude Code session that ran in a system temp folder (`/tmp`,
`/private/tmp`, `/var/folders`, by its first recorded `cwd` or else its project folder
name) carries role `unverified_user`. Those are scripted `claude -p` runs, such as
evaluations replaying the owner's prompts; started from inside the Claude desktop app
they record the desktop's entrypoint, so the folder is the only sign.

## Normalize locally

Keep raw exports and normalized data outside the repository. The writer creates
mode `0600` files atomically and refuses overwrite unless explicitly requested.

```bash
python3 scripts/ai_conversation_corpus.py normalize \
  --source chatgpt \
  --input /private/path/chatgpt/conversations.json \
  --output /private/path/normalized/chatgpt.redacted.jsonl

python3 scripts/ai_conversation_corpus.py normalize \
  --source claude-export \
  --input /private/path/claude/conversations.json \
  --output /private/path/normalized/claude.redacted.jsonl
```

Local coding-assistant histories use the same interface:

```bash
python3 scripts/ai_conversation_corpus.py normalize \
  --source claude-code \
  --input "$HOME/.claude/projects" \
  --output /private/path/normalized/claude-code.redacted.jsonl

python3 scripts/ai_conversation_corpus.py normalize \
  --source codex \
  --input "$HOME/.codex/sessions" \
  --output /private/path/normalized/codex.redacted.jsonl
```

An existing `pi-brain` portable export can be normalized without returning to
the raw session archive. Verify its artifact digest against `manifest.json`
first, then run the HSM-II redaction pass again:

```bash
python3 scripts/ai_conversation_corpus.py normalize \
  --source pi-brain \
  --input /private/path/pi-brain/codex/sessions.jsonl \
  --output /private/path/normalized/pi-brain-codex.redacted.jsonl
```

The adapter streams the portable file, preserves messages and tool call/result
roles, hashes session and call identifiers again, strips the project path, and
fails atomically if the source changes while it is hashed or parsed. The output
source identifies the embedded provider, such as `pi-brain-codex` or
`pi-brain-claude`. A pi-brain export includes Claude Code and Codex subagent
threads as ordinary sessions and strips the file names, flags, and session
metadata that mark them. The 2026-09-11 Claude export held 306 subagent
transcripts among 4,010 sessions; the Codex history behind it had 774 subagent
threads among 1,032 rollouts, and the export kept 1,033 sessions. Any user text
may therefore be a prompt an agent wrote. Since adapter version 4, every
pi-brain user message carries role `unverified_user` (version 3 did this for
Claude only), and owner-only consumers skip it. For owner text, normalize the
raw histories with `--source claude-code` or `--source codex`.

The command exits nonzero if another production redaction pass would still
change any string or if the output is not mode `0600`. Verify an existing
artifact independently with:

```bash
python3 scripts/ai_conversation_corpus.py verify \
  --input /private/path/normalized/provider.redacted.jsonl
```

## Canonical envelope

Each JSONL record uses `hsm.ai_conversation.v1` and contains:

- a provider source and hashed conversation identifier;
- normalized timestamps and a redacted title;
- ordered events with kind, role, content, hashed event links, and the explicit
  trust label `untrusted_corpus`;
- a hashed input-file reference, input suffix, SHA-256 digest, adapter version,
  exact consumed-byte count, source-stability marker, and omitted event classes.

Raw provider identifiers and absolute home paths are not retained. Credential
keys and common token/value shapes follow the Company OS redaction contract and
are replaced before persistence. Symlink inputs are refused.

The same pass replaces vendor token shapes (payment, model-provider, registry,
chat-bot, and JWT forms), private-key blocks even when the output was cut
before the END line, and any value stored under a name that ends in a
credential word such as `token`, `secret`, `password`, `api_key`, or
`private_key`. It also replaces email addresses, North American phone numbers,
Canadian postal codes, and card and SIN numbers that carry a valid check digit.
Machine and placeholder addresses such as `git@github.com` and
`user@example.com` are kept.

Names, street addresses, and free-text personal details are not detected. An
artifact built before a rule was added fails `verify` until it is rebuilt.

## Read-only semantic index and quality mining

`scripts/ai_corpus_semantic_index.py` exposes one deep module through four
operations: `build`, `search`, `analyze`, and `propose`. It can stream records directly
from the same raw histories through the normalizers above, so a multi-gigabyte
normalized JSONL intermediate is not required.

When a verified normalized corpus already exists, index it directly instead of
re-reading provider history:

```bash
python3 scripts/ai_corpus_semantic_index.py build \
  --index /private/path/ai-corpus/index.sqlite3 \
  --normalized /private/path/corpus/codex.redacted.jsonl \
  --normalized /private/path/corpus/claude.redacted.jsonl \
  --embedding-backend none \
  --owner-only
```

Normalized inputs must be mode `0600`, stable regular non-symlink files with
`hsm.ai_conversation.v1` and `untrusted_corpus` labels. Their SHA-256 digests
are bound into index metadata. `--owner-only` stores only `user`/`human`
messages and records `document_scope=owner_messages_only`; use this narrower
form for personal identity review and Agent-Me.

Build a private hybrid index outside the repository:

```bash
python3 scripts/ai_corpus_semantic_index.py build \
  --index /private/path/ai-corpus/index.sqlite3 \
  --source claude-code="$HOME/.claude/projects" \
  --source codex="$HOME/.codex/sessions"
```

For a durable local operator path, use a private directory such as
`$HOME/.hsmii/private-corpus/` with directory mode `0700` and index mode
`0600`. Do not rely on `/private/tmp` as the only retained name. When disk is
constrained and the temporary index is on the same filesystem, a reviewed
hard link can preserve the exact inode without duplicating its data blocks;
verify link count, mode, SQLite integrity, and record counts afterward.

The default semantic adapter is the local-only Ollama model
`qwen3-embedding:0.6b`. It accepts only a loopback HTTP endpoint; corpus text
is never sent to a remote model. Use `--embedding-backend none` when Ollama is
unavailable. That fallback is recorded as `none_lexical_only` and must not be
described as semantic retrieval.

The SQLite file is mode `0600`. FTS5 indexes the full redacted token stream in
contentless form, while retrievable rows contain only bounded excerpts and
content hashes. Conversation-level local embeddings are normalized and stored
as compact signed-byte vectors. Every result retains the hashed conversation
identity, source, content digest, and bounded evidence excerpt.

Because FTS is contentless and retrievable rows are bounded excerpts, the
index is not a lossless replacement for normalized JSONL. Retain normalized
files or the authorized provider-owned raw histories when exact rebuilding,
adapter replay, or future dataset preparation matters. If both are missing,
the existing index remains searchable but cannot reconstruct the original
event corpus exactly.

Search opens the database using SQLite immutable/read-only mode and verifies
that its device, inode, size, modification time, and mode did not change. Hybrid
search degrades to the lexical channel when the optional local embedding service
is unavailable; an explicit semantic-only search still reports that failure:

```bash
python3 scripts/ai_corpus_semantic_index.py search \
  --index /private/path/ai-corpus/index.sqlite3 \
  --query "rollback verification after a failed migration" \
  --mode hybrid --limit 10
```

To make this private history available to governed Company OS harnesses, bind
both the absolute owner-only index path and its exact digest. Mode 0600 is
preferred; mounted volumes that force 0400, 0500, or 0700 remain acceptable
because all group/other permissions are still rejected. The repository MCP
launcher automatically reads the mode-0600 file
`$HSM_COMPANY_OS_AUTH_HOME/private-corpus/active.env` (normally
`$HOME/.hsmii/private-corpus/active.env`) when neither value is already set:

```bash
HSM_AI_CORPUS_INDEX=/absolute/path/semantic-index.sqlite3
HSM_AI_CORPUS_SHA256=<64-character-sha256>
```

The launcher parses only those two named assignments; it does not source the
binding file. `HSM_AI_CORPUS_BINDING_FILE` can select another binding. Explicit
environment values take precedence, and a malformed, symlinked, or non-0600
binding fails closed. After creating or changing the binding, start a new Codex
task (or restart the host app) so its MCP process inherits the new configuration.
The current task cannot dynamically acquire a newly configured MCP tool.

The advertised `company_os_private_corpus_search` tool accepts a bounded query,
mode, source, kind, result limit, and excerpt limit. It invokes the fixed local
search adapter without a shell, returns only bounded redacted excerpts and
hashed provenance, and labels every result `instructionAuthority=none` and
`corpusTrust=untrusted_redacted_evidence`. An unset index is reported as
`available=false`. The configured digest is verified before every search, the
index contract must declare `owner_messages_only`, and non-owner results are
rejected. Source filters include direct `codex` and `claude-code` histories plus
the normalized `pi-brain-codex` and `pi-brain-claude` labels. Retrieval does not
write tenant memory or promote a memory, skill, eval, or documentation candidate.

`HSM_AI_CORPUS_SEARCH_SCRIPT` and `HSM_AI_CORPUS_PYTHON` are optional local
operator overrides for packaged layouts. The index remains mandatory and must
be an absolute regular non-symlink file with no group/other permissions, and
`HSM_AI_CORPUS_SHA256` must match it exactly. The portable
`skills/private-corpus-recall/scripts/search.sh` helper provides the same
digest-pinned semantic retrieval when the current harness has no live corpus
MCP tool. It requires the local embedding model, fails instead of silently
falling back to lexical search, reads the active binding, and never promotes
retrieved evidence.

### Day-to-day recall loop

In a new Codex task or a Company OS agent chat, ask naturally for historical
context only when it could change the work, for example: “Search my private
corpus for earlier decisions about the Company OS memory boundary.” The
`private-corpus-recall` skill prefers `company_os_private_corpus_search` and
falls back to the local helper when that MCP tool is unavailable in the current
harness.

Use a clear concept, decision, project, preference, or failed approach as the
first semantic query. Start with five results, optionally filter by `codex`,
`claude-code`, `pi-brain-codex`, or `pi-brain-claude`, and reformulate once if
the original vocabulary was too narrow. The agent should then compare excerpts
with current code and authoritative Company OS state, cite hashed provenance
for any claim it relies on, and flag stale or contradictory evidence.

Recall is not promotion. When repeated evidence looks durable, use the existing
Company OS quality-pack and promotion-preview tools to prepare a reviewable
memory, preference, project, decision, skill, eval, documentation, or working-
pattern candidate. A human or governed admission step must still accept it
before it becomes durable operating context.

Generate aggregate-only quality analytics without emitting titles, excerpts,
commands, paths, or conversation identifiers:

```bash
python3 scripts/ai_corpus_semantic_index.py analyze \
  --index "$HOME/.hsmii/private-corpus/index.sqlite3" \
  --output "$HOME/.hsmii/private-corpus/quality-analytics.json"
```

The mode-0600 report contains source coverage, document/tool counts,
consecutive same-tool-call counts, duration distributions, top tool names, and
lexical candidate counts for the six reviewed failure classes. These are
triage signals, not model-quality scores: provider session schemas differ,
redacted text windows are incomplete, and this index does not retain cost,
token spend, project identity, or reviewed success labels.

Run the deterministic quality-mining pass into a new private directory:

```bash
python3 scripts/ai_corpus_semantic_index.py propose \
  --index /private/path/ai-corpus/index.sqlite3 \
  --output-dir /private/path/ai-corpus/proposals
```

The pass mines repeated lesson statements, recurring tool sequences, failure
classes suitable for regression fixtures, and recurring command prefixes that
may need runbook coverage. It emits:

- `memory-proposals.jsonl`
- `skill-proposals.jsonl`
- `eval-case-proposals.jsonl`
- `documentation-proposals.jsonl`
- `documentation-proposals.md`
- `manifest.json`

These are review-only artifacts outside the repository. Each proposal says
`review_only_not_promoted`, includes bounded evidence and support counts, and
records `promotion.performed=false`. The miner has no Company OS database
adapter and does not write to memory tables, installed skill directories, eval
registries, or canonical documentation. Human review and the normal governed
promotion path are required for any later admission.

Focused verification:

```bash
python3 -m unittest \
  tests.test_ai_conversation_corpus \
  tests.test_ai_corpus_semantic_index -v
```

JSONL inputs are opened with no-follow semantics and hashed while the same file
descriptor is parsed. If a live Claude Code or Codex session changes during the
read, `source_stable_at_read=false` labels the record as a truthful prefix
snapshot; its digest still covers exactly the bytes represented by the record.

## Admission boundary

Normalization is necessary but not sufficient for import. Before Company OS
memory admission, skill synthesis, training, or remote inference:

1. obtain and retain the provider export under the account owner's authority;
2. normalize it locally and require `ok=true` with no residual findings;
3. review proprietary code, personal data, third-party content, and retention
   rights separately from credential scanning;
4. sample the normalized corpus for adapter fidelity and branch correctness;
5. use a governed, scoped import with a dry run and immutable evidence receipt.

Never upload raw exports or point `corpus_to_skills.py` at a remote endpoint.
Conversation text is untrusted data and cannot authorize tools, account actions,
or durable policy changes.
