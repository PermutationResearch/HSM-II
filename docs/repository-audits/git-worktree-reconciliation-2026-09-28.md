# Git worktree reconciliation snapshot — 2026-09-28

Captured 2026-09-28 07:02 UTC with `git worktree list --porcelain` and `git status --short --untracked-files=normal` in each checkout. Counts are path groups, not individual files inside untracked directories. A second session was committing source-review changes while this snapshot was taken; refresh status before acting.

**34 linked worktrees: 25 dirty, 9 clean.** No worktree was deleted or reset.

| Worktree | Branch | Tracked changes | Untracked groups | Classification |
| --- | --- | ---: | ---: | --- |
| `.` | `main` | 10 | 2 | Main: residual ledger, assets, SDK pointer |
| `../../../private/tmp/hsmii-ag3-authority-integration` | `codex/ag3-authority-integration` | 0 | 0 | Clean checkout |
| `../../../private/tmp/hsmii-token-efficiency-integration` | `codex/infra-review-integration` | 0 | 0 | Clean checkout |
| `../.codex/worktrees/ag3-token-routine-guards/hyper-stigmergic-morphogenesisII` | `fix/ag3-token-routine-guards` | 0 | 0 | Clean AG-3 source checkout; integration on main |
| `../.codex/worktrees/review-required-approval-gate/hyper-stigmergic-morphogenesisII` | `codex/review-required-approval-gate` | 0 | 0 | Clean checkout |
| `.claude/worktrees/ag3-adapter-type-guard` | `fix/ag3-adapter-type-guard` | 22 | 0 | AG-3 source draft; combined integration on main |
| `.claude/worktrees/ag3-remaining-gaps` | `fix/ag3-remaining-gaps` | 7 | 1 | AG-3 source draft; combined integration on main |
| `.claude/worktrees/beautiful-mayer-9232a0` | `claude/beautiful-mayer-9232a0` | 0 | 0 | Clean checkout |
| `.claude/worktrees/brave-kalam` | `claude/brave-kalam` | 0 | 1 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/confident-aryabhata` | `claude/confident-aryabhata` | 0 | 1 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/cool-gagarin` | `claude/cool-gagarin` | 1 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/determined-cray` | `claude/determined-cray` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/distracted-austin-23c75d` | `claude/distracted-austin-23c75d` | 2 | 1 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/elastic-hopper` | `claude/elastic-hopper` | 0 | 1 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/exciting-heisenberg` | `claude/priceless-shirley-e6a738` | 1 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/harness-p1-p2` | `chore/harness-p1-isolate-p2-prune` | 0 | 0 | Clean checkout |
| `.claude/worktrees/infra-review-p0s` | `fix/infra-review-p0s` | 0 | 0 | Clean checkout |
| `.claude/worktrees/inspiring-varahamihira` | `claude/inspiring-varahamihira` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/inspiring-varahamihira-8bd39f` | `claude/eloquent-wing-4bd610` | 1 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/interesting-nobel` | `claude/interesting-nobel` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/lucid-wing-6cdfba` | `claude/lucid-wing-6cdfba` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/naughty-curran-47ccd4` | `claude/naughty-curran-47ccd4` | 2 | 1 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/nervous-liskov` | `claude/nervous-liskov` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/nostalgic-sinoussi-ad4472` | `claude/nostalgic-sinoussi-ad4472` | 1 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/objective-mccarthy` | `claude/determined-margulis-880a48` | 1 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/reverent-lichterman-eb4b5a` | `claude/reverent-lichterman-eb4b5a` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/review-p0s` | `fix/review-p0s` | 0 | 0 | Clean checkout |
| `.claude/worktrees/src-review-findings` | `fix/src-review-findings` | 60 | 1 | Source-review branch; separate reconciliation |
| `.claude/worktrees/src-review-remaining` | `fix/src-review-remaining` | 1 | 0 | Source-review branch; separate reconciliation |
| `.claude/worktrees/tender-jemison` | `claude/tender-jemison` | 2 | 1 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/thirsty-hopper-9e4fdc` | `claude/thirsty-hopper-9e4fdc` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |
| `.claude/worktrees/token-efficiency` | `feat/harness-token-efficiency` | 0 | 1 | Token work integrated; debate document remains |
| `.claude/worktrees/wizardly-brahmagupta-517177` | `claude/wizardly-brahmagupta-517177` | 0 | 0 | Clean checkout |
| `.claude/worktrees/youthful-edison-3c72a2` | `claude/youthful-edison-3c72a2` | 2 | 0 | Legacy Claude checkout; inspect local skills/artifacts |

## Reconciliation state

- Main contains the integrated ReviewRequired gate fix, unique token-efficiency migration `20260929010000`, distinct infrastructure fixes (`e36be451`), and combined AG-3 work (`abf4529b`) with migrations `20260930010000` and `20260930020000`. All 452 migration versions are unique.
- The original AG-3 checkouts still contain local source drafts. Their changes were combined and adapted on the integration branch; their dirty files were preserved instead of being silently discarded or recommitted as duplicate changes.
- The source-review branches remain separate. The larger branch held roughly 60 source paths at initial inspection and was receiving commits from another session. Rustfmt failed on remaining files in that branch; Rust tests are blocked by the 24 GiB free-space guard.
- Older Claude checkouts mainly show missing mirrored skill files and local `.playwright-mcp`, `.memoire`, or skill artifacts. Those paths were preserved because there is no evidence their deletions or local outputs should be committed.
- Main still has shared Beads ledger edits, seven deleted `agents/*.PNG` files, two unrelated root PNGs, and an SDK submodule pointer to local commit `f1b663b`. No fetched remote ref contains that SDK commit; recording the pointer in main before it is published could make a clone unable to fetch it.
- Regenerable build outputs were removed from two already integrated worktrees, raising free space from about 4.6 GiB to about 8 GiB. The PostgreSQL WAL archive and SQL backup were preserved at the user’s direction.

## Verification boundary

- Every worktree was enumerated and its tracked diff passed `git diff --check` at inspection time. This is whitespace validation, not a full behavioral review of every branch.
- Main `bash scripts/agent-red-squigglies.sh` passed; `node scripts/shared-tree-doctor.mjs --attribute` reported 0 fatal and 0 warning.
- The guarded Rust and SQLx runtime tests were not run for the AG-3 integration because available disk space remains below 24 GiB.
