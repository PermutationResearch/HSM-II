# Shared-tree triage — 2026-09-30

## Done

- Removed 21 stale worktrees on branches already merged into `main` (19 `claude/*`, 1–6 months old; 2 `codex/*-integration`, 2 days old). Every dirty file in them was checked first: deleted symlinked `SKILL.md` files, a `remotion-company-ad` skill identical to main's, a `launch.json` entry already in main, `.memoire` persona files already in main, and April `.playwright-mcp` captures. About 1 GiB freed.
- Deleted 79 branches merged into `main`. Tip SHAs are in `claudedocs/deleted-merged-branches-2026-09-30.txt`; restore with `git branch <name> <sha>`.
- Result: 109 → 30 branches, 40 → 19 worktrees.
- Kept on purpose: `feat/companyos-setup` (live Claude session, pid 34995, uncommitted `setup.ts` work), plus 3 clean merged trees from the last 6 hours (`integrate/2026-09-30-p0s`, `fix/company-os-review-p0s`, `fix/main-compile-connector-grants`), which may still be bound to sessions.

## Not done

- `target/` cleanup: the command was denied. `target/debug` is 5.2 GiB; a full `cargo clean` forces a cold build for every worktree sharing it.

## Main checkout: 43 modified files, grouped by topic

Every file's content was checked against every local branch: **none match**, so this is all uncommitted work that exists only in the main checkout.

| Group | Files | Last touched |
|---|---|---|
| A. Read-only Pi tools + `HashlineAnchor` critical marker | `src/pi_tools.rs` (−465), `src/lib.rs`, `src/main.rs`, `src/coder_assistant/renderer.rs`, `src/lcm/guideline_snapshot.rs`, `crates/hsm-agent-context/src/{manager,semantic_quality}.rs`, `crates/hsm-agent-context/tests/budgeting.rs` | 09-28 10:08–11:05 |
| B. Optional token counts | `src/eval/compounding.rs`, `src/pi_ai_compat/mod.rs` | 09-28 09:57–10:18 |
| C. Device harness terminal (`companyos harness run/terminal`) | `crates/companyos-device/src/{harness_runtime,lib,main}.rs`, `docs/companyos-device/ARCHITECTURE.md`, `packaging/companyos/install.sh` | 09-28 12:19–13:04 |
| D. Extension capabilities route + console nav | `src/company_os/extension_{registry,platform}.rs`, `web/company-console/app/components/console/ConsoleAppShell.tsx` | 09-28 12:44–13:15 |
| E. Ralph review session per attempt | `src/company_os/company_ralph.rs`, `src/company_os/http_worker.rs` | 09-28 13:09, 09-30 03:10 |
| F. Desktop read principal for setup readiness | `src/company_os/setup_readiness.rs`, `src/company_os/http_ops.rs`, `docs/company-os/COMPANY_OS_START_HERE.md` | 09-28 22:01 – 09-30 03:10 |
| G. MCP protocol `2025-11-25` + `_meta.ui` model visibility | `src/company_os/mcp_{transport,registry}.rs`, `crates/hsm-agent-tools/src/mcp_protocol.rs` | 09-29 23:51 – 09-30 03:10 |
| H. Verified-runs page | `web/company-console/app/workspace/runs/page.tsx`, `web/company-console/app/lib/runtime-contract.ts` | 09-28 17:17–17:27 |
| I. Company document PDFs (Forme/pdfcn) | `web/company-console/{package.json,package-lock.json,components.json,oxlint.config.mjs,scripts/register-tsconfig-paths.mjs}`, `docs/company-os/document-branding-and-invoicing.md`, + 12 untracked console files | 09-29 12:31–23:00 |
| J. Remotion films | `web/remotion-company-console-ad/{package.json,package-lock.json,src/Root.tsx}`, `.claude/launch.json` (remotion-studio), + 38 untracked files | 09-29 00:26–11:45 |
| K. Loose ends | `tasks/lessons.md`, `claudedocs/src-line-review/FIX-REPORT.md` (src review, 09-28 03:xx); `auto_dispatch/tests.rs` (import reorder only); `company-os-sdk` submodule pointer (May); `.beads/*` (ledger state — do not branch); 7 deleted `agents/*.PNG` (unknown origin) | — |

Groups E, F and G share `http_worker.rs`/`http_ops.rs`/`mcp_registry.rs` edits made together at 09-30 03:10, so one session probably touched all three; split them by hunk, not by file.

## Stashes

| Stash | Age | Size | Note |
|---|---|---|---|
| `stash@{0}` wip-other-lane | 8 wk | 60 files | |
| `stash@{1}` on integration/land-org-chart | 8 wk | 1 file | |
| `stash@{2}` recovery duplicate | 10 wk | 3 files | Labelled a duplicate of `stash@{3}` |
| `stash@{3}` task-trail + review notes | 3 mo | 3 files | |
| `stash@{4}` addthiscodetomain worktree | 3 mo | 87 files | Branch `addthiscodetomain` was merged and deleted today |
| `stash@{5}` temp-claude-local | 5 mo | 1 file | |
| `stash@{6}` autostash | 6 mo | 59 files | |

## Unmerged branches without a worktree

`git cherry` shows four have **no patch missing from main** (their changes landed another way) and are safe to delete with `-D`:
`codex/hsm-20f`, `codex/hsm-7fu3`, `codex/hsm-bk6r`, `codex/review-required-approval-gate-integration`.

The rest carry commits not in main:

| Branch | Age | Patches not in main |
|---|---|---|
| `backup/main-before-one-commit-squash-20260522` | 4 mo | 32 (deliberate backup) |
| `session/meta-harness-scorer-integrity` | 5 mo | 31 |
| `integration/land-org-chart` | 8 wk | 5 |
| `codex/hsm-run-fork-branching-exw-1` | 7 wk | 2 (Linux reflink CoW backend) |
| `fix/land-attended-pty-onto-main` | 8 wk | 1 |
| `push/operational-state-panel` | 5 mo | 1 |
| `wip/working-tree-snapshot-20260731` | 9 wk | 1 — the 2026-09-30 repo review flagged a bearer token in local wip refs; check before pushing or sharing |
