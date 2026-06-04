#!/usr/bin/env bash
# Full 8-task Company OS meta-harness on local Ollama (Qwen3.5-4B chat).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

# shellcheck source=/dev/null
set -a && source "$REPO_ROOT/config/qwen3-ollama.env" && set +a
export HSM_MEMORY_RERANK_BRIDGE="${HSM_MEMORY_RERANK_BRIDGE:-0}"
export HSM_META_HARNESS_FORCE_WORKER=1

NEXT_URL="${NEXT_URL:-http://127.0.0.1:3050}"
HSM_URL="${HSM_URL:-http://127.0.0.1:3847}"
export NEXT_URL HSM_URL

# qwen3-ollama.env: 300s worker cap + 360s harness poll (restart stack after changing).
export HSM_OPERATOR_WORKER_TIMEOUT_SEC \
  HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS \
  HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS \
  HSM_META_HARNESS_PENDING_WORKER_WAIT_MS

curl -sfS "$NEXT_URL/" >/dev/null || {
  echo "error: Next not reachable at $NEXT_URL — start: bash scripts/company-os-up.sh" >&2
  exit 1
}
curl -sfS "$HSM_URL/api/company/health" >/dev/null || {
  echo "error: hsm_console not reachable at $HSM_URL" >&2
  exit 1
}

CHAT_TAG="${OLLAMA_MODEL:-openai/gpt-oss-120b:free}"
if ! ollama list 2>/dev/null | awk 'NR>1 {print $1}' | grep -E "^${CHAT_TAG}(:latest)?$" >/dev/null 2>&1; then
  echo "error: Ollama chat model '$CHAT_TAG' not installed." >&2
  echo "  Free disk space, then: bash scripts/ollama-pull-chat-model.sh" >&2
  echo "  Embedding already works: ollama pull qwen3-embedding:0.6b" >&2
  ollama list >&2 || true
  exit 1
fi

# Rerank bridge (embedding cosine) in background
if [[ "${HSM_MEMORY_RERANK_BRIDGE:-0}" == "1" ]]; then
  if ! curl -sfS -m 1 -X POST "${HSM_MEMORY_RERANK_URL:-http://127.0.0.1:8765/rerank}" \
    -H 'Content-Type: application/json' -d '{"query":"","candidates":[]}' >/dev/null 2>&1; then
    echo "Starting memory-rerank-bridge (ollama embed)…"
    python3 "$REPO_ROOT/scripts/memory-rerank-bridge.py" >/tmp/hsm-memory-rerank-bridge.log 2>&1 &
    BRIDGE_PID=$!
    trap 'kill "$BRIDGE_PID" 2>/dev/null || true' EXIT
    for _ in $(seq 1 20); do
      if curl -sfS -m 1 -X POST "${HSM_MEMORY_RERANK_URL}/rerank" \
        -H 'Content-Type: application/json' -d '{"query":"","candidates":[]}' >/dev/null 2>&1; then
        break
      fi
      sleep 0.25
    done
  fi
fi

. "$REPO_ROOT/scripts/meta-harness/ensure_venv.sh"
PYTHON="$(meta_harness_python "$REPO_ROOT")"

: "${MH_MIN_MEAN_SCORE:=0.6}"
: "${MH_MIN_FINALIZE_RATE:=0.65}"

echo "Meta-harness 8 tasks | Ollama chat=$CHAT_TAG embed=$HSM_EMBED_MODEL rerank=$HSM_MEMORY_RERANK_BACKEND"
exec "$PYTHON" scripts/meta-harness/meta_harness.py --tasks 8 \
  --min-mean-score "$MH_MIN_MEAN_SCORE" \
  --min-finalize-rate "$MH_MIN_FINALIZE_RATE"
