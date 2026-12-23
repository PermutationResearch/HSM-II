# flywheel

The issue ledger, its ranking and its evidence gates, in one Blood program. It
does the jobs we used `br`, `bv`, `scripts/br-governed.mjs`,
`scripts/beads-verification-gates.mjs` and `scripts/bead-cite.mjs` for.

It was written from our own ledger files, from what our scripts call, and from
what the installed tools print. No `br` or `bv` source was read or decompiled.

    blood build -o flywheel
    ./flywheel --help

## How it works

- `.beads/issues.jsonl` is the only copy. There is no database, so nothing can
  get out of step and there is nothing to sync.
- A change takes a lock, reads the file, checks the rules, and replaces the file
  in one step. Lines it did not change are written back byte for byte. An issue
  holding fields this version does not know can be read but not edited.
- `.beads/gates.jsonl` holds gate results. A result counts until the issue's
  status next changes.
- `.beads/policy.yaml` says which gates a status change needs. A policy that
  cannot be read refuses every command.
- The rules of the old wrapper always apply: name the issue you change, no loops
  of blockers, no closed blockers, and `--if-revision` for guarded writes.

The ledger is the nearest `.beads` folder, or `$BEADS_DIR`. In a Git worktree
that is the worktree's own copy, so set `BEADS_DIR` to use the main one.

`flywheel gate import FILE` brings over `br`'s gate results, once, from a JSON
array of `gate_result_history` rows, each with the issue's `current_revision`.
`history.sql` prints that array.

## What to do next

    flywheel next              the best thing to start, and why
    flywheel triage            everything that matters, ranked
    flywheel plan              ready work in tracks that do not touch
    flywheel verify --help     checks that record a gate result

The score is half priority, four tenths how much waits for the issue (full
marks at ten), and a tenth age (full marks at ninety days).

## Standing in for `br` and `bv`

Scripts can keep calling the old names. `bash tools/install.sh --old-names` puts
two small files in place of `br` and `bv`; `--undo` puts the real ones back,
which stay next to them as `br-original` and `bv-original`. Old `bv` options
such as `--robot-triage` are translated, and every report and export the Console
and our scripts call is answered here. The formulas are our own, so rankings,
forecasts and suggestions differ from `bv`'s. This ledger has no sprints.

## Tests

    blood test
    blood build -o flywheel && node --test cli.test.mjs
