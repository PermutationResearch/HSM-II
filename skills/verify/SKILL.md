---
name: verify
description: Verify changes in HSM-II by reading the Git diff, choosing focused smoke tests for the affected behavior, and reporting what actually ran. Use after an implementation or when asked to verify a patch, staged changes, or a branch.
---

# Verify a change

## 1. Test what will be committed

- Staged work: `git diff --cached`. Working patch: `git diff HEAD` plus your
  untracked files. Branch: `git diff <base>...HEAD`. In a shared checkout, look
  only at the task's paths.
- If a staged file also has unstaged edits, or a needed file is untracked, test
  the staged tree itself: `d=$(mktemp -d) && git checkout-index -a --prefix="$d/"`.
  This leaves the shared index alone.
- Search for callers of everything renamed, removed or re-typed, including
  scripts, docs and saved data in the old format.

## 2. Run the smallest check that would fail if the change were wrong

Go through a public entry point, cheapest first, with local fixtures instead of
shared systems or paid services. For permission or retry changes, include the
refused or repeated request.

| Change                                                                   | Check                                                                                                                                                                                                                           |
| ------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Package with its own tests (`services/*`, `tools/*`, another repository) | Its README or `package.json` test command, then the changed command once through the built program. For a script, the `*.test.*` file beside it.                                                                                |
| Console page, component or style                                         | The matching `*:browser` script in `web/company-console/package.json`, else open the route in a preview of this patch and use what changed. `npm --prefix web/company-console run typecheck` for TypeScript.                    |
| AgentChat session or streaming                                           | `npm --prefix web/company-console run test:agent-chat-session` (fake storage). For saved sessions, reopen one through real storage. Live: `bash scripts/company-os-harness.sh smoke`, only when a live check is in scope.       |
| Rust                                                                     | `bash scripts/cargo-reliable.sh test` for the owning package and target.                                                                                                                                                        |
| SQL migration                                                            | `node scripts/migration-version-guard.mjs` (`--index` for the staged tree), then a fresh and an upgraded temporary database holding older rows: `docs/company-os/SESSION_INTEGRATION.md`. Exercise the app's read or write too. |
| Eval pack, scoring, trajectory replay                                    | `scripts/meta-harness/replay_golden_trajectories.py`, with the Python that `scripts/check-before-push.sh` picks.                                                                                                                |
| Git hook or formatter gate                                               | `bash scripts/hooks/git-hook-dispatch.test.sh` for dispatch. `bash scripts/check-before-commit.sh <paths>` on a passing, a failing and an out-of-scope file.                                                                    |
| Docs or skills                                                           | `git diff --check`, and check the links and commands you changed. For skills, `node scripts/check-skill-catalog.mjs`.                                                                                                           |

## 3. Report

Say what you tested, the exact command and its result: passed, failed or
skipped, with the first useful error. A filtered run that executed no tests is
not a pass. If a failure also happens without the change, say so. Name what you
could not check.
