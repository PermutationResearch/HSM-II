#!/usr/bin/env bash
# Run a Harbor task with an OpenRouter *free* model via terminus-2.
#
# Usage:
#   export OPENROUTER_API_KEY=sk-or-v1-...
#   bash scripts/harbor-openrouter-free.sh
#   bash scripts/harbor-openrouter-free.sh eval/harbor-tasks/hsm-verdict-gate
#   HARBOR_MODEL=openrouter/qwen/qwen3-coder:free bash scripts/harbor-openrouter-free.sh /tmp/terminal-bench-2/cancel-async-tasks
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/ensure-harbor-litellm-deps.sh
source "$REPO_ROOT/scripts/ensure-harbor-litellm-deps.sh"
TASK_PATH="${1:-eval/harbor-tasks/hsm-verdict-gate}"
AGENT="${HARBOR_AGENT:-terminus-2}"
MODEL="${HARBOR_MODEL:-openrouter/openai/gpt-oss-120b:free}"
JOB_NAME="${HARBOR_JOB_NAME:-hsm-or-free-$(date +%H%M%S)}"

if [[ -z "${OPENROUTER_API_KEY:-}" ]]; then
  echo "error: set OPENROUTER_API_KEY (https://openrouter.ai/keys)" >&2
  exit 1
fi

if ! command -v harbor >/dev/null 2>&1; then
  export PATH="${HOME}/.local/bin:${PATH}"
fi
command -v harbor >/dev/null 2>&1 || {
  echo "error: harbor not found; run: uv tool install harbor" >&2
  exit 1
}

ensure_harbor_litellm_deps

if ! docker info >/dev/null 2>&1; then
  echo "error: Docker is required (Docker Desktop must be running)" >&2
  exit 1
fi

cd "$REPO_ROOT"
echo "Harbor OpenRouter free run"
echo "  task:  $TASK_PATH"
echo "  agent: $AGENT"
echo "  model: $MODEL"
echo "  job:   $JOB_NAME"
echo ""

exec harbor run \
  -p "$TASK_PATH" \
  -a "$AGENT" \
  -m "$MODEL" \
  --job-name "$JOB_NAME" \
  --n-concurrent 1
