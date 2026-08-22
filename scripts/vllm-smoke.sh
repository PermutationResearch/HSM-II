#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

if [[ -f "${HSM_VLLM_ENV_FILE:-${ROOT_DIR}/config/vllm-serving.env}" ]]; then
  # shellcheck source=/dev/null
  set -a
  source "${HSM_VLLM_ENV_FILE:-${ROOT_DIR}/config/vllm-serving.env}"
  set +a
fi

role="${HSM_VLLM_ROLE:-standalone}"
if [[ "${role}" == "prefill" ]]; then
  echo "vllm-smoke: a prefill-only endpoint is not a standalone generation target; smoke the external router or decode endpoint" >&2
  exit 2
fi

model="${HSM_VLLM_MODEL:-${HSM_AGENT_CHAT_MODEL:?set HSM_VLLM_MODEL}}"
host="${HSM_VLLM_SMOKE_HOST:-${HSM_VLLM_HOST:-127.0.0.1}}"
[[ "${host}" == "0.0.0.0" ]] && host="127.0.0.1"
port="${HSM_VLLM_PORT:-8000}"
base="${HSM_VLLM_BASE_URL:-http://${host}:${port}/v1}"
base="${base%/}"
[[ "${base}" == */v1 ]] || base="${base}/v1"
root="${base%/v1}"
api_key="${HSM_VLLM_API_KEY:-local-vllm}"
prompt="${1:-Reply with exactly: HSM VLLM OK}"

echo "[vllm-smoke] role=${role} base=${base} model=${model}"
if ! curl -fsS "${root}/health" >/dev/null 2>&1; then
  curl -fsS -H "Authorization: Bearer ${api_key}" "${base}/models" >/dev/null
fi

tmp="$(mktemp "${TMPDIR:-/tmp}/hsm-vllm-smoke.XXXXXX.json")"
trap 'rm -f "${tmp}"' EXIT
start_ms="$(python3 -c 'import time; print(int(time.time() * 1000))')"
curl -fsS "${base}/chat/completions" \
  -H "Authorization: Bearer ${api_key}" \
  -H "Content-Type: application/json" \
  --data "$(MODEL="${model}" PROMPT="${prompt}" python3 -c 'import json, os; print(json.dumps({"model":os.environ["MODEL"],"messages":[{"role":"user","content":os.environ["PROMPT"]}],"max_tokens":32,"temperature":0,"stream":False}))')" \
  > "${tmp}"
end_ms="$(python3 -c 'import time; print(int(time.time() * 1000))')"

python3 - "${tmp}" "$((end_ms - start_ms))" <<'PY'
import json, sys
path, latency_ms = sys.argv[1], sys.argv[2]
with open(path, encoding="utf-8") as handle:
    data = json.load(handle)
choices = data.get("choices") or []
if not choices:
    raise SystemExit("vllm-smoke: response contains no choices")
message = choices[0].get("message") or {}
content = message.get("content") or message.get("reasoning") or ""
if not str(content).strip():
    raise SystemExit("vllm-smoke: response content is empty")
usage = data.get("usage") or {}
print(f"[vllm-smoke] latency_ms={latency_ms}")
print(f"[vllm-smoke] completion_tokens={usage.get('completion_tokens', 0)} total_tokens={usage.get('total_tokens', 0)}")
print("[vllm-smoke] reply:")
print(str(content).strip())
PY
