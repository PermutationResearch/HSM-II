# Governed Beads operations

Beads is the operational work ledger. Reading it is diagnostic; changing it is
a governed mutation that must preserve the shared JSONL/database anchor and
closure evidence.

## Read without mutation

Use raw `br` only for reads, and suppress automatic import/flush when the goal
is inspection:

```bash
br show <bead-id> --json --no-auto-import --no-auto-flush
br list --json --no-auto-import --no-auto-flush
br ready --json --no-auto-import --no-auto-flush
br comments <bead-id> list --json --no-auto-import --no-auto-flush
```

Do not add `--allow-stale` to make contradictory ledger state appear usable.
Diagnose or repair the divergence instead.

## Mutate through the governed wrapper

All creates, updates, comments, dependency changes, closes, reopens, labels,
deferrals, and deletes go through:

```bash
node scripts/br-governed.mjs <br arguments>
```

Always name the target bead explicitly. The wrapper refuses last-touched
fallbacks, explicit database switching, closed blocking dependencies, new
cycles, and concurrent governed mutation. It refreshes the merge anchor only
after the ledger is converged.

### Guard a write against concurrent edits

br has no version tokens, so the wrapper uses a content fingerprint instead
(`scripts/lib/bead-fingerprint.mjs`, revision field set: wording, status,
assignment, labels, dependency edges, and comment count; no timestamps). Pass
the fingerprint you read to refuse the write if the Bead changed since:

```bash
node scripts/br-governed.mjs update <bead-id> --claim --if-revision <sha256>
```

The target Bead must come right after the command (`update <id>`,
`comments add <id>`). A mismatch, including a Bead that no longer exists, exits
5 and writes a `hsm.br_governed.revision_conflict.v1` JSON line to stderr; the
write never reaches br. Re-read and decide. `--unconditional` states that a
write knowingly skips the guard; the two flags are mutually exclusive.

The Company OS Beads outbox worker always guards its claims and closes this
way. A conflict settles the operation as `stale_claim`. The worker also
predicts the exact post-write fingerprint, and settles `applied` only when the
readback matches it.

### Cite the Bead version a lesson or verdict came from

```bash
node scripts/bead-cite.mjs cite <bead-id>      # → bead:<id>@<12 hex>
node scripts/bead-cite.mjs check [files…]       # default tasks/lessons.md
```

Citations use the narrower citation field set (title, description, design,
acceptance criteria, type, status, close reason), so comments and reassignment
do not invalidate them. `check` reads the main checkout's ledger even from a
worktree. `beads-verification-gates.mjs` prefixes every recorded gate note with
the citation of the Bead it judged, and `agent-red-squigglies.sh` warns about
stale or missing citations in changed Markdown.

Use the dedicated repair when the database and JSONL need a governed anchor
refresh:

```bash
node scripts/br-governed.mjs repair
```

Repair preserves closed historical prerequisites; it is not permission to
rewrite task history.

## Audit plan-to-Beads transfer

When an epic is filed from a plan document, check the translation in both
directions before implementation starts and again before the epic closes:

```bash
node scripts/beads-verification-gates.mjs transfer <epic-id> --plan docs/plans/<plan>.md
```

- Plan items are the plan's level-2 and level-3 headings by default
  (`--levels 2,3`). For plans that name work with stable ids, pass
  `--item-pattern 'G\d+[a-z]?'`; the id in a child Bead's title then counts as
  coverage. `--exclude '^(tracking|risks)$'` drops non-work sections.
- A child Bead anchors to an item with `Plan: docs/plans/<plan>.md#<item>` in
  its description or acceptance criteria. Citing only the plan path is not an
  anchor. A Bead that is deliberately outside the plan says
  `Plan-addition: <reason>`.
- The audit fails on plan items with no Bead, child Beads with no anchor, and
  anchors to items the plan no longer has. It is read-only; `--record` reports
  gate `plan_transfer` on the epic, and `--report-only` exits 0.

## Close with evidence

Before closure:

1. Read the bead's acceptance criteria and dependencies.
2. Run only the checks relevant to the affected layers.
3. Record required suite, review, capacity, drift, or claim-integrity evidence
   with `scripts/beads-verification-gates.mjs`.
4. Re-read the bead and latest gate verdicts.
5. Close the explicit bead through `br-governed.mjs` with an accurate reason.

Do not use force or bypass flags merely to turn a red gate green. A failing
check remains failing evidence until the underlying condition changes.

For corrected doctor/ranking diagnostics, use:

```bash
node scripts/verify-beads-ranking-consistency.mjs
```
