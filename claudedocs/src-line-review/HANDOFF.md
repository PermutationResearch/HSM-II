# Handoff: finish the src review fix pass (fix + review per batch)

You are continuing a fix pass over verified code-review findings in the root Rust crate `src/` of this repo.
Claude ran the first part and stopped to hand the rest to you. Read this whole file before touching code.

## Where everything is

| What | Path |
|---|---|
| Worktree (do ALL work here) | `/Users/cno/hyper-stigmergic-morphogenesisII/.claude/worktrees/src-review-remaining` |
| Branch | `fix/src-review-remaining` (off main `526a60a4`) |
| Commits so far | `97b00bb3` UTF-8 slicing fixes (compiled OK) → `09652ee5` WIP fix pass b001–b034 (unreviewed, uncompiled) |
| Batch inputs | `claudedocs/src-line-review/fix-batches/bNNN.json` — `files` you own + `findings` (id, file, line, severity, category, quoted `code`, `explanation`, `verify_note`) |
| Fix results | `fix-batches/bNNN.fix.json` (exists = fix step done) |
| Review results | `fix-batches/bNNN.review.json` (you create these) |
| Full review report | `claudedocs/src-line-review/REPORT.md` (context only) |

`claudedocs/` lives in the main checkout (`/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/...`); read and write it by absolute path.

## Status at handoff (2026-09-26)

- **Fixed, NOT yet reviewed (31):** b001–b026, b028, b029, b032, b033, b034 — each has `bNNN.fix.json`.
- **Partially fixed, interrupted mid-edit (6):** b027, b030, b031, b035, b036, b038. Their files already contain some edits (in commit `09652ee5`); run `git diff 97b00bb3 -- <batch files>` first and finish the batch.
- **Not started (71):** b037, b039–b108.

## HARD RULES

1. Work only inside the worktree. Edit only the files listed in the batch you are working on.
2. Never touch the main checkout's source files or the other session's worktree `.claude/worktrees/src-review-findings` (branch `fix/src-review-findings`, 64 findings already fixed there — they are excluded from these batches).
3. **Never run `scripts/cargo-reliable.sh` in the worktree and never commit without `--no-verify`.** The repo's pre-commit hook runs clippy through cargo-reliable, which cold-builds every dependency into `<worktree>/target` and filled the disk to 257 MiB last time. The hook is advisory (always exits 0), so `--no-verify` skips nothing real. If a `target/` dir ever appears in the worktree, kill `pgrep -f src-review-remaining/target` and `rm -rf` it.
4. Disk is tight (~2 GB free). Do not run cargo except the compile step below. No new dependencies, files, modules, migrations, or tests.
5. Findings cite line numbers from commit `54b82903`; the code has moved. Re-locate each finding by its quoted code and logic.

## Job A — FIX a batch (batches without `bNNN.fix.json`, plus the 6 partial ones)

For each finding in the batch:
1. Re-read the code. If already fixed or wrong at current code → `ALREADY_FIXED` / `NOT_REPRODUCED` with evidence.
2. Otherwise fix the root cause minimally, matching surrounding style:
   - **Fake success / stubs / simulated data presented as real:** fail honestly — return an error or an explicit unavailable / not-implemented status the caller can see; correct messages that claim work happened. Do not build the missing feature; do not invent data.
   - **Swallowed errors:** propagate (`?`) or surface per the function contract. Failures that matter (ledger, auth, money, persistence, security) must not be silent; genuinely best-effort telemetry stays best-effort but logs with context.
   - **Security:** close the hole with the pattern sibling code already uses (company principal checks such as `require_company_read_principal`, `AND adapter_type IS NULL` on owner/admin checks, bound SQL parameters, canonicalized path containment, `--` before user-supplied args). Fail closed.
   - **Logic errors:** fix the logic; keep public signatures unless the bug is the signature.
   - **Concurrency:** never hold a lock across `.await`; bound waits; never introduce head-of-line blocking or unbounded waits.
   - **Misleading comments / names / messages:** make the text true to the code (change the comment, not the behaviour, unless the behaviour is the bug).
   - **Dead code:** delete only clearly vestigial code (unused locals, unreachable branches, private items with zero references in `src/`, `crates/`, `tests/`, `benches/`, incl. macros and cfg-gated code). Unwired features / public API → `DECISION`.
   - **Magic constants:** name them or add a one-line rationale; change the value only if demonstrably wrong.
   - **can1357-style (unjustified):** fix the concrete defect if local and safe (O_CLOEXEC, zeroizing write, missing guard); otherwise `DECISION`.
   - **UTF-8 byte-offset slicing:** use `crate::text_boundary::{prefix, suffix, truncate, floor_char_boundary, ceil_char_boundary}` (from `src/main.rs` / `src/bin/*`: `hyper_stigmergy::text_boundary::…`).
   - **Needs a schema migration, new product behaviour, an owner/operator choice, or a cross-service contract** → `DECISION` with the options; make no change.
   - **Needs an edit in a file this batch does not own** → `NEEDS_CROSS_FILE` with the exact proposed change.
3. Before finalising each fix, ask what invariant it assumes (bounded inputs? who is the caller/reviewer? when is cost/state known? do callers match on the old error text or sentinel?). Grep callers of anything whose signature, enum, error text or sentinel you change. You are not compiling per batch, so be exact about types, imports, lifetimes, `Send`, exhaustive matches, cfg features.
4. Write `fix-batches/bNNN.fix.json`:
   ```json
   {"batch":"bNNN","fixer":"codex","results":[{"id":"<finding id>","status":"FIXED|ALREADY_FIXED|NOT_REPRODUCED|DECISION|NEEDS_CROSS_FILE","change":"...","invariant":"...","note":"..."}],"compile_risks":"..."}
   ```
   One result per finding id. Then commit only that batch's files:
   `git add -- <batch files> && git commit --no-verify -m "fix(src-review): batch bNNN"`.

## Job B — REVIEW a batch (batches with `bNNN.fix.json` but no `bNNN.review.json`)

Read-only. Be adversarial: the previous parallel pass shipped 4 regressions out of ~70 fixes that looked right in their own reports.
1. See the change: for b001–b034 use `git diff 97b00bb3 09652ee5 -- <batch files>`; for batches you committed, `git show <that commit> -- <batch files>`.
2. For each finding id:
   - `FIXED`: does the diff fix the root cause without regressions? Check assumed invariants — unbounded inputs, lock ordering/deadlocks, head-of-line blocking, who is authorized (did an auth fix lock out legitimate callers or leave a bypass?), behaviour callers depend on (grep callers of changed functions/errors/sentinels), compile risk (types, imports, lifetimes, `Send`, exhaustive matches, cfg features).
   - `ALREADY_FIXED` / `NOT_REPRODUCED`: verify against current code.
   - `DECISION` / `NEEDS_CROSS_FILE`: genuine, or a dodge of a straightforward local fix?
   - Flag any change in the diff not tied to a finding (id `"unrelated"`).
3. Write `fix-batches/bNNN.review.json`:
   ```json
   {"batch":"bNNN","reviewer":"codex","verdicts":[{"id":"...","verdict":"OK|REGRESSION|INCOMPLETE|WRONG_STATUS|COMPILE_RISK|UNRELATED_CHANGE","note":"..."}]}
   ```
4. **Repair** every non-OK verdict: fix, revert, or reclassify with justification; commit `--no-verify -m "fix(src-review): repair bNNN"`; add `"repair": "<what you did>"` to that verdict in the review file.

Do A and B in whatever order suits you; reviewing b001–b034 first is safe to do while fixing later batches, because review is read-only. If you use two sessions (one fixing, one reviewing), the reviewer must only take batches whose `.fix.json` already exists, and only the fixer edits code (so the reviewer hands repairs back or does them after the fixer has moved past that batch).

## Compile step (after every ~20 batches, and at the end)

From the worktree, with ≥ 2 GB free (`df -h /`):

```bash
cd /Users/cno/hyper-stigmergic-morphogenesisII/.claude/worktrees/src-review-remaining
CARGO_TARGET_DIR=/Users/cno/hyper-stigmergic-morphogenesisII/target CARGO_INCREMENTAL=0 \
RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
PKG_CONFIG_PATH=/opt/homebrew/opt/zstd/lib/pkgconfig \
cargo check --lib --bins --message-format=short
```

Stop it if free disk drops below ~700 MB. Fix every error in the file that owns it (commit `--no-verify -m "fix(src-review): compile fixes"`). Do not run `cargo test` on the root crate — the root test link needs ~24 GB free and thrashes this 16 GB machine.

## When done

Write `claudedocs/src-line-review/FIX-REPORT.md`: counts per status and verdict, the final `cargo check` result (exact output tail), every `DECISION` and `NEEDS_CROSS_FILE` with its options, and anything not verified (tests are not run — say so). Do not push, merge, or rebase; leave the branch for the owner.
