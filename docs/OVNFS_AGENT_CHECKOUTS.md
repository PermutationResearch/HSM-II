# Agent checkouts with ovnfs

Adopted 2026-11-08 by the owner for agent build sessions (Claude Code, Codex) in this shared checkout. Each
session works in its own copy-on-write checkout. Its work reaches the real tree only through a reviewed `diff` and
a three-way `apply`. Evidence: the spike report `claudedocs/2026-11-08-ovnfs-spike.md` (round 3 covers this
repository).

ovnfs isolates files, not processes. It is not a sandbox: a process in a checkout can still read and write any
absolute path. It replaces none of the repo's other rules.

## Install

Pinned to v0.2.6 (`stencil-hq/ovnfs`, MIT), installed at `~/.local/bin/ovnfs`. Update deliberately: download the
release archive, check it against the release's `ovnfs_<ver>_checksums.txt`, rerun the round-trip below, then
`ovnfs restart`. Do not use `ovnfs update` or `curl | sh`.

Defaults: state in `~/.local/state/ovnfs`, checkouts under `~/checkouts/<name>`. Keep the state path short: a
state directory whose `admin.sock` path exceeds 104 bytes kills the daemon at start.

## Session workflow

1. **Open** from the repo root, after dependencies are installed:
   - `cd "$(ovnfs new --rev HEAD --name <session>)"` is the default: a checkout of the committed tree, for work
     that will be committed. `web/research/` and `web/market-desk/research/` are tracked (since 2026-11-22), so
     it contains them.
   - `cd "$(ovnfs new --name <session>)"` gives a working-tree checkout. Use it only when the work needs
     uncommitted files from the real tree: it inherits every other session's uncommitted edits, and
     `git commit -a` inside it commits them too.
   - Files added to the real tree after a checkout opens (for example a fresh `node_modules`) never appear in
     it. Open a new checkout instead.
2. **Work and test inside the checkout.** Tests run at the same speed as in the real tree (desk-tools 2.0–2.3 s
   vs 2.0 s).
3. **Review:** `ovnfs diff <session> -p`.
4. **Land:** `ovnfs apply <session> --dry-run`, then `ovnfs apply <session>`. Applies from several checkouts take
   turns. Exit 1 means conflict markers (`<<<<<<< folder … >>>>>>> checkout <session>`) are now in the **real**
   file. Resolve them there at once, because a marked `.mjs` breaks whatever loads it, then run `apply` again.
5. **Commit** in the real tree, staging only your own paths (root `AGENTS.md`). Alternatively, commit inside a
   `--rev HEAD` checkout and run `ovnfs apply <session> --branch <name>`.
6. **Remove:** `ovnfs rm <session>`.

## Rules

- **Rust builds:** use a worktree slot instead (`scripts/worktree-slots.sh`, root `AGENTS.md`): each slot keeps
  its own warm `target/`. In an ovnfs checkout `target/` is a built-in `cache` path, not a private build
  directory.
- **Daemon:** never `kill -9` it, and stop it only with `ovnfs stop` or `ovnfs restart`. A write about a second
  old was lost when the daemon was killed; a clean restart kept everything.
- **Beads:** `br` mutations run in the real tree only. `.beads` is `local` in checkouts: readable, but writes
  stay in the checkout and are never applied.
- **Credentials:** credential names and `secrets/` directories are `hidden` (absent). Do not weaken those rules.
- **Repo rules:** they live in `.o2/ovnfs.yml` and are frozen into each checkout when it opens.
  `ovnfs explain <path>` says which rule decided a path; `ovnfs plan .` warns about credential-looking source
  paths.

## Not yet verified

- Codex (`codex exec`, seatbelt sandbox) inside a checkout: never run.
- Long interactive sessions and file watchers over NFS.

Round-trip check before adopting a new version: open two checkouts, edit a different file in each, `diff`, apply
both, and confirm the real tree has both edits and `node --test tests/desk-tools.test.mjs` passes from
`web/market-desk` inside a checkout.
