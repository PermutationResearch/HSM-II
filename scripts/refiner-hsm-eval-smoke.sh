#!/usr/bin/env bash
# Run hsm-eval (real LLM baseline + HSM) then refiner-jsonl-pass on the emitted turns_hsm.jsonl.
#
# Requires: Rust toolchain + at least one reachable LLM provider:
#   OPENAI_API_KEY, ANTHROPIC_API_KEY, OPENROUTER_API_KEY, or a running Ollama server.
#
# Usage:
#   bash scripts/refiner-hsm-eval-smoke.sh
#   HSM_REFINER_EVAL_OUT=/tmp/my_eval bash scripts/refiner-hsm-eval-smoke.sh
#
# Model: same as other eval binaries (see src/eval/mod.rs eval_llm_model_from_env).
# If Ollama is the only reachable provider and no model override is set, this script selects
# the first installed `ollama list` model instead of falling through to an uninstalled fallback.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

load_dotenv_for_smoke() {
  [[ -f .env ]] || return 0
  python3 - <<'PY'
import os
import shlex

keys = {
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_BASE_URL",
    "OPENROUTER_API_KEY",
    "OPENROUTER_API_BASE",
    "DEFAULT_LLM_MODEL",
    "OLLAMA_MODEL",
    "OLLAMA_URL",
    "OLLAMA_HOST",
    "HSM_LLM_PROVIDER_ORDER",
}

with open(".env", encoding="utf-8") as f:
    for raw in f:
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export "):].strip()
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        key = key.strip()
        if key not in keys or os.environ.get(key):
            continue
        value = value.strip()
        try:
            parts = shlex.split(value, comments=False, posix=True)
            value = parts[0] if len(parts) == 1 else value
        except ValueError:
            value = value.strip("'\"")
        print(f"export {key}={shlex.quote(value)}")
PY
}

curl_ok() {
  curl -fsS --connect-timeout 3 --max-time 8 "$@" >/dev/null 2>&1
}

first_ollama_model() {
  command -v ollama >/dev/null 2>&1 || return 1
  ollama list 2>/dev/null | awk 'NR == 2 && $1 != "" { print $1; exit }'
}

append_provider() {
  local provider="$1"
  if [[ -z "${REACHABLE_PROVIDERS}" ]]; then
    REACHABLE_PROVIDERS="$provider"
  else
    REACHABLE_PROVIDERS="${REACHABLE_PROVIDERS},${provider}"
  fi
}

probe_llm_providers() {
  REACHABLE_PROVIDERS=""

  if [[ -n "${OPENAI_API_KEY:-}" ]]; then
    local base="${OPENAI_BASE_URL:-https://api.openai.com/v1}"
    if curl_ok -H "Authorization: Bearer ${OPENAI_API_KEY}" "${base%/}/models"; then
      append_provider "openai"
      echo "==> provider reachable: openai"
    else
      echo "==> provider unreachable: openai (${base%/})" >&2
    fi
  fi

  if [[ -n "${OPENROUTER_API_KEY:-}" ]]; then
    local base="${OPENROUTER_API_BASE:-https://openrouter.ai/api/v1}"
    if curl_ok -H "Authorization: Bearer ${OPENROUTER_API_KEY}" "${base%/}/models"; then
      append_provider "openrouter"
      echo "==> provider reachable: openrouter"
    else
      echo "==> provider unreachable: openrouter (${base%/})" >&2
    fi
  fi

  if [[ -n "${ANTHROPIC_API_KEY:-}" ]]; then
    local base="${ANTHROPIC_BASE_URL:-https://api.anthropic.com/v1}"
    if curl_ok -H "x-api-key: ${ANTHROPIC_API_KEY}" -H "anthropic-version: 2023-06-01" "${base%/}/models"; then
      append_provider "anthropic"
      echo "==> provider reachable: anthropic"
    else
      echo "==> provider unreachable: anthropic (${base%/})" >&2
    fi
  fi

  if command -v ollama >/dev/null 2>&1; then
    export OLLAMA_URL="${OLLAMA_URL:-${OLLAMA_HOST:-http://localhost:11434}}"
    if curl_ok "${OLLAMA_URL%/}/api/tags"; then
      if [[ -z "${DEFAULT_LLM_MODEL:-}" && -z "${OLLAMA_MODEL:-}" ]]; then
        local detected_model
        detected_model="$(first_ollama_model || true)"
        if [[ -n "$detected_model" ]]; then
          export OLLAMA_MODEL="$detected_model"
          echo "==> using first installed Ollama model: $OLLAMA_MODEL"
        fi
      fi
      append_provider "ollama"
      echo "==> provider reachable: ollama (${OLLAMA_URL%/})"
    else
      echo "==> provider unreachable: ollama (${OLLAMA_URL%/})" >&2
    fi
  fi

  [[ -n "$REACHABLE_PROVIDERS" ]]
}

eval "$(load_dotenv_for_smoke)"

if ! probe_llm_providers; then
  echo "refiner-hsm-eval-smoke: no reachable LLM provider found." >&2
  echo "  Set a working OPENAI_API_KEY, ANTHROPIC_API_KEY, or OPENROUTER_API_KEY, or run Ollama at OLLAMA_URL / http://localhost:11434." >&2
  exit 2
fi

export HSM_LLM_PROVIDER_ORDER="$REACHABLE_PROVIDERS"
echo "==> HSM_LLM_PROVIDER_ORDER=$HSM_LLM_PROVIDER_ORDER"

OUT="${HSM_REFINER_EVAL_OUT:-target/refiner_hsm_eval_smoke}"
rm -rf "$OUT"
mkdir -p "$OUT"

echo "==> hsm-eval (memory, limit 1, --verbose) → $OUT"
bash scripts/cargo-reliable.sh run --bin hsm-eval -- \
  --suite memory \
  --limit 1 \
  --artifacts "$OUT" \
  --verbose

JSONL="$(find "$OUT" -name turns_hsm.jsonl -type f 2>/dev/null | head -1 || true)"
if [[ -z "$JSONL" || ! -f "$JSONL" ]]; then
  echo "refiner-hsm-eval-smoke: no turns_hsm.jsonl under $OUT" >&2
  find "$OUT" -type f 2>/dev/null | head -30 >&2 || true
  exit 1
fi

LINES="$(wc -l < "$JSONL" | tr -d ' ')"
echo "==> found $JSONL ($LINES lines)"

# Short traces (e.g. 4 turns) never hit W=10,F=50; use small W,F so at least one tick fires.
W="${HSM_REFINER_W:-2}"
F="${HSM_REFINER_F:-2}"
if [[ "$LINES" -le "$W" ]]; then
  W=0
  F=1
fi

DELTA_DIR="$OUT/refiner_deltas"
mkdir -p "$DELTA_DIR"
echo "==> refiner-jsonl-pass.py --W $W --F $F → $DELTA_DIR"
python3 scripts/refiner-jsonl-pass.py "$JSONL" --out-dir "$DELTA_DIR" --W "$W" --F "$F"

echo "==> deltas:"
ls -la "$DELTA_DIR" 2>/dev/null || echo "(none)"
