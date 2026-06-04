#!/usr/bin/env bash
# Load the chat model into Ollama before meta-harness / worker smoke (avoids cold-start worker timeouts).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [[ -f "$REPO_ROOT/config/qwen3-ollama.env" ]]; then
  # shellcheck source=/dev/null
  set -a && source "$REPO_ROOT/config/qwen3-ollama.env" && set +a
fi

# Stale shell / .env may still export removed chat tags.
_stale_chat_tag() {
  case "$1" in
    qwen3.5:4b|huihui-qwen*|huihui_qwen*|*pmra*|*-pmra) return 0 ;;
  esac
  return 1
}
for _var in OLLAMA_MODEL HSM_AGENT_CHAT_MODEL HSM_QWEN3_OLLAMA_CHAT; do
  _val="${!_var:-}"
  if [[ -n "$_val" ]] && _stale_chat_tag "$_val"; then
    unset OLLAMA_MODEL HSM_AGENT_CHAT_MODEL HSM_QWEN3_OLLAMA_CHAT
    break
  fi
done

OLLAMA_URL="${OLLAMA_URL:-http://127.0.0.1:11434}"
OLLAMA_BASE="${OLLAMA_URL%/}"
MODEL="${OLLAMA_MODEL:-${HSM_AGENT_CHAT_MODEL:-${HSM_QWEN3_OLLAMA_CHAT:-}}}"
MAX_WAIT_SEC="${OLLAMA_PREWARM_MAX_SEC:-180}"

if [[ -z "$MODEL" ]]; then
  echo "error: set OLLAMA_MODEL to an installed local model before using ollama-prewarm." >&2
  exit 1
fi

if ! command -v curl >/dev/null 2>&1; then
  echo "error: curl required for ollama-prewarm" >&2
  exit 1
fi

if ! curl -sfS -m 3 "${OLLAMA_BASE}/api/tags" >/dev/null; then
  echo "error: Ollama not reachable at ${OLLAMA_BASE} (start: bash scripts/company-os-up.sh)" >&2
  exit 1
fi

# Embedding/rerank models share GPU with chat; unload them so the chat model is not starved (meta-harness symptom: 300s timeout, 0 tools).
if command -v ollama >/dev/null 2>&1; then
  for tag in "${HSM_EMBED_MODEL:-}" "${HSM_MEMORY_RERANK_OLLAMA_MODEL:-}" "${HSM_QWEN3_OLLAMA_EMBED:-qwen3-embedding:0.6b}"; do
    [[ -n "$tag" && "$tag" != "$MODEL" ]] || continue
    ollama stop "$tag" 2>/dev/null || true
  done
fi

echo "Prewarming Ollama chat model ${MODEL} (max ${MAX_WAIT_SEC}s)…"
if curl -sfS -m "${MAX_WAIT_SEC}" "${OLLAMA_BASE}/api/chat" \
  -H 'Content-Type: application/json' \
  -d "{\"model\":\"${MODEL}\",\"messages\":[{\"role\":\"user\",\"content\":\"Reply with exactly: ok\"}],\"stream\":false,\"options\":{\"num_predict\":8}}" \
  | grep -q '"message"'; then
  echo "Ollama prewarm OK (${MODEL})"
  exit 0
fi

echo "error: Ollama prewarm failed for ${MODEL} within ${MAX_WAIT_SEC}s" >&2
echo "  Check: ollama ps; bash scripts/ollama-pull-chat-model.sh; free GPU/RAM if another model is loaded." >&2
exit 1
