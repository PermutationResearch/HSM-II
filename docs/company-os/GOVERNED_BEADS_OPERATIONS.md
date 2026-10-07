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
