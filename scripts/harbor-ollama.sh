#!/usr/bin/env bash
# Harbor task run using an explicitly selected local Ollama model.
#
# Prerequisites:
#   bash scripts/ollama-pull-chat-model.sh
#   ollama pull qwen3-embedding:0.6b
#   Docker Desktop running
#   uv tool install harbor  (or pip install harbor)
#   (first run installs botocore into the harbor venv — silences LiteLLM AWS preload warnings)
#
# Usage:
#   bash scripts/harbor-ollama.sh
#   bash scripts/harbor-ollama.sh eval/harbor-tasks/hsm-verdict-gate
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/ensure-harbor-litellm-deps.sh
source "$REPO_ROOT/scripts/ensure-harbor-litellm-deps.sh"
# shellcheck source=/dev/null
[[ -f "$REPO_ROOT/config/qwen3-ollama.env" ]] && set -a && source "$REPO_ROOT/config/qwen3-ollama.env" && set +a

TASK_PATH="${1:-eval/harbor-tasks/hsm-verdict-gate}"
AGENT="${HARBOR_AGENT:-terminus-2}"
MODEL="${HARBOR_MODEL:-${OLLAMA_MODEL:+ollama/${OLLAMA_MODEL}}}"
JOB_NAME="${HARBOR_JOB_NAME:-hsm-ollama-$(date +%H%M%S)}"

if [[ -z "$MODEL" ]]; then
  echo "error: set HARBOR_MODEL=ollama/<installed-local-model> before using this optional lane." >&2
  exit 1
fi
resolve_ollama_api_base() {
  local preset="${OLLAMA_API_BASE:-}"
  # Harbor terminus-2 / LiteLLM call Ollama from the macOS/Linux host process, not from task containers.
  # qwen3-ollama.env uses host.docker.internal for Company OS *containers*; remap here for Harbor CLI runs.
  if [[ -z "$preset" ]] || [[ "$preset" == *host.docker.internal* ]] || [[ "$preset" == *host.lima.internal* ]]; then
    if curl -sf --max-time 2 http://127.0.0.1:11434/api/tags >/dev/null 2>&1; then
      echo "http://127.0.0.1:11434"
      return
    fi
  fi
  if [[ -n "$preset" ]]; then
    echo "$preset"
    return
  fi
  echo "http://127.0.0.1:11434"
}

OLLAMA_API_BASE="$(resolve_ollama_api_base)"

if ! command -v ollama >/dev/null 2>&1; then
  echo "error: ollama CLI not found" >&2
  exit 1
fi

CHAT_TAG="${MODEL#ollama/}"
if ! ollama list 2>/dev/null | awk 'NR>1 {print $1}' | grep -E "^${CHAT_TAG}(:latest)?$" >/dev/null 2>&1; then
  echo "error: Ollama model '$CHAT_TAG' not installed. Run: bash scripts/ollama-pull-chat-model.sh" >&2
  ollama list >&2 || true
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
echo "Harbor Ollama run"
echo "  task:           $TASK_PATH"
echo "  agent:          $AGENT"
echo "  model:          $MODEL"
echo "  ollama_api:     $OLLAMA_API_BASE"
echo "  job:            $JOB_NAME"
echo ""

export OLLAMA_API_BASE

exec harbor run \
  -p "$TASK_PATH" \
  -a "$AGENT" \
  -m "$MODEL" \
  --job-name "$JOB_NAME" \
  --n-concurrent 1
