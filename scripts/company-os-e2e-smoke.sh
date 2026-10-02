#!/usr/bin/env bash
# Curl smoke: health, runtime activity, optional lease + run-telemetry + hypergraph, SSE sample,
# and optional company-console agent-chat probes.
# Usage: HSM_CONSOLE_URL=http://127.0.0.1:3847 HSM_COMPANY_CONSOLE_URL=http://127.0.0.1:3050 bash scripts/company-os-e2e-smoke.sh
# Optional: HSM_E2E_TASK_ID=<uuid> to skip auto-pick of first task.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
WEB_BASE="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:3050}"
WEB_BASE="${WEB_BASE%/}"

wait_for_api_health() {
  local max_secs="${1:-60}"
  local i
  for i in $(seq 1 "$max_secs"); do
    if curl -sfS -m 3 "$BASE/api/company/health" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  return 1
}

ensure_api_up() {
  if wait_for_api_health 2; then
    return 0
  fi
  if [[ "${HSM_E2E_AUTO_UP:-1}" != "1" ]]; then
    echo "curl_failed=1 (API not running at $BASE; start with: bash scripts/company-os-up.sh)" >&2
    exit 1
  fi
  echo "API is down at $BASE; auto-starting Company OS (HSM_E2E_AUTO_UP=1)…" >&2
  (
    cd "$ROOT"
    HSM_OPERATOR_CHAT_WORKER_FIRST="${HSM_OPERATOR_CHAT_WORKER_FIRST:-1}" \
      bash scripts/company-os-up.sh
  ) >/tmp/hsm-company-os-up.e2e.log 2>&1 &
  local up_pid=$!
  echo "company-os-up started (pid=$up_pid), waiting for health…" >&2
  local max_wait="${HSM_E2E_HEALTH_WAIT_SECS:-180}"
  local i
  for i in $(seq 1 "$max_wait"); do
    if curl -sfS -m 3 "$BASE/api/company/health" >/dev/null 2>&1; then
      return 0
    fi
    if ! kill -0 "$up_pid" >/dev/null 2>&1; then
      echo "error: auto-start process exited before API became healthy." >&2
      echo "tail: /tmp/hsm-company-os-up.e2e.log" >&2
      tail -n 80 /tmp/hsm-company-os-up.e2e.log >&2 || true
      exit 1
    fi
    sleep 1
  done
  if ! wait_for_api_health 2; then
    echo "error: API still not healthy at $BASE after auto-start." >&2
    echo "tail: /tmp/hsm-company-os-up.e2e.log" >&2
    tail -n 80 /tmp/hsm-company-os-up.e2e.log >&2 || true
    exit 1
  fi
}

ensure_api_up

echo "=== GET $BASE/api/company/health ==="
curl -sfS -m 5 "$BASE/api/company/health" | head -c 800
echo ""
echo "=== GET $BASE/api/company/runtime/activity ==="
curl -sfS -m 5 "$BASE/api/company/runtime/activity" | head -c 800 || true
echo ""
echo "=== GET $BASE/api/console/graph/hypergraph ==="
curl -sfS -m 5 "$BASE/api/console/graph/hypergraph" | head -c 800 || true
echo ""

if command -v python3 &>/dev/null; then
  CID="$(curl -sfS -m 8 "$BASE/api/company/companies" | python3 -c "import json,sys; d=json.load(sys.stdin); print(d['companies'][0]['id'] if d.get('companies') else '')" || true)"
  TID="${HSM_E2E_TASK_ID:-}"
  PERSONA="${HSM_E2E_PERSONA:-}"
  if [[ -z "$TID" && -n "$CID" ]]; then
    TASK_JSON="$(curl -sfS -m 8 "$BASE/api/company/companies/$CID/tasks" || true)"
    TID="$(printf '%s' "$TASK_JSON" | python3 -c "import json,sys; d=json.load(sys.stdin); a=d if isinstance(d,list) else d.get('tasks',d.get('items',[])); print(a[0]['id'] if a else '')" || true)"
    if [[ -z "$PERSONA" ]]; then
      PERSONA="$(printf '%s' "$TASK_JSON" | python3 -c "import json,sys; d=json.load(sys.stdin); a=d if isinstance(d,list) else d.get('tasks',d.get('items',[])); print((a[0].get('owner_persona') or 'operator') if a else 'operator')" || true)"
    fi
  fi
  if [[ -n "$TID" ]]; then
    echo "=== E2E task $TID: checkout (lease) ==="
    curl -sfS -m 10 -X POST "$BASE/api/company/tasks/$TID/checkout" \
      -H 'Content-Type: application/json' \
      -d '{"agent_ref":"e2e-smoke-operator","ttl_sec":3600}' | head -c 1200 || echo "(checkout failed — task may be leased)"
    echo ""
    echo "=== E2E POST .../tasks/$TID/run-telemetry (append log) ==="
    curl -sfS -m 10 -X POST "$BASE/api/company/tasks/$TID/run-telemetry" \
      -H 'Content-Type: application/json' \
      -d '{"run_status":"running","tool_calls":1,"log_append":"e2e-smoke: operator → lease → run-telemetry\n"}' | head -c 1200 || true
    echo ""
    echo "=== GET hypergraph again after telemetry ==="
    curl -sfS -m 5 "$BASE/api/console/graph/hypergraph" | head -c 800 || true
    echo ""
    echo "=== E2E release checkout ==="
    curl -sfS -m 10 -X POST "$BASE/api/company/tasks/$TID/release" \
      -H 'Content-Type: application/json' \
      -d '{"actor":"e2e-smoke-operator"}' | head -c 800 || true
    echo ""
    echo "=== POST $WEB_BASE/api/agent-chat-reply (plain chat) ==="
    curl -sfS -m 30 -X POST "$WEB_BASE/api/agent-chat-reply" \
      -H 'Content-Type: application/json' \
      -d "{\"taskId\":\"$TID\",\"companyId\":\"$CID\",\"persona\":\"${PERSONA:-operator}\",\"notes\":[{\"at\":\"2026-04-12T00:00:00Z\",\"actor\":\"operator\",\"text\":\"Say hello in one sentence.\"}]}" \
      | head -c 1200 || true
    echo ""
    echo "=== POST $WEB_BASE/api/agent-chat-reply/stream (worker dispatch probe) ==="
    curl -sN -m 20 -X POST "$WEB_BASE/api/agent-chat-reply/stream" \
      -H 'Content-Type: application/json' \
      -d "{\"taskId\":\"$TID\",\"companyId\":\"$CID\",\"persona\":\"${PERSONA:-operator}\",\"notes\":[{\"at\":\"2026-04-12T00:00:01Z\",\"actor\":\"operator\",\"text\":\"run pwd and then explain what directory you are in\"}]}" \
      | head -c 2200 || true
    echo ""
  else
    echo "=== E2E lease/telemetry skipped (no task id; set HSM_E2E_TASK_ID) ==="
  fi
else
  echo "=== python3 not found; skipping lease/telemetry auto-pick ==="
fi

if [[ -n "${CID:-}" ]]; then
  echo "=== GET $BASE/api/company/companies/$CID/runtime/events/stream (first bytes, 5s max; idle may yield nothing) ==="
  curl -sN -m 5 -H 'Accept: text/event-stream' \
    ${HSM_COMPANY_PRINCIPAL_TOKEN:+-H "x-hsm-principal-token: $HSM_COMPANY_PRINCIPAL_TOKEN"} \
    "$BASE/api/company/companies/$CID/runtime/events/stream" | head -c 600 || true
else
  echo "=== runtime event stream skipped (no company id) ==="
fi
echo ""
