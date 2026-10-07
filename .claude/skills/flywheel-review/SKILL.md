---
name: flywheel-review
description: Produce a real status update on br/bv flywheel work — where the project stands, what the last few beads actually did, and where it is heading. Use when asked for a status update, situation report, standup, orientation, or "catch me up"; what landed or shipped recently; what the recent beads did; where the project is at or where it is going; or to re-orient on a beads-tracked codebase after time away. Also runs a reality check on one epic: "reality check <epic>", "will closing these beads finish the epic", "are we actually converging", "is the swarm drifting". Reads the beads ledger and the code, mutates nothing.
---

# Flywheel review

Answers "what is this project actually doing, where does it stand, and where is
it going" for any repo whose work is tracked in a beads (`br`/`bv`) ledger.

Two steps, both required. `flywheel.py` collects the ledger evidence; **you**
read the code it points at and write the conclusion. The script deliberately
does not summarize — a briefing built only from bead prose reports what the
swarm *claimed*, which in this ledger is not always what the code does.

All paths below are relative to the repo root. The driver is portable: run it
from any repo with a `.beads/` directory.

Safe to run mid-swarm: every `br`/`bv`/`git` call is a query, and no issue data
is written — verified by md5 on `.beads/issues.jsonl` across a run. (`beads.db`
gets its mtime bumped by SQLite on read; its size and contents do not change.)

## Step 1 — collect the evidence

```bash
python3 .claude/skills/flywheel-review/flywheel.py --last 10
```

Takes ~3s on a 150-bead ledger. Prints a markdown briefing in five sections:

1. **Where it stands** — open/in-progress/blocked/ready counts, 7d and 30d
   velocity, weekly close trend, dependency-graph health, claim staleness,
   uncommitted working-tree size.
2. **What just landed** — the last N closed beads with their closing comment,
   which is the actual decision record.
3. **In flight** — every in-progress claim with its latest note.
4. **Where this is going** — epics with child progress and stated acceptance,
   highest-graph-impact picks, ready queue, blocked chain.
5. **Code to read** — source paths cited in the beads, uncommitted work by
   area, source hotspots.

Useful flags — each verified:

```bash
python3 .claude/skills/flywheel-review/flywheel.py --last 20 --since 2w
python3 .claude/skills/flywheel-review/flywheel.py --json
python3 .claude/skills/flywheel-review/flywheel.py --dir /path/to/other/repo
```

`--since` takes bv's relative syntax (`7d`, `2w`, `1m`) and controls only the
commit-correlation window. `--json` emits the raw evidence bundle with the same
keys. `--fanout-max` (default 3) tunes the broadcast-commit filter described
under Gotchas.

Run it from another repo by absolute path — it resolves `.beads/` upward from
`--dir`, defaulting to cwd:

```bash
cd /Users/cno/mcp-agent-mail && python3 /Users/cno/hyper-stigmergic-morphogenesisII/.claude/skills/flywheel-review/flywheel.py --last 3
```

## Step 2 — read the code, then write the update

Section 5 exists because the briefing is not yet an answer. Before concluding:

- **Read the cited source files.** Bead comments cite real paths
  (`src/company_os/bead_outbox.rs`, `crates/company-os-core/src/task_admission.rs`).
  Open them and confirm the change described actually exists.
- **Check the working tree, not just git log.** In an active swarm the ledger
  runs far ahead of commits. When this skill was written, this repo had 61 beads
  created and 15 closed in 24 hours against **1 commit**, with 205 uncommitted
  files. Reading `git log` alone would have shown you almost nothing.
- **Pull the full record for anything decisive:**

```bash
br show hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.3.3
br comments hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.3.3 --json
```

Then write the update: what the project is building, what shipped since last
time, what is stuck and why, what happens next. Anchor every claim to a bead ID
or a file you read. Where the ledger and the code disagree, say so — that gap is
the most valuable thing in the report.

For "what should I claim next" rather than "where are we", use the
`br-coordinate` skill instead; this one never touches claims.

## Reality check — one epic

Asks one question: **if every open child of this epic closes as written, is
the epic's goal met?** A busy ledger can close beads all week and still miss
the goal, because nobody owns the criterion that fell between two beads. This
check catches that drift. It is the flywheel guide's "reality check" prompt,
grounded in the ledger. Run it before a swarm starts on an epic, when work looks
busy but the goal isn't closing, and before closing the epic.

```bash
python3 .claude/skills/flywheel-review/flywheel.py --epic <epic-id>
```

The output contains:
- the epic's goal;
- its acceptance criteria, numbered `C1..Cn` (taken from the field, or from an
  `## Acceptance Criteria` section in the description);
- linked plan files;
- every descendant, open and closed, with its own acceptance criteria and its
  latest note.

`--json` emits the same bundle.

The script does not judge coverage. You do, in four steps:

1. **Map each criterion to children.** For each `Cn`, name the open or closed
   children whose acceptance criteria would make it true. A criterion covered
   only by a closed child counts only if that child's closing note shows the
   evidence. A criterion that names a verification step (a test, a gate, a
   record), and that no child's acceptance criteria require, is uncovered.
2. **Map each open child back.** List any open child that no criterion needs.
   These are scope-creep candidates, not errors. They may be legitimate
   preconditions; say which.
3. **Read the plan, when one is linked.** For a plan with stable item ids, run
   `node scripts/beads-verification-gates.mjs transfer <epic> --plan <path> --report-only`
   (add `--item-pattern` when the plan names items by id). Its uncovered items
   are evidence for step 1.
4. **Write the verdict** in this shape:

```text
Reality check: <epic-id> — <closes the gap | does not close the gap>
Uncovered criteria:  Cn <why>, ...            (or: none)
Scope-creep candidates: <child> <why>, ...    (or: none)
Missing work, as proposed beads:
  - <title> — covers Cn — <one-line acceptance>
```

**Read-only.** Proposed beads stay proposals in your answer. Create one only
after the operator approves it, through `node scripts/br-governed.mjs create`.
Do not comment on the epic to record the check; a comment resets `updated_at`
and hides staleness (see `br-coordinate`). If the epic has no acceptance
criteria, the verdict is "cannot be checked". Say so, and propose criteria
rather than guessing.

## Gotchas

Each of these was hit while building this skill.

- **bv commit correlation is mostly false.** bv links a bead to any commit that
  touched its line in `.beads/issues.jsonl`, so one ledger-sync commit claims
  every bead that moved that day. Here, commit `53775c8e` correlated to **132
  beads** while touching only `.beads/issues.jsonl` and two skill files. The
  driver drops any commit fanning out past `--fanout-max` and lists what it
  dropped under "Ignored: broadcast commits". Do not trust raw
  `bv --robot-history` attribution.
- **`close_reason` is often a pointer, not a reason.** Several beads close with
  "Resolved; see closing comment for the decision taken." The real architectural
  record is the last entry from `br comments <id> --json`. The driver fetches it.
- **Bead `notes` are append logs and go stale.** Closed bead
  `...tbh.1.2.5.6` still leads with "NOT STARTED — active collision, deliberately
  left alone" while its closing comment proves all five acceptance clauses. Read
  the closing comment, not the top of notes.
- **`bv --robot-triage` and `--robot-plan` nest their payload.** The real object
  is under the `triage` / `plan` key; reading top-level `quick_ref` or `summary`
  returns `null`.
- **bv's own docs give a `--history-since` example that errors.**
  `bv --robot-help` shows `--history-since '30 days ago'`, which fails with
  `invalid time format`. It wants `7d`, `2w`, `1m`, or an ISO date.
- **`--history-since` filters commits, not beads.** It still returns a history
  entry for all 152 beads; most have an empty `events` array. Filter on
  non-empty `events`.
- **br's JSON envelopes are inconsistent.** `br list --format json` returns
  `{"issues": [...], "total": n}`; `br ready`, `br blocked`, `br epic status`,
  `br comments` and `br show` with `--json` all return a bare list.
- **`br list --sort updated_at --reverse` does not order closed beads by close
  time.** It returned a bead closed 16 days before the newest one. The driver
  pulls all closed beads and sorts on `closed_at` itself.
- **Timestamp precision varies.** This ledger emits 6 fractional digits;
  `mcp-agent-mail` emits 9 (nanoseconds), which `datetime.fromisoformat` rejects
  before Python 3.11 — every date silently rendered as `?` until normalized.
- **Auto-generated beads distort triage.** Two `mcp-five-loop-proof` /
  `company-os-auto` beads sat at P0 on top of `br ready` with no deliverable.
  If the ready queue looks strange, check labels before believing priority.
- **bv and br disagree on totals** (152 vs 151) — bv counts the tombstone. Not a
  bug; don't reconcile them.
- **`timeout` does not exist on macOS.** Don't wrap these commands in it; the
  driver uses Python's own subprocess timeout.

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `No .beads workspace found at or above <path>` (exit 2) | Not a beads repo. Pass `--dir` pointing at one, or run from inside it. |
| `br is not on PATH` (exit 2) | `br` lives at `~/.local/bin/br`. Add it to PATH. |
| A "Collection warnings" section appears | One `br`/`bv` query failed; the rest of the briefing is still valid. The warning shows the exact command and its first error line. |
| Velocity, graph health and hotspots all missing | `bv` is not installed. `br` sections still work. |
| Section 5 lists no cited paths | The beads cite no paths that exist on disk, or work is documented only in prose. Fall back to "Uncommitted work by area". |
