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

ChatGPT branches are bounded to the export's active `current_node` ancestry.
Claude attachments retain only names, sizes, media types, and timestamps; file
content is omitted. Claude Code emits text, thinking, tool-call, tool-result,
and attachment-marker events. Codex emits user/provider messages and modern
`response_item` tool calls/results while recording omitted duplicate
projections, reasoning records, and telemetry classes in provenance.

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

## Read-only semantic index and quality mining

`scripts/ai_corpus_semantic_index.py` exposes one deep module through four
operations: `build`, `search`, `analyze`, and `propose`. It can stream records directly
from the same raw histories through the normalizers above, so a multi-gigabyte
normalized JSONL intermediate is not required.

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

To make this private history available to governed Company OS harnesses, set
the absolute mode-0600 index path on the MCP process:

```bash
HSM_AI_CORPUS_INDEX="$HOME/.hsmii/private-corpus/index.sqlite3" \
  npm --prefix services/company-os-mcp-server run mcp
```

The advertised `company_os_private_corpus_search` tool accepts a bounded query,
mode, source, kind, result limit, and excerpt limit. It invokes the fixed local
search adapter without a shell, returns only bounded redacted excerpts and
hashed provenance, and labels every result `instructionAuthority=none` and
`corpusTrust=untrusted_redacted_evidence`. An unset index is reported as
`available=false`; Company OS never guesses a path. Retrieval does not write
tenant memory or promote a memory, skill, eval, or documentation candidate.

`HSM_AI_CORPUS_SEARCH_SCRIPT` and `HSM_AI_CORPUS_PYTHON` are optional local
operator overrides for packaged layouts. The index remains mandatory and must
be an absolute regular non-symlink file with no group/other permissions.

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
