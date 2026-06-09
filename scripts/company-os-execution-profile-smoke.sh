#!/usr/bin/env bash
# Fast verification for execution profiles (Auto / harness / fallback).
#
#   npm run test:execution-profiles   (pure routing, no stack)
#   bash scripts/company-os-execution-profile-smoke.sh
#
# Optional:
#   HSM_EXEC_PROFILE_AUTO_UP=1   Start company-os-up when API/console are down
#   HSM_EXEC_PROFILE_SKIP_UNIT=1 Skip Node unit tests
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
WEB="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:3050}"
WEB="${WEB%/}"

wait_for_url() {
  local url="$1" max="${2:-120}" i
  for i in $(seq 1 "$max"); do
    if curl -sfS -m 3 "$url" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  return 1
}

if [[ "${HSM_EXEC_PROFILE_SKIP_UNIT:-0}" != "1" ]]; then
  echo "=== [1/4] execution-profiles unit tests ==="
  (cd "$ROOT/web/company-console" && npm run test:execution-profiles)
fi

if ! wait_for_url "$BASE/api/company/health" 3 || ! wait_for_url "$WEB/api/agent-chat-runtime" 3; then
  if [[ "${HSM_EXEC_PROFILE_AUTO_UP:-0}" != "1" ]]; then
    echo "error: Company OS not reachable (API or console)." >&2
    echo "  bash scripts/company-os-up.sh" >&2
    echo "  or: HSM_EXEC_PROFILE_AUTO_UP=1 bash scripts/company-os-execution-profile-smoke.sh" >&2
    exit 1
  fi
  echo "=== Starting company-os-up (log: /tmp/hsm-exec-profile-up.log) ==="
  bash "$ROOT/scripts/company-os-up.sh" >/tmp/hsm-exec-profile-up.log 2>&1 &
  echo "pid=$!"
fi

echo "=== [2/4] Waiting for API + console ==="
wait_for_url "$BASE/api/company/health" "${HSM_EXEC_PROFILE_WAIT_SECS:-240}"
wait_for_url "$WEB/api/agent-chat-runtime" "${HSM_EXEC_PROFILE_WAIT_SECS:-240}"
echo "ok: API=$BASE console=$WEB"

echo "=== [3/4] Execution registry ==="
REG_JSON="$(curl -sfS -m 10 "$WEB/api/company/execution/registry")"
python3 -c "
import json, sys
p = json.loads(sys.argv[1])
backs = p.get('backends') or []
assert backs, 'registry missing backends'
ids = {b.get('id') for b in backs}
assert 'native_hermes' in ids or any(b.get('id') for b in backs), backs
print('ok: registry backends=', ', '.join(sorted(str(b.get('id')) for b in backs if b.get('id'))))
" "$REG_JSON"

echo "=== [4/4] Stream emits execution_lane phase (Auto cookie) ==="
WEB="$WEB" BASE="$BASE" python3 <<'PY'
import json, os, sys, time, urllib.parse, urllib.request

web = os.environ["WEB"].rstrip("/")
base = os.environ["BASE"].rstrip("/")

def get_json(url):
    with urllib.request.urlopen(url, timeout=15) as r:
        return json.load(r)

def post_json(url, body, headers=None):
    h = {"Content-Type": "application/json"}
    if headers:
        h.update(headers)
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers=h, method="POST")
    with urllib.request.urlopen(req, timeout=15) as r:
        return json.load(r)

companies = get_json(base + "/api/company/companies").get("companies", [])
if not companies:
    slug = f"exec-profile-smoke-{int(time.time())}"
    created = post_json(base + "/api/company/companies", {
        "slug": slug,
        "display_name": "Execution profile smoke",
        "hsmii_home": os.getcwd(),
    })
    company_id = (created.get("company") or {}).get("id", "")
else:
    company_id = companies[0]["id"]

tasks_payload = get_json(f"{base}/api/company/companies/{company_id}/tasks")
tasks = tasks_payload if isinstance(tasks_payload, list) else tasks_payload.get("tasks", tasks_payload.get("items", []))
if tasks:
    task_id = tasks[0]["id"]
else:
    created = post_json(f"{base}/api/company/companies/{company_id}/tasks", {
        "title": "Execution profile smoke",
        "specification": "Smoke only — emit execution_lane phase.",
        "owner_persona": "operator",
        "priority": 1,
    })
    task = created.get("task") or created.get("row") or created
    task_id = task.get("id", "")

cookie = 'hsm_execution_profile=' + urllib.parse.quote(json.dumps({"profileId": "auto"}))
body = {
    "taskId": task_id,
    "companyId": company_id,
    "persona": "operator",
    "forceWorkerDispatch": True,
    "notes": [{
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "actor": "operator",
        "text": "Reply with one word: ok",
    }],
}
req = urllib.request.Request(
    web + "/api/agent-chat-reply/stream",
    data=json.dumps(body).encode(),
    headers={"Content-Type": "application/json", "Cookie": cookie},
    method="POST",
)
deadline = time.time() + int(os.environ.get("HSM_EXEC_PROFILE_STREAM_SECS", "120"))
seen_lane = False
lane_value = None
with urllib.request.urlopen(req, timeout=deadline - time.time() + 5) as r:
    buf = b""
    while time.time() < deadline:
        chunk = r.read(4096)
        if not chunk:
            break
        buf += chunk
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            line = line.strip()
            if not line:
                continue
            try:
                ev = json.loads(line.decode("utf-8", "replace"))
            except json.JSONDecodeError:
                continue
            if ev.get("type") == "phase" and ev.get("phase") == "execution_lane":
                seen_lane = True
                lane_value = ev.get("lane")
                break
        if seen_lane:
            break

if not seen_lane:
    print("error: no execution_lane phase in stream (first 120s)", file=sys.stderr)
    sys.exit(1)
print(f"ok: execution_lane phase lane={lane_value!r}")
PY

echo "=== execution-profile smoke passed ==="
