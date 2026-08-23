# Private corpus quality baseline — 2026-08-23

This baseline contains aggregate-only measurements from the private redacted
Codex/Claude index. It includes no conversation text, titles, commands, paths,
raw identifiers, or credentials. The private source report remains mode 0600
outside the repository.

## Coverage

| Metric | Total |
| --- | ---: |
| Conversations | 4,259 |
| Normalized events | 414,784 |
| Searchable documents | 458,282 |
| Tool calls | 156,951 |
| Tool results | 156,929 |

| Source | Conversations | Documents | Tool calls | Calls/conversation |
| --- | ---: | ---: | ---: | ---: |
| Claude Code | 3,638 | 129,091 | 38,960 | 10.709 |
| Codex | 621 | 329,191 | 117,991 | 190.002 |

The call-density difference is not an efficiency verdict. The provider
adapters represent sessions and tool events differently, and Codex sessions in
this snapshot are much longer. Compare task-matched outcomes before changing
routing or prompts.

## Lexical quality candidates

Counts are distinct conversations whose redacted text windows matched the
reviewed failure/correction patterns. A conversation may match more than one
class.

| Candidate class | Claude Code | Codex | Total |
| --- | ---: | ---: | ---: |
| Incorrect assumption/correction | 340 | 503 | 843 |
| Network or service failure | 108 | 377 | 485 |
| Missing dependency or file | 121 | 300 | 421 |
| Permission or authority failure | 59 | 245 | 304 |
| Build or test failure | 124 | 159 | 283 |
| Resource exhaustion | 52 | 152 | 204 |

These counts select material for review and eval design; they do not prove that
the agent caused, mishandled, or recovered from the failure.

## Operational signals

- Both corpora are tool-heavy, but tool names and event granularity are
  provider-specific. `Bash` dominates Claude Code and `exec` dominates Codex;
  this is an adapter fact, not a quality ranking.
- Consecutive same-tool-call counts are available in the private report for
  retry investigation. They include legitimate repeated inspections and must
  not be labeled waste without trace review.
- Session duration is available, but Claude Code source timestamps often span
  sub-second normalized records while Codex retains long-running sessions.
  Cross-provider duration ranking is therefore unsupported.

## Missing evidence

The current index cannot measure:

- cost or token spend;
- project attention, because workspace identity and home paths are redacted;
- missing-context causality;
- success quality or user preference without reviewed outcome labels;
- exact reconstruction of the missing normalized JSONL.

Use the baseline to choose focused trace samples, held-out evals, and routing
experiments. Do not use it to fine-tune directly or declare one harness better.
