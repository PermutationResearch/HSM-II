#!/usr/bin/env bash
# Step 5 workshop: rerun a few tasks after prompt tweak (compare job rewards).
#
# Usage (after editing instruction.md or HARBOR_INSTRUCTION=instruction.v2.md):
#   export OPENROUTER_API_KEY=...
#   bash scripts/harbor-workshop-rerun.sh
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="${HOME}/.local/bin:${PATH}"
AGENT="${HARBOR_AGENT:-terminus-2}"
MODEL="${HARBOR_MODEL:-openrouter/openai/gpt-oss-120b:free}"

if [[ -f "$REPO_ROOT/.env" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "$REPO_ROOT/.env"
  set +a
fi
: "${OPENROUTER_API_KEY:?OPENROUTER_API_KEY required}"

TASKS=(
  "eval/harbor-tasks/hsm-verdict-gate"
)
if [[ -d /tmp/terminal-bench-2/cancel-async-tasks ]]; then
  TASKS+=("/tmp/terminal-bench-2/cancel-async-tasks")
fi

JOB_PREFIX="${HARBOR_JOB_PREFIX:-workshop-rerun}"

for t in "${TASKS[@]}"; do
  slug="$(basename "$t")"
  echo "=== $slug ==="
  harbor run -p "$t" -a "$AGENT" -m "$MODEL" \
    --job-name "${JOB_PREFIX}-${slug}" \
    --n-concurrent 1 || true
done

echo ""
echo "Compare: harbor view ./jobs  (reward 1 = pass per trial)"
