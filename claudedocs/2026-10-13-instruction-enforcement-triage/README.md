# Instruction enforcement triage — 2026-10-13

Question: which agent instructions in this repo depend on the agent reading prose, and which could instead fail a commit or block a command with an actionable message?

Scope: the 10 tracked `AGENTS.md` files (70 rules) and `tasks/lessons.md` (114 rules). That is 184 rules in total. The user-global `~/.claude/CLAUDE.md`, the memory files, and the 412 `SKILL.md` files were out of scope.

Status: **read-only triage. No hook, script, or instruction file was changed.**

## Classes

| Class | Meaning | AGENTS.md | lessons.md | Total |
|---|---|---|---|---|
| A | Diff-checkable: a pre-commit/pre-push check or a regression test can detect a violation | 17 | 34 | 51 |
| B | Command-checkable: a `trauma_guard` regex or a Claude Code hook can block or flag it when it happens | 8 | 11 | 19 |
| C | Judgment: keep as short prose | 28 | 44 | 72 |
| D | Not a rule: a map, a pointer, an incident narrative, a duplicate, or obsolete | 17 | 25 | 42 |

For `lessons.md`, "A" mostly means "a regression test". About half of those tests already exist (cited in the appendix), so the prose only repeats what the test enforces.

## What enforces anything today

- **git pre-commit / pre-push.** 11 generic hooks: yaml, toml, json, ruff, shellcheck, gitleaks, rustfmt `--check`, oxlint, and similar. Pre-push adds `tsc` and an optional `cargo check`. **None of them encodes a rule specific to this repo.**
- **Claude `PreToolUse` → `trauma_guard`.** It denies Bash commands that match a regex in `.cass/traumas.jsonl`, and **there is one rule**: no `git checkout --`, `git restore`, `git reset --hard`, or `git clean -f`. Adding a command-level block costs one JSONL line. The cheapest lever in the repo is unused.
- **`scripts/agent-bin/git`** (correction, found after the reviewers finished). An agent git wrapper that already refuses `commit --no-verify`/`-n`, `push --no-verify`/`--force`, and changes to `core.hooksPath`. **It is not on PATH in Claude Code sessions** (`command -v git` → `/usr/bin/git`), so here it enforces nothing. Putting it on PATH for agent sessions would cover the `--no-verify` block proposed under P1 below.
- **`scripts/agent-red-squigglies.sh`.** Its header says it was "Designed for PostToolUse hooks", **but no hook calls it**. `AGENTS.md:77` tells agents to run it by hand. (Correction to my earlier inventory: it checks `.beads` ledger health after a change; it does not detect raw `br` commands.)

## Measured: does the prose hold?

Source: 326 Claude Code session transcripts for this repo, 2026-07-07 → 2026-10-13, 48,666 Bash calls. Heredoc bodies and quoted strings were removed before matching. The probes are in `probes/`. They are regex-based and cover only Claude Code sessions, not Codex or OMP.

| Rule (prose location) | Rule dated | Violations after the rule existed |
|---|---|---|
| Raw `br` is read-only; use `br-governed.mjs` (`AGENTS.md:95`) | 2026-08-02 | **212 calls in 40 sessions** |
| Stage only your own files, never broadly (`AGENTS.md:102,109`) | 2026-09-05 | 52 `git add -A/./-u` in 22 sessions. **7 were in the shared checkout**; 45 were in private worktrees, where the rule does not apply |
| Never whole-file `rustfmt` a shared dirty file (`lessons.md:1029`) | 2026-09-16 | 153 non-`--check` rustfmt/`cargo fmt` calls in 32 sessions. Mostly ambiguous: many target files the agent wrote itself |
| Never `--no-verify` (`AGENTS.md:54`, global CLAUDE.md) | 2026-10-07 | **20 calls in 6 sessions, all in worktrees.** See below |
| No bare `pre-commit run` (`AGENTS.md:53`) | 2026-10-07 | 0. The rule may simply not have been tested yet |

### Why `--no-verify` persisted: the instructions themselves were the cause

The agents' own stated reasons were "The hook is advisory (it always exits 0)… to avoid a cold clippy build" and "the documented fix is `--no-verify` in worktrees". There are three causes:

1. **`core.hooksPath` is the relative path `.githooks`, so every worktree runs the hook from its own branch.** `origin/main` has the new blocking hook, where Clippy is opt-in. **20 of the 35 worktrees still run the old hook**, which always runs Clippy and always exits 0. That includes this checkout's HEAD on `feat/durable-chat-summary-memory`. Of the rest, 8 run the new hook and 7 have none.
2. **A memory note tells agents to do it.** `memory/reference_precommit_clippy_worktree_disk_bomb.md:16` says "In a worktree, commit with `git commit --no-verify`." `memory/project_infra_review_p0_fix_branch_2026_09_24.md:43` says the same. These contradict `AGENTS.md:54`, and in practice the memory note won.
3. Given those two facts, skipping the hook was a reasonable choice: it gave advice only and it filled the disk.

A `trauma_guard` block on `--no-verify` added today would stop commits in 20 worktrees while leaving the cause in place. Fix the hook distribution first.

## Instructions that contradict a mechanism or are stale

These are the most valuable fixes, because the hook or tool output wins over the prose every time.

| Where | Contradiction | Fix |
|---|---|---|
| `scripts/hooks/rustfmt-staged.sh:27-28` | The hook's failure message says "Fix this file only: `rustfmt … --emit stdout < f > f.fmt && mv f.fmt f`", which is a whole-file rewrite. `lessons.md:1029` forbids exactly that on a shared dirty file. | Change the message to: check `git show HEAD:<file>` first; if HEAD is clean, hand-format only your hunks. |
| Hook distribution (above) | The old hook in 20 worktrees, plus the memory notes, encourage `--no-verify`. | Install one dispatcher hook in the git common dir (`$(git rev-parse --git-common-dir)/hooks`), which is shared by all worktrees and not part of any branch. When `scripts/check-before-commit.sh` is missing, it should print "branch predates local checks; merge origin/main" instead of running Clippy. Then rewrite the two memory notes. |
| `lessons.md:716-727` | Cites a 24 GiB floor and `HSM_CARGO_ALLOW_LOW_DISK_TEST=1`. `scripts/cargo-reliable.sh:62` uses 1.5 GiB (`HSM_CARGO_MIN_FREE_KIB`), and the env var does not exist. The wrapper already enforces the real rule. | Delete the prose. |
| `web/company-console/AGENTS.md:7-9` | Tells agents to read `node_modules/next/dist/docs`. A memory note says Read is denied on `node_modules`. | Allow that path, or point to an extracted copy. |
| `AGENTS.md:51-52` | Tells agents to run `check-before-commit.sh` / `check-before-push.sh`, which the git hooks already run. It also states an unmeasured "about 2 s". | Delete. |

## Proposed changes, ranked by measured violation × low false-positive risk

The rule column says where each prose rule lives. Each proposal comes from a reviewer, and the probe result is quoted from it unless I marked it as run myself.

### P0 — remove the contradictions (table above)

**Done 2026-10-13 on `fix/instruction-enforcement-p0` @ `c3c25863` (unpushed).** It adds the hook dispatcher and its installer, makes the rustfmt advice depend on HEAD's copy, removes the stale lesson, and folds `AGENTS.md:51-52` into one line. Both regression tests were seen red without the fix. The two memory notes are rewritten. Still open: **the user runs `bash scripts/install-git-hook-dispatch.sh`** (agents must not change `core.hooksPath`), and decides on the `node_modules` Read deny in the global `~/.claude/settings.json`.

The hook dispatcher, the rustfmt message, the stale lesson, and the memory notes. Until these are fixed, adding blocks only fights the repo's own advice.

### P1 — `trauma_guard` lines (one JSONL line each, plus one small code change)

| Block | Pattern (Python `re`, case-insensitive) | FP risk | Evidence |
|---|---|---|---|
| Raw `br` mutation | `(^\|[;&\|(]\s*\|\s)br\s+(close\|reopen\|update\|delete\|defer\|undefer\|create\|dep\s+(add\|remove)\|comments\s+add\|label\s+(add\|remove))\b`. Before adding `epic`, `gate`, `sync` or `init`, check whether they mutate; derive the list from `isMutation` in `scripts/br-governed.mjs`. | low | I tested it on 7 commands: it blocks `br close`, `cd x && br update`, and `br comments add`; it allows `br-governed.mjs close`, `br show`, and `br ready`. 212 post-rule violations. |
| Broad staging in the shared checkout | `\bgit\s+add\s+(?:-[A-Za-z]*\s+)*(-A\|--all\|-u\|--update\|\.)(\s\|$)` and `git commit -a` | med, unless scoped | 7 of 52 hits were in the shared checkout. **This needs one code change: an optional `"cwd"` scope field in `trauma_guard.py`**, matched against the hook input's `cwd`, so worktrees are exempt. |
| `git stash` (extends the existing rule) | add `stash(?!\s+(list\|show))` | med; same cwd scoping | 16 calls historically. |
| Bare `pre-commit run` | `(^\|[;&\|(]\s*)(?:\S+=\S+\s+)*pre-commit\s+run\b(?![^;&\|\n]*--files)` | low | 0 violations so far. It is cheap, but the evidence for it is thin. |
| `--no-verify` | `\bgit\b[^'"\n;&\|]*\s--no-verify\b` | low-med | **Add only after P0.** It does not catch scripts that call git directly (`claudedocs/src-line-review/finalize_pass.py:66`). |
| Restarting the desktop app to get CDP | `\b(pkill\|killall)\b[^;&\|]*(Codex\|ChatGPT\|com\.openai)\|HSM_CODEX_FORCE_RESTART=1` (`lessons.md:228`) | low | Does not fire on the current tree. |

The existing `trauma_guard` limitation also applies to every new line: it matches anywhere in the command string, including commit-message text. The existing rule has the same exposure.

Not recommended as blocks: raw `cargo` (`src/AGENTS.md:12`), because it blocks legitimate use in `anti-rust-slop/` and worktrees. Also whole-file `rustfmt`, which is mostly legitimate on files the agent wrote itself; the hook-message fix is the better lever. And the preflight template (`AGENTS.md:121`), because a check cannot tell when a task is trivial.

### P1 — wire the check that already exists

Add a Claude `PostToolUse` hook (`Edit|Write|MultiEdit`) that runs `scripts/agent-red-squigglies.sh` with `AGENT_RED_SQUIGGLES_CHANGED_FILES` set to the edited path only. Otherwise it reports other sessions' dirty files. Run it non-strict in `check-before-push.sh` too. After that, delete `AGENTS.md:77`. The script's runtime per edit has not been measured.

### P2 — pre-commit diff checks (each was probed and passes the current tree unless noted)

| Check | Rule | Probe |
|---|---|---|
| New migration prefix must be greater than the highest on `origin/main`, with no duplicates | `AGENTS.md:108` (there was a past duplicate, `20261001100000`) | 495 migrations, 0 duplicates today. |
| A `mod x;` must have `x.rs` or `x/mod.rs` staged or present, with `#[path]` resolved | `AGENTS.md:107` | A naive scan flagged 29 of 1,135, all `#[path]` false positives, so it must resolve `#[path]` first. |
| `anti-rust-slop`: `sync-skill-assets.mjs --check`; a grep against nightly/`rustc_private`; a grep against wholesale Clippy groups | `anti-rust-slop/AGENTS.md:3,4,6` | All pass (the sync check was run: "8 canonical files"). |
| Commit-time hooks must not compile, run full suites, or auto-fix (scan `.pre-commit-config.yaml`) | `AGENTS.md:55` | Passes. |
| No CDN `<script src>` in the console | `web/AGENTS.md:16` | **2 existing hits**: `app/components/ui/pdf-viewer.tsx:171,175` (unpkg pdfjs). Fix them or allowlist them. |
| Staging `.bv/baseline.json` requires `HSM_BASELINE_UPDATE=1` | `AGENTS.md:98` | Not run. |
| `git diff --cached --check` scoped to `skills/codex-loop/` | `skills/codex-loop/AGENTS.md:8` | Passes. |
| Pre-push: a diff that weakens a hook (removed `- id:`, added `exclude:`, removed `exit 1`) requires a `Hook-Change:` trailer | `AGENTS.md:54` | Not run. |
| `set -o pipefail` in `scripts/*.sh`, or a `# pipefail-exempt:` comment | `lessons.md:125` | 11 scripts lack it, including `check-before-commit.sh` and `check-before-push.sh`. |

### P3 — run tests that exist but sit in no gate

Add these to `check-before-push.sh`, each triggered by the paths it covers: `scripts/company-os-supervision.test.mjs` (`lessons.md:439`), `scripts/runtime-inventory-contract.mjs` (`lessons.md:104`), `scripts/company-os-provider-broker.test.sh` (`lessons.md:979,1251`), `scripts/company-os-oauth-contract-tests.py` (`lessons.md:867`), and the `anti-rust-slop` node-only release steps (`anti-rust-slop/AGENTS.md:8`). The runtime cost of each is unmeasured.

### P4 — delete or shorten prose

- **42 D rows.** Incident narratives (for example `lessons.md:57,705,897,914,925,1095,1204`), duplicates (`lessons.md:22≡153`, `30≡139`, `31≡65`, `25-28` ≈ `AGENTS.md` Working Defaults), and maps or pointers that belong in docs. `services/claude-harness/.memoire/AGENTS.md` is a byte-identical copy of `.memoire/AGENTS.md`, and both are a design tool's role catalog, not repo rules.
- **Rules already enforced by a test or by code.** Their prose can be deleted once the test is in a gate (the "Delete prose after" column in the appendix).
- What remains should be the C rules: about 72 one-liners about evidence, scope and judgment. That is the part a hook cannot replace.

## Caveats

- The classifications come from four Sonnet reviewers. I checked these claims myself: the rustfmt hook message, the cargo-reliable floor, the `br` regex, the `trauma_guard` contents, the red-squigglies wiring, the hook versions across worktrees, and the `--no-verify` reasons. The other rows are unverified reviewer output.
- Violation counts are regex matches over Claude Code transcripts only. The "shared checkout vs worktree" split uses the first `cd`/`-C` in each command, or the session's working directory when there is none.
- None of the proposed checks has been implemented or run as a hook. The "passes today" results are one-off greps.
- A stronger test of the original question is ablation: remove a section of prose, rerun a fixed task set through the eval harness (`docs/EVAL_AND_META_HARNESS.md`), and compare. Not done.

## Files

- `appendix.md`: every rule with its source line, class, existing enforcement, proposal, FP risk, and whether its prose can be deleted afterwards.
- `probes/`: the transcript probes (`probe_cmds2.py`, `probe_where.py`, `why_noverify.py`) and the enforcement inventory the reviewers worked from.
