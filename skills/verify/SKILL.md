---
name: verify
description: Verify changes in HSM-II by reading the Git diff, choosing focused smoke tests for the affected behavior, and reporting what actually ran. Use after an implementation or when asked to verify a patch, staged changes, or a branch.
---

# Verify HSM-II changes

## Read the intended diff

- For a commit, PR, or explicit range, use that comparison. For staged work use
  `git diff --cached`; for a working patch use `git diff HEAD` and include new
  files belonging to the task (`git ls-files --others --exclude-standard -- <paths>`).
  For branch-wide work use `git diff <base>...HEAD` with the intended base.
- Inspect `--name-status` first, then the relevant hunks and nearby callers or
  tests. Include both sides of renames and the consumers of deleted paths.
  In the shared checkout scope the diff to the task or the user's paths. If the
  intended patch cannot be identified, ask which comparison to use.
- Check that the code or running preview under test matches the selected patch.
  If staged files also have unstaged edits, apply the scoped
  `git diff --cached --binary -- <paths>` to a disposable checkout of `HEAD`.
  Stage that patch there if the check reads the index. For commit verification
  use the selected commit. If only the working copy can be tested, label the
  result accordingly. Preserve the shared index.

## Choose the smoke checks

For each changed behavior, name a short scenario and the observable result that
proves it. Run the smallest existing check that exercises it through a public
entry point. For cross-layer changes, choose a smoke that crosses the affected
boundary and reuse it for related hunks.

| Diff signal                                                 | Smoke to select                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Console page, component, CSS, or interaction                | Find the relevant `*:browser` npm script or `scripts/*browser.test.mjs` under `web/company-console/`. If none exercises the change, open the affected route on a local preview that contains the patch and perform the changed interaction. Check the visible result and the relevant viewport or error state. The generic `scripts/company-os-browser-smoke.mjs` checks route rendering and overflow. Use `npm --prefix web/company-console run typecheck` for TypeScript changes.                                                   |
| AgentChat reply or stream, routing, session, or persistence | For console session-controller changes, use `npm --prefix web/company-console run test:agent-chat-session`. Its fake persistence port verifies the handoff. To prove durable persistence, reopen the saved session through the real storage path, using a previous-format fixture if compatibility changed. Exercise one send-to-settled-reply flow when the transport changes. Use `bash scripts/company-os-harness.sh smoke` when live verification is in scope and the external model provider and test stack are ready.           |
| Company OS API, Rust runtime, or `services/*` package       | Exercise the changed route, tool, CLI, or service entry point with a small fixture. For Rust, select the owning package and target through `bash scripts/cargo-reliable.sh test`; for a Node service, use the matching `package.json` script. For permission or retry changes, include the affected denial or duplicate request.                                                                                                                                                                                                      |
| SQL migration or persistence schema                         | Run `node scripts/migration-version-guard.mjs` (`--index` checks the whole staged tree). Use [Session Integration](../../docs/company-os/SESSION_INTEGRATION.md) for fresh and upgraded temporary databases. Its candidate preparation takes commit IDs. For uncommitted work, use the disposable checkout with a matching local fixture. For data conversions, include representative rows that exist before the upgrade. Exercise the affected app read or write and report schema replay separately from application verification. |
| Eval pack, meta-harness, trajectory replay, or scoring      | Run `scripts/meta-harness/replay_golden_trajectories.py` with the Python environment used by `scripts/check-before-push.sh`. If the diff changes scorer or harness logic, select its focused regression too. Offline replay uses recorded data.                                                                                                                                                                                                                                                                                       |
| Git hook, executable script, or build configuration         | Use the closest regression or invoke the changed entry point in a disposable fixture. For hook dispatch use `bash scripts/hooks/git-hook-dispatch.test.sh`. For a formatter gate, use `bash scripts/check-before-commit.sh <paths>` on passing, failing, and out-of-scope inputs. Check the named hook's result and confirm the file contents stayed the same.                                                                                                                                                                        |
| Prose, skill, or documentation only                         | Run `git diff --check` on the selected patch and validate changed links, commands, or skill metadata as applicable. Run a product smoke when the patch changes an executable example or a workflow claim that needs runtime evidence.                                                                                                                                                                                                                                                                                                 |

If no row fits, trace the diff to its nearest public caller and use an existing
test or a small local fixture for that behavior. Run cheap checks first. Use
local fixtures for changes that would otherwise write to shared systems or call
external services. When the live path matters and is unavailable, run the
closest local proof and record the exact runtime gap.

## Report evidence

State the diff scope, behavior exercised, exact command or route, and observed
result. Report passed, failed, and skipped checks with the concrete failure or
missing prerequisite. Confirm that filtered runs executed at least one test.
For interactive checks record the action and what appeared afterwards. For a
failure, retain the first useful error and rerun after addressing its cause.
