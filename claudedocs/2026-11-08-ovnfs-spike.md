# ovnfs spike — write isolation for Claude/Codex build sessions (2026-11-08)

Question: can ovnfs give each agent session on `web/market-desk/research/` its own checkout, with work landing
through a reviewed `diff` and three-way `apply` instead of file-ownership rules?

Answer: yes for the merge workflow. Two problems must be handled before real use: a daemon crash loses writes
made in the last few seconds, and an unresolved conflict writes markers into the real file.

## Setup

- Binary: `ovnfs_0.2.6_darwin_arm64.tar.gz` from the GitHub release `stencil-hq/ovnfs` v0.2.6
  (published 2026-11-08 10:23 UTC). SHA-256 `a23f9e06…46c36` matched both the release API digest and
  `ovnfs_0.2.6_checksums.txt`. `ovnfs version`: `v0.2.6 go1.27.3 darwin/arm64`. Ad-hoc signed. Kept in the
  session scratchpad, never installed on PATH.
- Folder: an rsync copy of `web/market-desk/research/` (94 source files, 1.7 MB) in the scratchpad. The real
  folder was never opened, written or applied to. Added a fake `.env`, a fake `desk-token` and `scratch-out/`.
- Rules (`.o2/ovnfs.yml`): `hidden desk-token`, `cache scratch-out/`.
- Machine: M4 Mac, macOS 26.5 (Darwin 25.5.0), 5.0 GiB free on `/`.

## Results

| #   | Scenario                                                      | Result                                                                                                                                                                                                                                                                                                     |
| --- | ------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | Start daemon, no root                                         | Pass. No password or macOS prompt. Served NFSv3 on TCP `127.0.0.1:<port>`, not the user-only Unix socket the docs describe.                                                                                                                                                                                |
| 2   | Open two checkouts (`claude`, `codex`)                        | Pass. 0.08 s and 0.03 s; nothing copied. Byte-identical to the folder except the hidden file.                                                                                                                                                                                                              |
| 3   | Disjoint edits (edit, add, delete) in each, then `diff`       | Pass. Each diff showed only its own session's changes; the folder was untouched; `node --check` and `import()` ran from inside a checkout.                                                                                                                                                                 |
| 4   | `apply --dry-run`, then apply both                            | Pass. Dry run wrote nothing; both sets of changes landed; a repeated apply was a no-op (rc 0).                                                                                                                                                                                                             |
| 5   | Same file, different lines, both applies run at the same time | Pass. The applies took turns and the file got both edits (`merged VERTICAL_SLICE.md`).                                                                                                                                                                                                                     |
| 6   | Same file, same line                                          | Conflict as documented: `<<<<<<< folder … >>>>>>> checkout x3`, exit 1; re-applying is refused until the markers are removed. **The markers are written into the real folder file.**                                                                                                                       |
| 7   | Classes                                                       | `hidden` → absent. `local` (built-in `secret`: `.env`) → **readable in the checkout**; writes stay in the checkout and are never applied. `cache` → live folder content; the checkout's own writes are never applied. `explain` names the deciding rule and line.                                          |
| 8   | Folder edited after the checkout opened                       | The checkout kept the captured version of the source file; apply did not revert the folder edit.                                                                                                                                                                                                           |
| 9   | Not a sandbox                                                 | Confirmed: `cat <folder>/desk-token` by absolute path from inside the checkout printed the hidden file.                                                                                                                                                                                                    |
| 10  | `kill -9` daemon                                              | The mount stayed; `ls` on it hung until a 5 s alarm. After `start`, the mount worked again and earlier work survived. **A file written ~1 s before the kill was lost**, and its open path returned `Stale NFS file handle`. A file written 20 s before a kill survived. A clean `restart` kept everything. |
| 11  | Long state path                                               | The daemon mounted, then died: `admin.sock: bind: invalid argument`, because the path exceeds the 104-byte Unix socket limit. Used `~/.ovnfs-spike` instead.                                                                                                                                               |

Teardown: all checkouts removed, daemon stopped, mount gone, `~/.ovnfs-spike` deleted; no `~/checkouts`,
`~/.local/state/ovnfs` or `~/.o2` left behind.

## What it means for the desk

- **Build sessions (the paste's use #1): workable.** It replaces "don't edit the other's files" with real
  isolation, it doesn't need git (`research/` is untracked), and concurrent applies serialise correctly.
  Conditions for real use:
  - Apply only from a quiet checkout, and never `kill -9` the daemon: recent writes live in memory first.
  - Treat apply exit 1 as "the real file now has conflict markers". For a `.mjs` that the running desk loads,
    that breaks the desk until someone resolves it. Use `--dry-run` first.
  - Keep state at a short path (default `~/.local/state/ovnfs` is fine).
  - Add `hidden` rules for every credential; `local` still shows them.
- **`run_code` (use #2): no change recommended.** The child process already has no file access
  (`web/research/core/code-runner.mjs:29`), and ovnfs confines nothing on its own (scenario 9).
- **Bulk writes (use #3): untested.** It would mean pointing `RESEARCH_HOME` at a checkout; scenario 10's
  crash window applies.

## Round 2 — real agent sessions in checkouts

Setup: a scratch git repo with `web/market-desk/` (without `runtime/`, which is 2.1 GB of the 2.2 GB) and
`web/research/`, including `web/research/core/json-runtime/node_modules` (99 MB), which the research tests need.
729 tracked files. Same pinned binary and short state path; the real folders were never opened.

| #   | Scenario                                                                                            | Result                                                                                                                                                                                                                                                                                                                                                                           |
| --- | --------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 12  | Tests in folder vs checkout (`desk-tools`, `common-research`, `workspace-catalog`, two runs each)   | Same speed: desk-tools 2.0–2.3 s in the checkout vs 2.0 s in the folder; the other two 0.4–0.6 s both ways. All pass (desk-tools 7/0). The tests left the checkout clean.                                                                                                                                                                                                        |
| 13  | Dependencies added to the folder after a checkout opened                                            | **Invisible to that checkout.** `node_modules` didn't exist at open, so it was classified `source` by name, and source files added later stay out. Tests failed `ERR_MODULE_NOT_FOUND` until a fresh checkout was opened (then `cache`, live).                                                                                                                                   |
| 14  | Headless Claude Code (`claude -p`, Sonnet, edits + `node --test` + git only) in checkout `claude-s` | Pass. Added JSDoc to one file, ran the test (1/0), `git status`/`git diff` showed only its file.                                                                                                                                                                                                                                                                                 |
| 15  | Codex (`codex exec --sandbox workspace-write`) in checkout `codex-s`                                | **Not run:** the Codex account hit its usage limit until 2026-11-12. Codex's seatbelt sandbox on an NFS checkout is untested.                                                                                                                                                                                                                                                    |
| 16  | Second headless Claude session on Codex's task in `codex-s`                                         | The edit was done (comment lines only, verified in `diff -p`); its `git` calls were blocked by a local user hook (`bash-summarize.mjs`), unrelated to ovnfs. desk-tools passed 7/0 in that checkout.                                                                                                                                                                             |
| 17  | Containment                                                                                         | Each `diff` listed exactly its one file; the scratch folder stayed clean until apply. One real file (`web/research/core/tool-map.mjs`, untracked) changed during the run, at 12:47:39, after both agent sessions had exited (12:45:55, 12:46:53); neither log mentions it. The Codex desktop app was running and co-edits `web/research/`. Attributed to that, not to the spike. |
| 18  | Concurrent `apply` of both sessions                                                                 | Pass; both files landed; desk-tools 7/0 and common-research 1/0 in the folder afterwards.                                                                                                                                                                                                                                                                                        |
| 19  | `git commit` inside a checkout, then `apply --branch spike-gitc`                                    | Pass mechanically: private git dir under the state directory; branch created at the checkout's commit; the folder's checked-out branch and working tree untouched. **But** the checkout opened on a dirty tree, and `commit -a` swept the two other sessions' uncommitted edits into the branch (3 files instead of 1).                                                          |

Implications for real use, added to the list above:

- Open checkouts after dependencies are installed, or open a fresh one after `npm install`.
- On this shared tree (dozens of other sessions' dirty files), use `ovnfs new --rev HEAD` for anything that
  will be committed, or stage only your own paths; a plain checkout inherits everyone's uncommitted work.

Teardown: checkouts removed, daemon stopped, mount gone, `~/.ovnfs-spike` and both scratch copies deleted.

## Round 3 — adoption checks on the real repo (no apply)

- Installed the verified binary at `~/.local/bin/ovnfs`; added `.o2/ovnfs.yml` (`hidden secret`,
  `hidden secrets/`, `local /.beads`). Runbook: `docs/OVNFS_AGENT_CHECKOUTS.md`.
- Working-tree checkout of the whole repository: 12,318 source files (468.9 MB) opened in 0.48 s; the state
  directory grew to 8 MB; `runtime/` and `target/` are live `cache` paths.
- `git status` inside the checkout matched the real tree exactly (242 paths) once `.beads` was `local`. With
  `hidden /.beads`, the 13 tracked beads files showed as deleted, so a `commit -a` would have deleted the ledger.
  That rule was rejected for this reason.
- `desk-tools` (7/0), `common-research` (1/0) and `workspace-catalog` (1/0) passed inside the whole-repo checkout;
  `ovnfs diff` was empty afterwards.
- `br ready` fails with "authorized database is missing" both inside the checkout and in the real tree:
  `.beads/beads.db` does not exist in the real tree. This is pre-existing and not caused by ovnfs; left alone.

## Not covered

- Codex inside a checkout (usage limit until 2026-11-12), and a long interactive agent session.
- The exact length of the crash-loss window, and whether `serve --fsync` changes it over NFS (the docs say NFS
  does not forward application fsync).
- Linux (FUSE) and the Unix-socket NFS path on macOS.

Docs read: README, `docs/platforms.md`, `docs/configuration.md`, `docs/checkouts.md`, `docs/limitations.md`
(main branch, fetched 2026-11-08).
