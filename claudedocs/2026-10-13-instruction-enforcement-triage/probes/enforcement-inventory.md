# Existing mechanical enforcement in /Users/cno/hyper-stigmergic-morphogenesisII (as of 2026-10-13)

## git pre-commit (.githooks/pre-commit -> scripts/check-before-commit.sh -> .pre-commit-config.yaml, staged files only, blocking)
check-merge-conflict, check-case-conflict, check-added-large-files, check-yaml, check-toml, check-json,
ruff-check, shellcheck, gitleaks, rustfmt, console-oxlint.
Also advisory (non-blocking): scripts/complexity-signal.mjs; opt-in rust-complexity-signal.mjs.

## git pre-push (.githooks/pre-push -> scripts/check-before-push.sh, blocking)
Same pre-commit hooks over branch diff vs origin/main; gitleaks over commits; console tsc --noEmit;
services/* tsc --noEmit for touched services; optional --rust gated cargo check --lib.

## Claude Code PreToolUse/PostToolUse (.claude/settings.json, matcher .*)
python3 .codex/hooks/company_os_governance_hook.py pre|post
 - First runs trauma_guard: Bash command regex-matched against .cass/traumas.jsonl (and ~/.cass-memory/traumas.jsonl, absent).
   Match -> deny with the trauma's human_message. ONE active rule today:
   \bgit\s+(?:checkout\s+(?:--(\s|$)|\.)|restore\b|reset\s+--hard\b|clean\s+-[A-Za-z]*f)  (shared checkout clobber, 2026-08-19)
 - Then Company OS authority admission for cost/VCS/high-stakes commands (git push, skill/memory writes...) when a task context is configured.
Adding a new command-level block = append one JSONL line to .cass/traumas.jsonl (fields: status "active", pattern regex, trigger_event.human_message).

## Not wired as a hook (runs only if someone invokes it)
scripts/agent-red-squigglies.sh (warning-only; header says "Designed for PostToolUse hooks" but no Claude hook calls it;
 invoked only by scripts/company-os-market-readiness.sh and scripts/eval_scheduler.sh). It checks: TS escape hatches,
 NUL bytes in changed text files, eval-scheduler heartbeat staleness, dev port drift, package-manager drift,
 tests-move-with-source nudge, generated files have --check verifier, raw `br` mutation warnings, product path leaking lab internals,
 onboarding needs browser harness evidence, MCP-vs-skill preference.
scripts/shared-tree-doctor.mjs --attribute (manual).
node scripts/verify-beads-ranking-consistency.mjs, scripts/beads-verification-gates.mjs (manual).

## User-global Claude hooks (~/.claude/settings.json) — context tooling only, not repo rules
ctx read-guard, bash-compress, read-record, loop-detect, quality-nudge.
