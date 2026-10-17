# Agent-Me memory bridge

The Agent-Me memory bridge turns the private normalized ChatGPT, Claude,
Claude Code, and Codex corpus into reviewable personal-memory candidates. It
does not copy whole conversations into Agent-Me and does not confirm any
memory automatically.

```text
provider export/history
        -> hsm.ai_conversation.v1 normalization and redaction
        -> owner-authored personal claim extraction
        -> hsm.agent_me_memory_candidate_pack.v1
        -> explicit candidate selection and dry run
        -> pending Agent-Me entries
        -> owner review in Agent-Me
```

This is separate from the Company OS harness quality pack. The quality pack
mines operational lessons, workflows, evals, and documentation. The Agent-Me
bridge mines only owner-authored facts, preferences, projects, decisions,
events, skills, and working patterns. Explicit personal statements receive
higher confidence. Repeated operating signals require support across multiple
conversations and remain lower-confidence proposals. Assistant messages,
reasoning, tool calls, and tool results cannot define the owner's identity.

## Trust contract

- Inputs must be mode `0600`, regular non-symlink JSONL files using
  `hsm.ai_conversation.v1` and `untrusted_corpus` event labels.
- The normalizer's residual credential scan runs before extraction.
- Every candidate remains `pending_owner_review`, has
  `instruction_authority=none`, and retains bounded evidence plus hashes.
- Redaction markers and common prompt-injection formulations are excluded.
- Candidate IDs and the candidate-set digest are deterministic; verification
  detects edited content or evidence.
- Conflicting values for one Agent-Me `kind + key` are linked and cannot be
  submitted together by default. An explicit `--allow-conflicting-pending`
  sends them only as pending entries so the owner can choose in Agent-Me;
  confirmation remains outside the bridge.
- The push adapter accepts only `localhost` or a literal loopback address.
- Dry run is the default. Apply requires explicit candidate IDs and a new
  mode-`0600` sidecar receipt.
- The bridge submits through Agent-Me's existing entries interface, which
  creates `pending` entries. It never calls Agent-Me's confirmation interface.

Agent-Me's current entry contract does not accept provenance metadata. The
sidecar receipt therefore binds each Agent-Me entry ID to the candidate and
evidence digests. The long-term Agent-Me interface should store that provenance
natively; until then, retain the pack and receipt together.

## 1. Normalize sources

Keep all private artifacts outside the repository. Repeat for the sources the
owner authorized:

```bash
python3 scripts/ai_conversation_corpus.py normalize \
  --source chatgpt \
  --input /private/path/chatgpt/conversations.json \
  --output /private/path/corpus/chatgpt.redacted.jsonl

python3 scripts/ai_conversation_corpus.py normalize \
  --source claude-export \
  --input /private/path/claude/conversations.json \
  --output /private/path/corpus/claude.redacted.jsonl

python3 scripts/ai_conversation_corpus.py normalize \
  --source claude-code \
  --input "$HOME/.claude/projects" \
  --output /private/path/corpus/claude-code.redacted.jsonl

python3 scripts/ai_conversation_corpus.py normalize \
  --source codex \
  --input "$HOME/.codex/sessions" \
  --output /private/path/corpus/codex.redacted.jsonl
```

If the histories were already exported with `@0xsero/pi-brain`, verify each
`sessions.jsonl` digest against its adjacent `manifest.json`, then normalize the
portable file directly:

```bash
python3 scripts/ai_conversation_corpus.py normalize \
  --source pi-brain \
  --input /private/path/pi-brain/codex/sessions.jsonl \
  --output /private/path/corpus/codex.redacted.jsonl
```

A pi-brain export yields no candidates. It mixes subagent prompts into ordinary
sessions with no marker, so its user messages carry role `unverified_user`.
Normalize the raw histories with `--source claude-code` or `--source codex`
instead. Candidates mined from an older pi-brain corpus may be an agent's
words, not the owner's.

## 2. Produce and verify the review pack

`--input` is repeatable. The command prints only counts, paths, and digests;
candidate content stays in the private output file.

```bash
python3 scripts/agent_me_memory_bridge.py propose \
  --input /private/path/corpus/chatgpt.redacted.jsonl \
  --input /private/path/corpus/claude.redacted.jsonl \
  --input /private/path/corpus/claude-code.redacted.jsonl \
  --input /private/path/corpus/codex.redacted.jsonl \
  --output /private/path/agent-me/candidates.json

python3 scripts/agent_me_memory_bridge.py verify \
  --input /private/path/agent-me/candidates.json
```

Review candidate content, evidence, confidence, sensitivity, and
`conflicts_with`. High frequency is supporting evidence, not permission to
accept a memory.

## 3. Preview and submit selected candidates

Start Agent-Me in private mode. The safest route reads its mode-`0600` token
file directly, without passing the secret on the command line or printing it:

```bash
--token-file /private/path/agent-me/private/personal.env
```

Dry-run one or more reviewed candidates:

```bash
python3 scripts/agent_me_memory_bridge.py push \
  --input /private/path/agent-me/candidates.json \
  --candidate-id amem_REVIEWED_ID \
  --api-base http://127.0.0.1:8000 \
  --token-file /private/path/agent-me/private/personal.env
```

Apply the exact selection and write a private receipt:

```bash
python3 scripts/agent_me_memory_bridge.py push \
  --input /private/path/agent-me/candidates.json \
  --candidate-id amem_REVIEWED_ID \
  --api-base http://127.0.0.1:8000 \
  --token-file /private/path/agent-me/private/personal.env \
  --apply \
  --receipt /private/path/agent-me/import-receipt.json
```

The new entries are still pending. Confirm, edit, replace, or delete them in
Agent-Me. An exact existing entry is skipped. A different existing value with
the same kind and key is reported as a conflict and is not submitted.
Use `--allow-conflicting-pending` only when the review queue should contain all
competing values; Agent-Me still requires explicit replacement confirmation.

## Current extraction scope

Version 3 recognizes explicit language such as "My name is...", "I prefer...",
"I decided to...", "I am building...", "I know how to...", and "I usually...".
Inside an owner message it skips quoted non-owner turns from a pasted
transcript: lines from `assistant:` or `[N] assistant:` up to the next `user:`
line. It accepts "Remember: ..." only as the message's first sentence, because
skill bodies and pasted prompts end with "Remember:" lines addressed to a model.
It also proposes a small catalog of recurring cross-conversation operating
signals for Agent-Me/Company OS projects, review gates, verification, local
extraction, autonomous execution, artifact explanation, private processing,
and interface taste. These synthesized candidates require repeated support,
use lower confidence, retain bounded source excerpts, and are still pending.
Unrecognized statements remain in the private source corpus rather than being
guessed into the owner's identity.

## Read-only Agent-Me corpus connection

Build an owner-only index, then configure Agent-Me's private environment with
its absolute path and exact digest:

```text
PERSONAL_CORPUS_INDEX=/private/path/semantic-index.sqlite3
PERSONAL_CORPUS_SHA256=<64-character-sha256>
PERSONAL_CORPUS_RESULT_LIMIT=10
PERSONAL_CORPUS_EXCERPT_CHARS=640
```

Agent-Me opens SQLite with `mode=ro&immutable=1`, requires mode `0600`, checks
the schema/trust/scope flags and digest, and retrieves only owner-authored
message excerpts. `/api/v1/personal/corpus/status` exposes aggregate status;
`/api/v1/personal/corpus/search` returns bounded evidence labeled untrusted,
review-only, and without instruction authority. Corpus search is separate from
private chat grounding: an excerpt affects personalized answers only after a
candidate is explicitly confirmed.

## Verification

```bash
PYTHONPYCACHEPREFIX=/private/tmp/hsm_pycache \
  python3 -m unittest tests.test_agent_me_memory_bridge -v
```

Schemas:

- `schemas/agent_me_memory_candidate_pack.v1.json`
- `schemas/agent_me_memory_import_receipt.v1.json`
