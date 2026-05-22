#!/usr/bin/env bash
# Run Harbor with --agent claude-code routed through OpenRouter (free or paid model).
#
# Requires: Docker, `claude` CLI on PATH, OPENROUTER_API_KEY in env or repo .env
#
# Usage:
#   bash scripts/harbor-claude-code-openrouter.sh
#   bash scripts/harbor-claude-code-openrouter.sh /tmp/terminal-bench-2/cancel-async-tasks
#   HARBOR_MODEL=openai/gpt-oss-120b:free bash scripts/harbor-claude-code-openrouter.sh eval/harbor-tasks/hsm-verdict-gate
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/ensure-harbor-litellm-deps.sh
source "$REPO_ROOT/scripts/ensure-harbor-litellm-deps.sh"
TASK_PATH="${1:-eval/harbor-tasks/hsm-verdict-gate}"
MODEL="${HARBOR_MODEL:-openai/gpt-oss-120b:free}"
JOB_NAME="${HARBOR_JOB_NAME:-harbor-claude-or-$(date +%H%M%S)}"

if [[ -f "$REPO_ROOT/.env" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "$REPO_ROOT/.env"
  set +a
fi

: "${OPENROUTER_API_KEY:?Set OPENROUTER_API_KEY in env or repo .env}"

export ANTHROPIC_API_KEY="${ANTHROPIC_API_KEY:-$OPENROUTER_API_KEY}"
export ANTHROPIC_BASE_URL="${ANTHROPIC_BASE_URL:-https://openrouter.ai/api/v1}"

export PATH="${HOME}/.local/bin:${PATH}"
command -v harbor >/dev/null 2>&1 || { echo "error: harbor not found (uv tool install harbor)" >&2; exit 1; }
ensure_harbor_litellm_deps
command -v claude >/dev/null 2>&1 || {
  echo "error: claude CLI not on PATH (install Claude Code: https://docs.anthropic.com/en/docs/claude-code)" >&2
  exit 1
}
docker info >/dev/null 2>&1 || { echo "error: start Docker Desktop first" >&2; exit 1; }

cd "$REPO_ROOT"
echo "Harbor claude-code + OpenRouter"
echo "  task:  $TASK_PATH"
echo "  model: $MODEL (via ANTHROPIC_BASE_URL=$ANTHROPIC_BASE_URL)"
echo "  job:   $JOB_NAME"
echo ""

exec harbor run \
  -p "$TASK_PATH" \
  -a claude-code \
  -m "$MODEL" \
  --job-name "$JOB_NAME" \
  --n-concurrent 1
