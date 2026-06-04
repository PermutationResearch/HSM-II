#!/usr/bin/env bash
# Install an explicitly selected local Ollama chat model for the optional Ollama lane.
#
# Usage:
#   bash scripts/ollama-pull-chat-model.sh
#   bash scripts/ollama-pull-chat-model.sh --remove-legacy
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=/dev/null
[[ -f "$REPO_ROOT/config/qwen3-ollama.env" ]] && set -a && source "$REPO_ROOT/config/qwen3-ollama.env" && set +a

TAG="${HSM_QWEN3_OLLAMA_CHAT:-${OLLAMA_MODEL:-}}"
REMOVE_LEGACY=0

for arg in "$@"; do
  case "$arg" in
    --remove-legacy) REMOVE_LEGACY=1 ;;
    -h|--help)
      sed -n '1,12p' "$0"
      exit 0
      ;;
  esac
done

ollama_tag_exists() {
  local name="$1"
  ollama list 2>/dev/null | awk 'NR>1 {print $1}' | grep -E "^${name}(:latest)?$" >/dev/null 2>&1
}

if ! command -v ollama >/dev/null 2>&1; then
  echo "error: ollama CLI not found" >&2
  exit 1
fi

if [[ -z "$TAG" ]]; then
  echo "error: set OLLAMA_MODEL to the local model tag you intend to install." >&2
  echo "Company OS defaults to OpenRouter free and does not require a local chat model." >&2
  exit 1
fi

if [[ "$REMOVE_LEGACY" == "1" ]]; then
  echo "=== Removing legacy PMRA / stock chat tags ==="
  for legacy in \
    huihui-qwen35-4b-pmra \
    "hf.co/Asystemoffields/Huihui-Qwen3.5-4B-Abliterated-PMRA-GGUF:latest" \
    qwen3.5:4b; do
    if ollama_tag_exists "$legacy"; then
      ollama rm "$legacy" 2>/dev/null || true
    fi
  done
fi

echo "=== Pulling Ollama chat model: $TAG ==="
ollama pull "$TAG"

if ! ollama_tag_exists "$TAG"; then
  echo "error: '$TAG' not found after pull" >&2
  ollama list >&2 || true
  exit 1
fi

echo ""
ollama list | grep -F -e "$TAG" -e "NAME" || ollama list
echo ""
echo "Use tag: $TAG"
echo "Next: bash scripts/company-os-harness.sh up && bash scripts/company-os-harness.sh smoke"
