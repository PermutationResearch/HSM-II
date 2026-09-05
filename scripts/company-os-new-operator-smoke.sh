#!/usr/bin/env bash
# New-operator proof:
# - Company Console and hsm_console are reachable.
# - Runtime console exposes default/optional lane status.
# - Agent-chat can run a retrieval/artifact-shaped worker turn.
# - The resulting agent_run exposes work_mode, artifact_grade, and promotion_gate metadata.
#
# Usage:
#   bash scripts/company-os-new-operator-smoke.sh
#
# Optional:
#   HSM_NEW_OPERATOR_AUTO_UP=1       Auto-start `bash scripts/company-os-up.sh` when API/Web are down.
#   HSM_COMPANY_ID=<uuid>            Use a specific company.
#   HSM_TASK_ID=<uuid>               Use a specific task.
#   HSM_NEW_OPERATOR_REUSE_EXISTING=1 Reuse the first existing company/task instead of isolated smoke fixtures.
#   HSM_NEW_OPERATOR_REPORT=<path>   Default: /tmp/hsm-company-os-new-operator-smoke.json
#   HSM_NEW_OPERATOR_REQUIRE_GRADE=1 Fail unless the persisted cheap artifact grade passes (default 1).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
WEB_BASE="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:3050}"
WEB_BASE="${WEB_BASE%/}"
WEB_HEALTH_URL="${WEB_BASE}/api/agent-chat-runtime"
REPORT="${HSM_NEW_OPERATOR_REPORT:-/tmp/hsm-company-os-new-operator-smoke.json}"
INITIAL_WAIT_SECS="${HSM_NEW_OPERATOR_INITIAL_WAIT_SECS:-15}"

need() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "error: required command '$1' not found" >&2
    exit 1
  fi
}

wait_for_url() {
  local url="$1"
  local max_secs="${2:-30}"
  local i
  for i in $(seq 1 "$max_secs"); do
    if curl -sfS -m 3 "$url" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  return 1
}

need curl
need python3

if ! wait_for_url "$BASE/api/company/health" "$INITIAL_WAIT_SECS" || ! wait_for_url "$WEB_HEALTH_URL" "$INITIAL_WAIT_SECS"; then
  if [[ "${HSM_NEW_OPERATOR_AUTO_UP:-0}" != "1" ]]; then
    echo "error: Company OS is not fully reachable." >&2
    echo "hint: run 'bash scripts/company-os-up.sh', then re-run this smoke." >&2
    exit 1
  fi
  echo "Company OS is not reachable; starting one-command stack..." >&2
  (
    cd "$ROOT"
    bash scripts/company-os-up.sh
  ) >/tmp/hsm-company-os-new-operator-up.log 2>&1 &
  echo "company-os-up pid=$! log=/tmp/hsm-company-os-new-operator-up.log" >&2
fi

echo "[1/5] Waiting for Company OS API and Console..."
wait_for_url "$BASE/api/company/health" "${HSM_NEW_OPERATOR_WAIT_SECS:-180}"
wait_for_url "$WEB_HEALTH_URL" "${HSM_NEW_OPERATOR_WAIT_SECS:-180}"
echo "ok: API=$BASE Console=$WEB_BASE"

echo "[2/5] Resolving company and task..."
read -r COMPANY_ID TASK_ID PERSONA <<EOF
$(BASE="$BASE" python3 - <<'PY'
import json, os, time, urllib.request
base = os.environ["BASE"]
company_id = (os.environ.get("HSM_COMPANY_ID") or "").strip()
task_id = (os.environ.get("HSM_TASK_ID") or "").strip()
persona = (os.environ.get("HSM_PERSONA") or "operator").strip() or "operator"
reuse_existing = os.environ.get("HSM_NEW_OPERATOR_REUSE_EXISTING", "0") == "1"
def get_json(url):
    with urllib.request.urlopen(url, timeout=15) as r:
        return json.load(r)
def post_json(url, body):
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=20) as r:
        return json.load(r)
if not company_id:
    # Only ever reuse a fixture company. The default list is production-only,
    # so reusing companies[0] from it would run this smoke against a real
    # operating company; ask for fixtures explicitly and keep just those.
    companies = []
    if reuse_existing:
        listed = get_json(base + "/api/company/companies?include_fixtures=true").get("companies", [])
        companies = [c for c in listed if c.get("slug", "").startswith("new-operator-smoke-")]
    if not companies:
        slug = f"new-operator-smoke-{int(time.time())}-{os.getpid()}"
        created = post_json(base + "/api/company/companies", {
            "slug": slug,
            "display_name": f"New Operator Smoke {int(time.time())}",
            "hsmii_home": os.getcwd(),
            "lifecycle": "fixture",
        })
        company_id = created.get("company", {}).get("id", "")
    else:
        company_id = companies[0]["id"]
if not task_id:
    payload = get_json(f"{base}/api/company/companies/{company_id}/tasks")
    all_tasks = payload if isinstance(payload, list) else payload.get("tasks", payload.get("items", []))
    tasks = all_tasks if reuse_existing else []
    if tasks:
        task = tasks[0]
        task_id = task["id"]
        persona = task.get("owner_persona") or persona
    else:
        created = post_json(f"{base}/api/company/companies/{company_id}/tasks", {
            "title": "New operator Company OS proof",
            "specification": "Use agent-chat to produce a work-mode artifact, persisted cheap grade, promotion gate, and evidence path.",
            "owner_persona": persona,
            "priority": 10,
            "capability_refs": [{"kind": "skill", "ref": "company-os-closed-loops"}],
        })
        task = created.get("task") or created.get("row") or created
        task_id = task.get("id", "")
print(company_id, task_id, persona)
PY
)
EOF

if [[ -z "${COMPANY_ID:-}" || -z "${TASK_ID:-}" ]]; then
  echo "error: no company/task available for new-operator smoke." >&2
  exit 1
fi
echo "ok: company_id=$COMPANY_ID task_id=$TASK_ID persona=${PERSONA:-operator}"

echo "[3/5] Checking runtime lane badges..."
python3 - "$BASE" "$COMPANY_ID" <<'PY'
import json, sys, urllib.request
base, company_id = sys.argv[1:3]
with urllib.request.urlopen(f"{base}/api/company/companies/{company_id}/runtime/console", timeout=15) as r:
    payload = json.load(r)
lanes = payload.get("optional_lanes") or []
assert lanes, "runtime console missing optional_lanes"
by_id = {lane.get("id"): lane for lane in lanes}
assert by_id.get("hsm_native_worker", {}).get("status") == "default", "hsm_native_worker lane is not marked default"
assert any(lane.get("status") in ("off", "missing_provider", "experimental") for lane in lanes), "optional lanes are not visibly separated"
print("ok: runtime lanes visible")
PY

echo "[4/5] Running agent-chat artifact turn..."
python3 - "$WEB_BASE" "$BASE" "$COMPANY_ID" "$TASK_ID" "${PERSONA:-operator}" "$REPORT" <<'PY'
import json, sys, time, urllib.request
web, base, company_id, task_id, persona, report_path = sys.argv[1:7]
prompt = (
    "Run a Company OS evidence pass using company_retrieval_program_run. "
    "Goal: prove the workspace/agent-chat contract is visible to a new operator. "
    "Then end with only a JSON repo_diagnosis artifact containing finding, file_references, evidence, fix_status, and terminal_outcome success."
)
body = {
    "taskId": task_id,
    "companyId": company_id,
    "persona": persona,
    "forceWorkerDispatch": True,
    "notes": [{
        "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "actor": "operator",
        "text": prompt,
    }],
}
req = urllib.request.Request(
    web + "/api/agent-chat-reply/stream",
    data=json.dumps(body).encode(),
    headers={"Content-Type": "application/json"},
    method="POST",
)
raw = ""
with urllib.request.urlopen(req, timeout=int(__import__("os").environ.get("HSM_NEW_OPERATOR_STREAM_TIMEOUT", "240"))) as r:
    raw = r.read().decode("utf-8", "replace")
events = []
for line in raw.splitlines():
    line = line.strip()
    if not line:
        continue
    try:
        events.append(json.loads(line))
    except json.JSONDecodeError:
        pass
assert events, "agent-chat stream produced no events"
turn_plan = next((e.get("plan") for e in events if e.get("type") == "turn_plan" and isinstance(e.get("plan"), dict)), None)
done = next((e for e in reversed(events) if e.get("type") == "done"), None)
assert turn_plan and turn_plan.get("work_mode"), "stream missing work_mode turn_plan"
assert done, f"stream missing done event; tail={events[-10:]}"
assert done.get("ok") is True and done.get("status") == "success", f"worker did not succeed: {done}"
run_id = done.get("run_id")
assert isinstance(run_id, str) and run_id, "done event missing run_id"
report = {
    "ok": True,
    "company_id": company_id,
    "task_id": task_id,
    "run_id": run_id,
    "turn_plan": turn_plan,
    "done": done,
    "event_count": len(events),
    "checked_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
}
with open(report_path, "w", encoding="utf-8") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"ok: stream produced run_id={run_id}")
PY

echo "[5/5] Inspecting persisted run contract..."
python3 - "$BASE" "$COMPANY_ID" "$REPORT" <<'PY'
import json, sys, time, urllib.request
base, company_id, report_path = sys.argv[1:4]
with open(report_path, "r", encoding="utf-8") as f:
    report = json.load(f)
run_id = report["run_id"]
last = None
for _ in range(24):
    with urllib.request.urlopen(f"{base}/api/company/companies/{company_id}/agent-runs/{run_id}", timeout=15) as r:
        payload = json.load(r)
    last = payload.get("run") or {}
    meta = last.get("meta") or {}
    if meta.get("turn_plan") and (meta.get("artifact_grade") or last.get("status") in ("error", "cancelled")):
        break
    time.sleep(5)
meta = last.get("meta") or {}
assert meta.get("turn_plan", {}).get("work_mode"), "persisted run missing turn_plan.work_mode"
assert "context_budget" in meta.get("turn_plan", {}), "persisted run missing context budget"
assert "artifact_grade" in meta, "persisted run missing artifact_grade"
assert "promotion_gate" in meta, "persisted run missing promotion_gate"
grade_passed = meta.get("artifact_grade", {}).get("passed") is True
if not grade_passed:
    reasons = meta.get("artifact_grade", {}).get("reasons")
    print(f"warning: cheap grade did not pass; reasons={reasons}")
if __import__("os").environ.get("HSM_NEW_OPERATOR_REQUIRE_GRADE", "1") == "1":
    assert grade_passed, f"cheap artifact grade did not pass: {meta.get('artifact_grade')}"
assert last.get("status") == "success", f"persisted run status is not success: {last.get('status')}"
report["persisted_run"] = {
    "status": last.get("status"),
    "summary": last.get("summary"),
    "work_mode": meta.get("turn_plan", {}).get("work_mode"),
    "artifact_grade": meta.get("artifact_grade"),
    "promotion_gate": meta.get("promotion_gate"),
}
with open(report_path, "w", encoding="utf-8") as f:
    json.dump(report, f, indent=2, sort_keys=True)
print(f"ok: persisted contract visible report={report_path}")
PY

echo "SUCCESS: new-operator Company OS proof passed."
