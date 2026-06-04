#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ -f "${ROOT_DIR}/config/nemotron-sglang.env" ]]; then
  # shellcheck source=/dev/null
  set -a
  source "${ROOT_DIR}/config/nemotron-sglang.env"
  set +a
fi

MODEL="${HSM_AGENT_CHAT_MODEL:-nvidia/Nemotron-Labs-Diffusion-8B}"
BASE="${HSM_SGLANG_BASE_URL:-http://127.0.0.1:30000/v1}"
BASE="${BASE%/}"
if [[ "${BASE}" != */v1 ]]; then
  BASE="${BASE}/v1"
fi
ROOT="${BASE%/v1}"
API_KEY="${HSM_SGLANG_API_KEY:-local-sglang}"
PROMPT="${1:-Say OK, then name your decoding lane in five words or fewer.}"

echo "[nemotron-sglang-smoke] base=${BASE}"
echo "[nemotron-sglang-smoke] model=${MODEL}"
echo "[nemotron-sglang-smoke] hsm_decoding_mode=${HSM_NEMOTRON_DECODING_MODE:-linear_spec_lora}"

if ! curl -fsS "${ROOT}/health" >/dev/null 2>&1; then
  echo "[nemotron-sglang-smoke] /health unavailable, trying /v1/models..." >&2
  curl -fsS \
    -H "Authorization: Bearer ${API_KEY}" \
    "${BASE}/models" >/dev/null
fi

tmp="$(mktemp "${TMPDIR:-/tmp}/nemotron-sglang-smoke.XXXXXX.json")"
trap 'rm -f "${tmp}"' EXIT

start_ms="$(python3 -c 'import time; print(int(time.time() * 1000))')"
curl -fsS "${BASE}/chat/completions" \
  -H "Authorization: Bearer ${API_KEY}" \
  -H "Content-Type: application/json" \
  --data "$(MODEL="${MODEL}" PROMPT="${PROMPT}" python3 -c 'import json, os; print(json.dumps({"model": os.environ["MODEL"], "messages": [{"role": "user", "content": os.environ["PROMPT"]}], "max_tokens": 64, "temperature": 0.2, "stream": False}))')" \
  > "${tmp}"
end_ms="$(python3 -c 'import time; print(int(time.time() * 1000))')"

python3 - "${tmp}" "$((end_ms - start_ms))" <<'PY'
import json
import sys

path, latency_ms = sys.argv[1], sys.argv[2]
data = json.load(open(path))
choice = (data.get("choices") or [{}])[0]
message = choice.get("message") or {}
content = message.get("content") or message.get("reasoning") or ""
usage = data.get("usage") or {}
print(f"[nemotron-sglang-smoke] latency_ms={latency_ms}")
print(f"[nemotron-sglang-smoke] completion_tokens={usage.get('completion_tokens', 0)} total_tokens={usage.get('total_tokens', 0)}")
print("[nemotron-sglang-smoke] reply:")
print(str(content).strip())
PY
