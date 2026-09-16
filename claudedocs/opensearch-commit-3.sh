#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -f .git/index.lock ]] && ! pgrep -f "git (commit|add|rebase|merge|update-index|apply)" >/dev/null && rm -f .git/index.lock
git add docs/company-os/OPENSEARCH_AGENT_TRACES.md
git diff --cached --stat
git commit -q -m "docs(company-os): note that the memory-ledger time-zone migration is applied

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
git log --oneline -1
