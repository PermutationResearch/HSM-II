# Lessons Ledger

A lesson is a mistake that happened plus the check that now stops it. When no check exists yet, the lesson names the check that would, and it is open work, not a rule to remember. A fix that lives in code with its own test does not need an entry here, and a lesson no check could ever catch is left out. Git history keeps the entries removed on 2026-10-17; `claudedocs/2026-10-17-rule-audit-hook-or-delete.md` lists them and the reasons.

## Entry Template

- **Date:**
- **What happened:**
- **Check:** the hook, test, or command block that fails when it happens again, and the command that runs it. "None yet: <proposed check>" marks open work.
- **Source bead:** `bead:<id>@<fingerprint>` from `node scripts/bead-cite.mjs cite <id>`, when a Bead drove the lesson. `node scripts/bead-cite.mjs check` flags it once that Bead is reworded or reopened.

## Enforced

### 2026-08-19 — Never `git checkout --` a file you did not solely author

- What happened: in the shared checkout, `git checkout -- <file>` restored a file from HEAD to undo one small edit and destroyed about twenty lines of another session's uncommitted work.
- Check: `.cass/traumas.jsonl` (`trauma-git-worktree-destroy-2026-08-19`) blocks `checkout --`, `restore`, `reset --hard` and `clean -f` in agent shells. Undo your own change with the inverse edit.

### 2026-07-28 — Raw `br` is read-only

- What happened: direct `br close` kept incoming blocking edges, `br dep add` accepted closed blockers, and a bare `br close` once closed the last-touched issue.
- Check: `.cass/traumas.jsonl` (`trauma-raw-br-mutation-2026-10-17`) blocks raw `br` writes. `node scripts/br-governed.mjs` applies the postconditions and refuses a mutation with no explicit ID (`node --test scripts/br-governed.test.mjs`).

### 2026-09-15 — Never run whole-file rustfmt on a shared, dirty file

- What happened: other sessions' uncommitted hunks in the same file looked like formatting churn.
- Check: `scripts/hooks/rustfmt-staged.sh` checks HEAD's copy at commit and says to format only your hunks (`bash scripts/hooks/rustfmt-staged.test.sh`). Nothing stops a whole-file `rustfmt` before the commit.

### 2026-09-03 — Guard the monolithic root Rust test link

- What happened: a filtered `cargo test --lib` still linked the whole root test harness, filled the disk and destabilized the host.
- Check: `scripts/cargo-reliable.sh` refuses below `HSM_CARGO_MIN_FREE_KIB` (default 1.5 GiB), runs builds one at a time, and exits 66 when a filtered run selects zero tests (`bash scripts/cargo-reliable.test.sh`).

### 2026-09-15 — "Remediation completed" needs a test that a gate runs

- What happened: a first-run test passed by hand but sat outside `npm test`, so no gate would catch a regression.
- Check: on push, `node scripts/console-orphan-tests.mjs` fails on a console test outside the `npm test` chain. `scripts/console-orphan-tests.allowlist` holds the older orphans and may only shrink.

### 2026-10-17 — Tests run from a git hook inherit `GIT_DIR`

- What happened: the first push of PR #106 ran a fixture `git init` under the pre-push hook's `GIT_DIR`, which set `core.bare = true` in the shared config and broke every checkout.
- Check: `scripts/check-before-push.sh` unsets the `GIT_*` location variables; `bash scripts/hooks/pre-push.test.sh` fails with `core.bare=true` without that. None yet for a new test that spawns git outside the push path: give it an env with `GIT_*` filtered out.

### 2026-08-08 — Never quit or restart a running desktop host to get CDP

- What happened: launchers and supervisors restarted Codex/ChatGPT to manufacture a debugging port, against the user's requirement that the app stay open.
- Check: the Attune launcher and supervisor contract tests (`services/company-os-attune/src/hosts.test.ts`) run on push when that service changes. The push fails with the install command if its `node_modules` are missing.

### 2026-08-31 — An open desktop is not the current build

- What happened: an installed app or runtime that lagged the source was shown as current work several times; opening a window proved only that something launched.
- Check: `scripts/install-company-os-desktop-app.sh` publishes the runtime atomically and byte-compares the installed `hsm_console` (`bash scripts/install-company-os-desktop-app.test.sh`). It only helps when the installer is used.

### 2026-10-13 — ADD COLUMN on a whole-row-snapshot ledger table needs a rebase in the same migration

- What happened: three times (companies, runs, memory entries) a column change made every ledger snapshot drift from its row, so UPDATE and DELETE failed with "projection drift". It was fixed each time by a later rebase migration.
- Check: the pre-commit hook `ledger-column-guard` (`scripts/ledger-column-guard.mjs`) fails a migration that adds, drops, renames or retypes a column on a whole-row ledger table without rebase events in the same file. It derives the ledgers from the migrations; `--list` prints them. A provable exception says `-- ledger-rebase: not needed: <reason>`. Tests: `node --test scripts/ledger-column-guard.test.mjs`, which flag exactly the three incidents across every existing migration. Probe live drift as `hsm_company_migration_owner` with `TimeZone=UTC`, because psql renders `to_jsonb(timestamptz)` in the session zone.

## Open: needs a check

### 2026-08-27 — A harness plugin can register tools named like the built-ins

- What happened: an omp plugin enabled by default registered `grep` and `read`, replacing the built-ins that governance was written against. An absent feature file turned every feature on.
- None yet: a check that fails when an installed harness plugin registers a tool name that is also a built-in. Disable overrides in `~/.omp/agent/extensions/pi-fff.json`; plugin inventory is in `tools/omp-extensions/README.md`.

### Contract tests that exist but no gate runs

Each lesson behind these is fixed in code, and its test carries the invariant, but nothing runs the test.
None yet: run each in `scripts/check-before-push.sh` when the branch touches its paths.

- `node scripts/runtime-inventory-contract.mjs`: flywheel anti-lock-in. Learned rules and selectors never feed canonical admission (2026-07-25).
- `node --test scripts/company-os-supervision.test.mjs`: a provider preset replaces the whole route, and auto-migrate-off skips schema-dependent workers (2026-08-20, 2026-09-03).
- `bash scripts/company-os-provider-broker.test.sh` and `bash scripts/company-os-provider-history.test.sh`: subscription bridges never fall back to ambient profiles, and session history outlives worktrees (2026-08-17, 2026-10-05). Also `npm --prefix services/companyos-durable test`, which already runs on push when that service changes.
- `python3 scripts/company-os-oauth-contract-tests.py`: provider OAuth contracts differ per provider (2026-09-07).
- `node scripts/verify-beads-ranking-consistency.mjs`: closed dependency edges are satisfied history, not cleanup (2026-07-28).
- `node --test scripts/shared-tree-doctor.test.mjs`: tag-only `push` workflows are not default-branch gates (2026-08-24).
- `npm --prefix web/company-console run test:cli-auth` (allowlisted outside `npm test`): compare a browser Origin with the forwarded public host (2026-10-03).
