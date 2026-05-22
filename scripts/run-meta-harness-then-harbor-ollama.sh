#!/usr/bin/env bash
# Meta-harness (8 tasks) then Harbor hsm-verdict-gate on local Ollama.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"
LOG="${LOG:-/tmp/hsm-meta-harness-then-harbor.log}"

exec > >(tee -a "$LOG") 2>&1
echo "=== $(date -u +%Y-%m-%dT%H:%M:%SZ) meta-harness + harbor ==="

echo "--- meta-harness (8 tasks) ---"
bash "$REPO_ROOT/scripts/run-meta-harness-ollama-8.sh"
MH_EXIT=$?
echo "meta-harness exit: $MH_EXIT"

if ! docker info >/dev/null 2>&1; then
  echo "error: Docker required for Harbor — start Docker Desktop and re-run:" >&2
  echo "  bash scripts/harbor-ollama.sh" >&2
  exit "${MH_EXIT:-1}"
fi

echo "--- harbor (hsm-verdict-gate) ---"
bash "$REPO_ROOT/scripts/harbor-ollama.sh" eval/harbor-tasks/hsm-verdict-gate
HARBOR_EXIT=$?
echo "harbor exit: $HARBOR_EXIT"

exit $(( MH_EXIT != 0 ? MH_EXIT : HARBOR_EXIT ))
