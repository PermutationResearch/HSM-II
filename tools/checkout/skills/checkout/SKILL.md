---
name: checkout
description: Work on a private copy of a folder or repository with `checkout`, and hand the changes back. Use before editing files another person or agent may be working in, for risky or parallel changes, to compare with a clean baseline, or to run a command without leaving traces.
---

# checkout

`checkout new [DIR]` opens a private, instant copy of a folder, with its ignored
build folders and without its secrets. Work there; the folder is not touched
until you apply.

## The loop

    checkout new . --name fix-dates       prints the path to work in
    checkout diff fix-dates --stat        what changed
    checkout diff fix-dates -p            the changed lines
    checkout apply fix-dates --dry-run    what would be written
    checkout apply fix-dates              merge it into the folder
    checkout rm fix-dates

`apply` exits 1 when both sides changed something. It writes what merges and
puts conflict markers in the folder's files; resolve them there, then run
`checkout apply fix-dates` again. `--atomic` writes nothing unless all of it
merges, and puts the markers in the checkout.

## Remember and compare

    checkout snap fix-dates -m "tests pass"    prints a snapshot number
    checkout diff fix-dates --since 1          what changed after it
    checkout new --from 1                      try another way from there
    checkout new --base fix-dates              the untouched start, to compare

## Commits

Commit in the checkout as usual. `checkout apply NAME --branch B` puts the
commits on a branch of the folder's repository; `checkout land NAME` puts them on
the branch checked out there. The folder also has a remote `ovnfs/NAME` to
`git fetch`.

## Looking around

    checkout ls                                which checkouts there are
    checkout source                            the folder of the one you are in
    checkout grep PATTERN NAME --glob '*.rs'
    checkout glob '**/*.md' NAME
    checkout mount @all DIR                    every checkout under one folder
    checkout bench                             how fast a mount is beside the disk

## Elsewhere and throwaway

    checkout run -- npm test                   in a checkout deleted afterwards
    checkout run --on HOST -- make             the same on another machine
    checkout send fix-dates HOST               then pull and push

## Rules

- Do not use `rm --force` or `prune --force` on work you did not make.
- `--json` answers in JSON; use it where you parse the answer.
