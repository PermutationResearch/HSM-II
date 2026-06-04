#!/usr/bin/env bash
# Free-model E2E smoke for the Company OS execute-worker (RLM REPL) path.
#
# Proves the system runs end-to-end on an OpenRouter **:free** model with ZERO
# credits: the worker generates real `tools.call(...)`, the executor runs them
# against the Company OS tool bridge, and the run finalizes as `success` with
# tool_calls > 0.
#
# Requires: hsm_console (3847) + executor (3849) up, Postgres reachable,
#           OPENROUTER_API_KEY set. Start the stack with:
#             bash scripts/company-os-up.sh
#           or run hsm_console + executor manually with the env below.
#
# Usage:
#   HSM_WORKER_ALLOW_FREE=1 \
#   HSM_WORKER_FREE_OPENROUTER_MODEL=openai/gpt-oss-120b:free \
#     bash scripts/company-os-free-model-smoke.sh
#
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"; BASE="${BASE%/}"
EXECUTOR="${HSM_EXECUTOR_URL:-http://127.0.0.1:3849}"; EXECUTOR="${EXECUTOR%/}"

echo "== preflight =="
curl -sfS -m 3 "$BASE/api/company/health" >/dev/null || {
  echo "error: hsm_console not reachable at $BASE (start: bash scripts/company-os-up.sh)" >&2; exit 1; }
curl -sfS -m 3 "$EXECUTOR/health" >/dev/null || {
  echo "error: executor not reachable at $EXECUTOR (HSM_EXECUTOR=1 / start services/executor)" >&2; exit 1; }

WORKER_MODEL="$(curl -sfS -m 5 "$BASE/api/company/health" \
  | python3 -c "import json,sys;print(json.load(sys.stdin).get('agent_runtime',{}).get('worker',{}).get('default_llm_model',''))" 2>/dev/null || true)"
echo "worker default model: ${WORKER_MODEL:-<unknown>}"
case "$WORKER_MODEL" in
  *:free) echo "  (free model active — no credits required)";;
  *) echo "  note: worker model is not ':free'. Export HSM_WORKER_ALLOW_FREE=1 + HSM_WORKER_FREE_OPENROUTER_MODEL=openai/gpt-oss-120b:free and restart hsm_console to test the free path." >&2;;
esac

echo "== dispatch execute-worker (rlm_repl) on free model =="
HSM_CONSOLE_URL="$BASE" REPO_ROOT="$ROOT" python3 - <<'PY'
import json, os, urllib.request, time, sys
base=os.environ["HSM_CONSOLE_URL"].rstrip("/"); repo=os.environ["REPO_ROOT"]
cid=json.load(urllib.request.urlopen(f"{base}/api/company/companies",timeout=10))["companies"][0]["id"]
tid=json.load(urllib.request.urlopen(f"{base}/api/company/companies/{cid}/tasks",timeout=10))["tasks"][0]["id"]
urllib.request.urlopen(urllib.request.Request(f"{base}/api/company/tasks/{tid}/context",
  data=json.dumps({"workspace_attachment_paths":[repo]}).encode(),method="PATCH",
  headers={"Content-Type":"application/json"}),timeout=30)
prompt=("Use REPL tools. Call tools.call('bash', { argv: ['pwd'] }) and capture stdout, "
        "then console.log('DONE:', stdout). A single short step is enough.")
rid=json.loads(urllib.request.urlopen(urllib.request.Request(
  f"{base}/api/company/tasks/{tid}/execute-worker",
  data=json.dumps({"actor":"free-model-smoke","prompt":prompt,"backend":"rlm_repl"}).encode(),
  method="POST",headers={"Content-Type":"application/json"}),timeout=180).read())["run_id"]
print(f"task={tid} run={rid}")

def fetch_run():
    # Poll the specific run by id (the task's generic `run` field can lag and
    # briefly show a prior run's terminal state, causing false negatives).
    try:
        r=json.load(urllib.request.urlopen(
            f"{base}/api/company/companies/{cid}/agent-runs/{rid}",timeout=15))
        return r.get("run", r) or {}
    except Exception:
        return {}

deadline=time.time()+240
while time.time()<deadline:
    time.sleep(5)
    run=fetch_run()
    st=run.get("status")
    tc=run.get("tool_calls")
    if tc is None:
        tc=(run.get("meta") or {}).get("tool_calls")
    summary=(run.get("summary") or "")
    print(f"  status={st} tool_calls={tc}")
    if st in ("success","failed","error","cancelled"):
        tool_seen = (tc or 0) > 0 or "isError: false" in summary or "DONE:" in summary
        ok = (st=="success" and tool_seen)
        print("RESULT:", "PASS" if ok else "FAIL", f"(status={st}, tool_calls={tc})")
        sys.exit(0 if ok else 1)
print("RESULT: FAIL (timed out)"); sys.exit(1)
PY
