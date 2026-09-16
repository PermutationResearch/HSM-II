#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -f .git/index.lock ]] && ! pgrep -f "git (commit|add|rebase|merge|update-index|apply)" >/dev/null && rm -f .git/index.lock
git add scripts/meta-harness/kpi_verifier.py scripts/meta-harness/test_kpi_verifier_judge.py docs/company-os/eval-pack-and-scoring-contract.md
git diff --cached --stat
git commit -q -F - <<'MSG'
feat(eval): judge scorer grades with the model Company OS runs on

Resolve the judge model through Company OS instead of a standalone pin:
operator override, else the company's active governed model
(GET models/active), else the model the desktop lane used on its latest
completed turn (runtime_turn_completed provider + effective_model). Free
routes are skipped with a recorded reason. Dispatch by provider: OpenRouter
HTTP, Ollama HTTP, and claude-code through the claude CLI (print mode, one
turn, no tools, grader system prompt). Provenance records model, provider
and source. 11 judge tests; live claude CLI call verified.

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>
MSG
git log --oneline -1
