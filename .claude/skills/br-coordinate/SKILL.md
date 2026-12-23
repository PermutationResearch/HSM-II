---
name: br-coordinate
description: Coordinate agent work in this repo's beads ledger (hsm-*). Use when asked what to work on next, what's ready, who is working on what, what other agents (codex, claude, cno) are doing, what landed recently, what's blocked or stalled, or for a standup / status / coordination brief before claiming work. Reads br scheduler, br coordination status, br blocked and br list; never mutates claims.
user-invocable: true
argument-hint: "[--pick] [--agent NAME] [--json]"
---

Run the bundled `coordinate.py` from the repo root. Its defaults target this beads ledger.
It reads `br coordination status`, `br scheduler`, `br ready`, `br blocked` and `br list`.
It prints suggested claim commands and never claims, closes or updates issues.

For "will closing these beads actually finish the epic?" use the reality check
in the `flywheel-review` skill (`flywheel.py --epic <id>`), not this brief.

## Run: the brief (primary path)

```bash
python3 .claude/skills/br-coordinate/coordinate.py --agent "$AGENT_NAME" --exclude-label company-os-auto
```

`--exclude-label company-os-auto` is the project default and matters here:
the `mcp-five-loop-proof` self-test beads close in bursts and otherwise
dominate `RECENTLY DONE` (they were 2 of the 45 closed in a 3-day window and
both of the two most recent). They are autonomy self-tests, not project work.

Sections, in order: `WORKSPACE`, `ATTENTION`, `IN FLIGHT`, `RECENTLY DONE`,
`BLOCKED`, `NEXT UP`. Runs in ~0.3s against this graph (152 nodes).

Tighter, for a quick check between tasks:

```bash
python3 .claude/skills/br-coordinate/coordinate.py --agent "$AGENT_NAME" --exclude-label company-os-auto --show 3 --limit 3
```

## Run: pick one issue

```bash
python3 .claude/skills/br-coordinate/coordinate.py --pick --agent "$AGENT_NAME"
```

Exit `0` picked, `3` nothing takeable, `127` no `br`.

## Run: machine-readable

```bash
python3 .claude/skills/br-coordinate/coordinate.py --json --exclude-label company-os-auto
```

## This workspace specifically

- Three named actors hold claims — `codex`, `claude`, `cno` — plus an
  unassigned pool. `codex` typically holds the largest share. Always pass
  `--agent` with your own name or you will be warned about your own claims.
- Long compound ids are normal: `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.3`
  is a fourth-level child. The dotted prefix is the parent chain — `br show`
  the parent when a child's context is thin.
- `no_mail_snapshot` is the default claim classification here (19 of 25 in a
  live run), not a problem. The driver suppresses the paired `inspect_mail`
  recommendation for the same reason.
- The `security` / `authentication` / `company-os` label cluster is nearly
  always occupied, so most `NEXT UP` picks in that area carry a `CAUTION`.
  That is information, not a veto — check `IN FLIGHT` for which specific
  issue the other agent holds before deciding it is a real conflict.

## Claiming, and finishing

```bash
br update <id> --claim --actor "$AGENT_NAME" --json
```

```bash
br close <id> --reason "Completed: <specific proof>" --json && br sync --flush-only
```

`br` never runs git. Stage code and `.beads` changes together yourself.

## Reading ATTENTION

Computed, not reported by `br`:

- `STALE CLAIM` — `br` classifies it `stale_candidate` / `abandoned_likely`.
- `FALSE BLOCK` — every blocker is closed but `br blocked` still lists it.
- `STALLED CHAIN` — a P0/P1 waiting on an issue whose holder has been idle
  24h+. Escalate the quiet holder rather than routing around the blocked item.

**Any comment resets `updated_at`, and both stale findings key on it.**
Annotating a stalled bead makes it read `idle 0m (fresh)` and drops it out of
`ATTENTION`. On 2026-07-31, adding three coordination notes to `6jr.11`,
`hsm-8ju` and `hsm-semantic-compaction-resume-qcu` took `ATTENTION` from 5 to
2 with nothing unblocked. A low `ATTENTION` count is not a healthy ledger —
cross-check `BLOCKED`, which is derived from edges rather than timestamps.

A live run of this repo surfaced five stalled chains, the worst being
`P0 hsm-th1.8` waiting on `hsm-semantic-compaction-resume-qcu`, held by
`codex` and idle 80h. Nothing in `br ready` or `br blocked` alone shows that.

## Second opinion from bv

`bv` scores graph centrality where `br scheduler` scores priority and
dependents. ~3s, so use it only when the top picks are close:

```bash
RUST_LOG=error bv -robot-next
```

```bash
RUST_LOG=error bv -robot-insights
```

## Gotchas

Full list in the global skill (`~/.claude/skills/br-coordinate/SKILL.md`).
The ones that bite hardest here:

- **`br` exposes `owner` only via `br show <id>`.** `coordination status` and
  `list` return `assignee` alone, so owner-held work is reported `unassigned`
  — i.e. free. Here that hides `cno`'s `hsm-nanocodex-bindings-e5n` and
  `hsm-nanocodex-web-search-verticals-aua`. The driver backfills owner and
  marks those rows `o` / `(owner=cno)`; `--no-resolve-owner` skips it.
- **`dependent_count` counts closed dependents.** `hsm-nanocodex-embeddable-agent-core-9nj`
  ranks #1 on `unblocks 10` while 7 nanocodex children are already closed and
  only two remain — both owner-held by cno. A high `unblocks` on an epic here
  is history, not leverage.
- **`br list --sort` does not sort.** `--sort updated -r` returns the oldest
  closed issues. The driver sorts on `closed_at` in Python; so should you.
- **`br blocked` emits duplicate rows** for one id with different
  `blocked_by` sets — collapse by id and union.
- **JSON envelopes differ**: `br ready` / `br blocked` return a bare array,
  `br list` returns `{"issues": [...]}`, and `br show <id> --json` returns a
  one-element array rather than an object.
- **`bv` prints `bd ...` commands.** `bd` was the old Go binary; use `br`.
- **Errors are multi-line JSON on stderr** — the message is at
  `.error.message`, not on line 1.
- **Always `RUST_LOG=error`**, or dependency logs bury the real error.

## Troubleshooting

| Symptom                                                   | Cause and fix                                                                        |
| --------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| `NOT_INITIALIZED` on every source line                    | Not in the workspace. Run from the repo root; `br where` to confirm.                 |
| Exit 2 with a `DEGRADED` block                            | One source failed, rest rendered. The `!` line names the command and `br`'s message. |
| `RECENTLY DONE` is all `MCP five-loop crash-resume proof` | You dropped `--exclude-label company-os-auto`.                                       |
| `--pick` exits 3                                          | Everything scored is claimed. Check `ATTENTION` for a reclaimable stale claim.       |
| Every pick has a `CAUTION`                                | Expected in the security cluster; see "This workspace specifically".                 |
