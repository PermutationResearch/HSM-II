# Rule audit: hook it or delete it — 2026-10-17

Worktree `.claude/worktrees/rule-audit-hook-or-delete`, branch `worktree-rule-audit-hook-or-delete`, cut from `main` @ `5da7e66ce`. Committed as two commits (the rule audit, then the orphan-test guard and service tests); not pushed. Doctrine applied: a rule is a check that fails with a one-line correction, or it is deleted. If the failing check could not be written quickly, the rule was deleted.

## The audit was already done

`claudedocs/2026-10-13-instruction-enforcement-triage/` classified all 184 rules (70 in `AGENTS.md` files, 114 in `lessons.md`). It measured violations over 48,666 Bash calls; raw `br` writes, for example, ran 212 times in 40 sessions after the rule existed. Its P0 (hook dispatcher, rustfmt advice) merged as PR #63, and the dispatcher is installed (`core.hooksPath` = `.git/hsm-hooks`). **None of its P1–P4 had landed.** This pass carries out that plan instead of auditing a second time.

## Done in the worktree (verified)

| Change | Rule it replaces | Proof |
|---|---|---|
| `trauma_guard.py`: optional `"scope": "shared_checkout"` on a rule, judged from the hook input's `cwd` (a linked worktree's `.git` is a file). The governance hook passes `cwd` through. | "stage only your files" applies to the shared checkout, not private worktrees | Scope tests fail 3/6 with the scope check disabled and pass with it enabled. The 68 existing hook tests pass. |
| `.cass/traumas.jsonl`: four command blocks (raw `br` writes, bare `pre-commit run`, `--no-verify` or a repointed `core.hooksPath`, broad staging in the shared checkout) | the prose rules in the old Commit Hooks, Beads and Shared Working Tree sections | See "Command blocks" below. |
| `.codex/hooks/test_trauma_rules.py`: block/allow cases for each new rule, plus scope tests | — | 6/6 pass with the rules; 4/6 fail without them. The full hook suite passes 74/74. |
| `.pre-commit-config.yaml`: pygrep hook `hand-rolled-token-estimate` | "count through `TokenCounter`; do not hand-roll `len() / 4`" | `check-before-commit.sh` on a probe file: Failed with exit 1, naming `lib.rs:2`. After the fix: Passed, exit 0. Existing debt: 0 hits. |
| `check-before-push.sh`: the plugin-ring contract on every push; `.codex/hooks` tests when `.codex/hooks` or `.cass` changed | "the core chain never merges a family module" | Plugin-ring test: 7/7 in 137 ms. Shellcheck and `sh -n` pass. The full push script: see "Push check after both commits". |
| Root `AGENTS.md`: 153 → 48 lines. Kept the map, commands, "what fails and where", and read-before pointers. | see the table below | — |

### What left the root AGENTS.md

| Section | Verdict | Where it went |
|---|---|---|
| Instruction hierarchy | deleted | one sentence in the intro |
| Evidence and scope (honest reporting) | deleted | no check is possible. The same rules are in the global `~/.claude/CLAUDE.md` and the harness system prompts. **Your call:** this is the deletion the auto-mode classifier objected to. |
| Commit hooks prose (don't call pre-commit, no `--no-verify`, keep hooks fast) | hooked | command blocks; the "fast hooks" rule was deleted |
| Test-writing rules | deleted | judgment; `regression-mutation-check.sh` is listed under Commands |
| Skills / Domain pointers | kept, compressed | Read Before Changing |
| "prefer a skill before MCP"; "run red-squigglies after edits"; "put lessons in…" | deleted | red-squigglies is listed under Commands; the intro sets the new bar |
| Beads discipline | hooked + pointer | raw-`br` command block; `GOVERNED_BEADS_OPERATIONS.md` |
| Shared working tree | hooked | the existing restore/reset block, the broad-staging block, and `migration-version-guard.mjs`, which already runs on commit and merge. `mod x;` before its file is caught by the compiler and `shared-tree-doctor`. The history-storage rule stays in `lessons.md` entry 4 |
| Agent observability | deleted | papercut command under Commands |
| Execution discipline (preflight, working defaults) | deleted | the template is a ritual and cannot be checked; the defaults are the harness's own |

## Command blocks: applied 2026-10-17

The auto-mode classifier refused three actions as "Self-Modification": two writes to `.cass/traumas.jsonl` (by script, then with Edit), and a read made right after the `AGENTS.md` rewrite. At the owner's explicit request, the tested candidate file (the original rule byte-for-byte, plus four lines) was then copied over `.cass/traumas.jsonl`.

- The hook suite passes 74/74.
- Fed to the live PreToolUse hook, `br close`, `pre-commit run --all-files` and `git commit --no-verify` were denied.
- `node scripts/br-governed.mjs close`, `pre-commit run --files`, `git commit -m` and `br show` were allowed.
- `git add -A` was allowed in this linked worktree, as the shared-checkout scope intends.

Limits:
- `trauma_guard` matches the command text, so a `;` or `|` inside a quoted string can still set it off.
- A script that calls `git` or `br` itself is not seen.
- It covers only Claude Code and Codex sessions that load `.claude/settings.json` or `.codex/hooks.json`.
- The 10-13 triage measured 20 `--no-verify` calls, all of them in worktrees, all caused by the old non-blocking hook. That cause is fixed (P0), so blocking `--no-verify` is now safe.

**The 60-line budget hook.** `scripts/hooks/agents-md-budget.sh` is wired into `.pre-commit-config.yaml`. Through `check-before-commit.sh`, the 48-line `AGENTS.md` passed. Run directly on a 61-line copy, the script exited 1 with "AGENTS.md is 61 lines (budget 60). Turn the new rule into a check… or delete a line."

**Nested AGENTS.md files** (proposed, not applied):
- Delete `src/api/AGENTS.md`: all of it is judgment.
- Delete `web/AGENTS.md`: its map lines repeat the root file; the rest is taste. Its CDN rule would be a real check, but two existing hits in `pdf-viewer.tsx` must be fixed or allowlisted first.
- `src/AGENTS.md`: keep the two Scope lines. Delete Required Discipline, which repeats the root file or is judgment. Move the three Refusal Receipt bullets into `docs/company-os/APPROVALS_AND_RECEIPTS.md`; today that doc has only the `dispatch_refused` table row.
- `anti-rust-slop/AGENTS.md:5`: delete; it repeats the evidence rule.
- Leave these alone:
  - `web/company-console/AGENTS.md`: the Next.js block is regenerated by `next dev`.
  - `web/market-desk/AGENTS.md`: every rule names its test. The gap is that `npm test` there needs Chrome and the package's own `node_modules`, so no gate runs it.
  - `skills/codex-loop/AGENTS.md`: vendored.
  - The two `.memoire/AGENTS.md` files: byte-identical copies of a design tool's role catalog, not rules.

## lessons.md (classified, not applied)

A Sonnet reviewer re-read all 92 headings, giving 103 entries once dated sub-entries are split:

| Verdict | Count |
|---|---|
| DELETE | 77 |
| ENFORCE | 19 |
| Already enforced | 3 |
| Orientation | 4 |

Most DELETE entries are fixed incidents, entries that repeat `AGENTS.md`, or entries whose test already carries the invariant. Rows the reviewer marked `*` were judged from reading alone; I did not verify them. **Highest-value hooks it found:**
1. An orphan-test guard. 67 of 185 console `*.test.mjs` files are named by no `package.json` script, including `operator-login-rendered`, `outcome-radar-surface` and the cli-auth tests.
2. A migration lint for `ADD COLUMN` on whole-row-snapshot ledger tables. This has happened three times, and no lint exists.
3. Run the tests of touched `services/*` packages on push. The Attune CDP and durable-history tests exist, but only `tsc` runs today.

Line numbers have shifted by one since the 10-13 triage, so do not reuse them.

## Skills: correction to the earlier number

The "197 SKILL.md, ~48.5k lines" figure counts vendored packs. A Haiku inventory found:

| Physical skill dirs | Count |
|---|---|
| Authored here | 25 (~1,911 SKILL.md lines) |
| Vendored | 140, including 74 from an untracked MengTo import, plus Impeccable and Matt Pocock packs |
| Duplicates | 3 |
| Origin unclear | 5 |

**Finding:** 35 committed `.claude/skills/*` symlinks point into gitignored `.agents/skills/` content, so they dangle on a fresh clone or in a new worktree.

## Follow-up slice: orphan tests and service suites on push (2026-10-17)

| Change | Proof |
|---|---|
| `scripts/console-orphan-tests.mjs`: fails when a tracked console test file is outside the `npm test` chain. The chain is `pretest`/`test`/`posttest` plus every `npm run`/`npm test` it reaches, with their hooks; `npm --prefix` belongs to another package and is not followed. Files are listed with `git ls-files`, so other sessions' untracked files do not count. | 5/5 fixture tests pass. Two mutations each turn one test red: stop following pre/post hooks, and drop the stale-entry check. On the real tree, a new intent-to-add test file fails with exit 1 and the fix; with the file removed, the guard passes. |
| `scripts/console-orphan-tests.allowlist`: the 102 files outside the chain today, seeded as a ratchet that may only shrink. 34 are run by another script (browser suites, `test:cli-auth`, `test:workspace-control`…); 68 are run by no script. | The guard reports 189 tracked tests, 87 run by `npm test`, 102 allowlisted. |
| `scripts/service-tests.sh <dirs>`: `npm test` in each package that defines it. A package with dependencies but no `node_modules` fails with the install command. | Fixtures: a passing suite gives exit 0 and a package with no `test` is skipped. A failing suite gives exit 1 (the other packages still run), and a missing install gives exit 1 with the `npm ci` line. |
| `check-before-push.sh`: the orphan guard and its tests when the console or the guard changed; `service-tests.sh` over each touched `services/*` package. | Shellcheck and `sh -n` pass. The full push script: see "Push check after both commits". |

Real service suites, all passing:

| Service | Tests | Time |
|---|---|---|
| gateway-transports | 26 | 0.7 s |
| host-recovery | 6 | 0.2 s |
| credential-gateway | 11 | 2.2 s |
| crm-email-capture | 26 | 0.1 s |
| companyos-durable | 120 | 20 s |
| executor | 182 pass, 21 skipped | 15 s |
| vendor-cli-shim | 34 | 5.4 s |
| mcp-server | 360, after its build | 8.5 s |

`company-os-attune`, `companyos-pi-durable` and `company-os-desktop-mcp-server` were not run. The first two have no `node_modules` in any checkout, so a push touching them fails with the install command. Desktop-mcp-server has `node_modules` in the main checkout but was not timed.

Shrinking the allowlist is now per-file work: run the file, see it pass, add it to the chain. The 34 already run by a script are the cheapest. The browser ones need Chrome, so they belong in a separate gate rather than `npm test`.

## Push check after both commits

`bash scripts/check-before-push.sh` against `origin/main`, run in this worktree after both commits, exited 0:

| Step | Result |
|---|---|
| Pre-commit hooks over the branch | passed |
| gitleaks over its commits | no leaks found |
| Console orphan guard | 189 tests, 87 run, 102 allowlisted; guard tests 5/5 |
| Golden trajectory replay | passed |
| Plugin-ring contract | 7/7 |
| Agent hook tests | 74/74 |

No console or `services/*` code changed, so their typechecks and service suites did not run.

## Incident: the first push rewrote core.bare (2026-10-17 04:39)

The first real push ran the new push-time test steps inside the pre-push hook. Git exports an absolute `GIT_DIR` to hooks in a linked worktree. The orphan guard's fixture `git init` therefore reinitialized the real repository, and that wrote `core.bare = true` into the shared `.git/config`. Every checkout and worktree then failed with "must be run in a work tree" until the owner ran `git config --file .git/config core.bare false` at 04:42.

Nothing else in `.git` changed in that window: no refs, reflogs or template hooks. The hook tests' `git add -A` and `git commit` calls failed with exit 128, so they wrote nothing. The push was rejected, so nothing reached GitHub. Hand runs had passed because no `GIT_DIR` was set.

Fixes, in a third commit:
- `check-before-push.sh` unsets `GIT_DIR` and the other `GIT_*` location variables before any check.
- The guard's tests spawn git with `GIT_*` filtered out. They pass 5/5 under a decoy `GIT_DIR`, and the decoy repo is never created.
- `scripts/hooks/pre-push.test.sh` gains a case that pushes, from a linked worktree, a branch whose service test runs `git init`. Without the scrub it fails with `core.bare=true`; with it the whole regression passes.
- The plugin-ring step now runs only when the branch touches a file that contract reads. Run unconditionally, it had broken that same regression test, whose fixture repo lacks the contract file.

## Deletions applied (2026-10-17, branch `chore/rule-deletions`)

The PR #106 slices above merged as `fe54ef075`. This pass applies the deletion half.

**Nested AGENTS.md:**
- `src/api/AGENTS.md` and `web/AGENTS.md` are deleted.
- `src/AGENTS.md` keeps its two scope lines plus a pointer. Its refusal-receipt contract moved into `docs/company-os/APPROVALS_AND_RECEIPTS.md`.
- `anti-rust-slop/AGENTS.md` drops a duplicate line.

**`tasks/lessons.md`:** 1,346 → 78 lines. About 100 entries went in, counting the 11 dated sub-entries under "Latest Entry". Out come:
- 8 entries under Enforced, each a pointer to the check that stops it. Several old entries merged into these: five CDP-launcher entries into one, and four "the installed desktop lags the build" entries into one.
- 2 entries under Open, each with a proposed check.
- A list of 7 contract tests that exist but no gate runs, which covers 9 old entries.

Every cited path was checked to exist. Everything else was deleted:

| Why deleted | Entries (by date) |
|---|---|
| Duplicates `AGENTS.md`, the global agent instructions, a wrapper, or agent memory; or a judgment call no check can catch | Active Rules bullets; 04-14 claims need evidence; 07-07 integrations.sh/executor.sh (neither file is in the repo); 08-09 proportional review; 08-18 implicit mutation targets (the `br-governed` wrapper refuses them); 08-19 bead description ≠ status; 08-19 rank by leverage; 08-22 "Company OS policy"; 08-25 TTSR wording; 08-26 cleanup scope; 08-26 credential installation; 08-28 committed objects; 09-01 capability discovery; 09-02 stale temp paths; 10-04 vendor contracts; 10-08 browser script names |
| UI or marketing taste | 08-13 ×3 (backgrounds, diagrams, section continuity); 08-17 supplied icon; 08-18 tool telemetry; 08-18 document selection; 09-07 product references, agent management, form spacing; 09-08 wallpaper; 09-28 opened evidence; 10-02 company identity |
| Fixed product incident; the code and its test carry the invariant (many live in the desktop repo) | 06-12; 07-08; 07-10; 07-12; 07-22 and 07-29 tldraw (the tldraw-offline skill covers it); 07-30; 08-08 Electron overlay and CDP `isTrusted`; 08-17 ×2; 08-21 ×3; 08-22 ×4; 08-26 ×4; 08-31 operator onboarding and canonical shell; 09-02 tender feeds (MailOps repo); 09-07 Native Connect and connector tools; 09-08 resource guards; 09-14 ×4; 09-15 per-tick writer; 09-26 read-only delegation; 10-03 ×3; 10-04 OMP sidecar; 10-07 transport error (its cause now sits in the `GOVERNED_TURN_PROOF.md` troubleshooting row); 10-08 EffectCraft; 10-09 owner session |
| Experiment narrative; the evidence lives in `docs/company-os/evidence/` | 09-11 compaction window; 09-27 ×4 (agent-research CLI, OpenJev, answer outcomes, packet ablation) |

Old entries remain in git history: `git show fe54ef075:tasks/lessons.md`.

**Checks:**
- `node scripts/bead-cite.mjs check`: 0 stale citations.
- The instruction-freeze check (`node scripts/company-os-harness-constitution.mjs`) reports the same 3 pre-existing SKILL.md ceiling errors before and after; it only fails on growth. Lowering its frozen ceilings to lock in these cuts is a deliberate baseline change, left to the owner.

## Not done

- `chore/rule-deletions` is not pushed.
- The rule changes do not take effect in the shared checkout until it merges `main`.
- No ablation (removing prose and rerunning a fixed eval set) was done. That is still the direct test of whether the deleted prose mattered.
- Market-desk tests, red-squigglies wiring, and the 10-13 P2 diff checks (`mod x;` resolver, hook-weakening trailer, `.bv/baseline.json` guard) were not built.
