#!/usr/bin/env bash
# End-to-end Reflex smoke with OpenRouter free model:
#   skill → execute-worker (bash failure) → trace → reflex queue proposal
#
# Usage (repo root, hsm_console + Postgres up):
#   bash scripts/company-os-reflex-openrouter-smoke.sh
#
# Env:
#   HSM_CONSOLE_URL              default http://127.0.0.1:3847
#   HSM_OPENROUTER_FREE_MODEL    from .env if unset
#   HSM_REFLEX_SMOKE_RESTART=1     restart hsm_console with openrouter profile (default 1)
#   HSM_REFLEX_SMOKE_SKIP_RERUN=1  skip re-run + approve steps
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [[ -f "$ROOT/.env" ]]; then
  set -a
  # shellcheck disable=SC1091
  . "$ROOT/.env"
  set +a
fi

BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
PORT="${HSM_CONSOLE_PORT:-3847}"

FREE_MODEL="${HSM_OPENROUTER_FREE_MODEL:-openrouter/openai/gpt-oss-120b:free}"
export HSM_AGENT_CHAT_PROVIDER=openrouter
export HSM_EXECUTION_BACKEND=openrouter
export HSM_EXECUTE_WORKER_BACKEND=hsm_native_worker
export HSM_LLM_PROVIDER_ORDER=openrouter
export DEFAULT_LLM_MODEL="$FREE_MODEL"
export HSM_AGENT_CHAT_MODEL="$FREE_MODEL"
export HSM_MODEL_ROUTING_JSON="{\"low\":\"$FREE_MODEL\",\"medium\":\"$FREE_MODEL\",\"high\":\"$FREE_MODEL\"}"
export HSM_TRACE2SKILL_REFLEX=1
export HSM_TRACE2SKILL_AUTO_PROPOSE=0
export HSM_HERMES_MAX_TURNS="${HSM_HERMES_MAX_TURNS:-4}"
export HSM_OPERATOR_WORKER_TIMEOUT_SEC="${HSM_OPERATOR_WORKER_TIMEOUT_SEC:-240}"
export HSM_MEMORY_EMBED_ENABLED=0

if [[ -z "${OPENROUTER_API_KEY:-}" && -z "${HSM_OPENROUTER_API_KEY:-}" ]]; then
  echo "error: OPENROUTER_API_KEY required" >&2
  exit 1
fi
export OPENROUTER_API_KEY="${OPENROUTER_API_KEY:-${HSM_OPENROUTER_API_KEY:-}}"

health_provider() {
  curl -sfS -m 5 "$BASE/api/company/health" 2>/dev/null \
    | python3 -c "import json,sys; d=json.load(sys.stdin); print(d.get('agent_runtime',{}).get('worker',{}).get('primary_provider','?'))" 2>/dev/null \
    || echo "down"
}

restart_console_openrouter() {
  echo "=== Restarting hsm_console on :$PORT with OpenRouter ($FREE_MODEL) ==="
  pkill -f "hsm_console.*--port $PORT" 2>/dev/null || pkill -f "target/.*/hsm_console" 2>/dev/null || true
  sleep 2
  bash "$ROOT/scripts/cargo-reliable.sh" build --bin hsm_console >/tmp/hsm-reflex-smoke-build.log 2>&1
  local bin="$ROOT/target/debug/hsm_console"
  [[ -x "$bin" ]] || bin="$ROOT/target/release/hsm_console"
  nohup env \
    HSM_COMPANY_OS_DATABASE_URL="${HSM_COMPANY_OS_DATABASE_URL}" \
    OPENROUTER_API_KEY="${OPENROUTER_API_KEY}" \
    OPENROUTER_API_BASE="${OPENROUTER_API_BASE:-https://openrouter.ai/api/v1}" \
    HSM_AGENT_CHAT_PROVIDER=openrouter \
    HSM_EXECUTION_BACKEND=openrouter \
    HSM_EXECUTE_WORKER_BACKEND=hsm_native_worker \
    HSM_LLM_PROVIDER_ORDER=openrouter \
    DEFAULT_LLM_MODEL="$FREE_MODEL" \
    HSM_AGENT_CHAT_MODEL="$FREE_MODEL" \
    HSM_MODEL_ROUTING_JSON="$HSM_MODEL_ROUTING_JSON" \
    HSM_TRACE2SKILL_REFLEX=1 \
    HSM_HERMES_MAX_TURNS="$HSM_HERMES_MAX_TURNS" \
    HSM_OPERATOR_WORKER_TIMEOUT_SEC="$HSM_OPERATOR_WORKER_TIMEOUT_SEC" \
    HSM_MEMORY_EMBED_ENABLED=0 \
    "$bin" --port "$PORT" >>/tmp/hsm-reflex-smoke-console.log 2>&1 &
  for i in $(seq 1 60); do
    if curl -sfS -m 3 "$BASE/api/company/health" >/dev/null 2>&1; then
      echo "hsm_console ready (attempt $i)"
      return 0
    fi
    sleep 1
  done
  echo "error: hsm_console did not become healthy; tail /tmp/hsm-reflex-smoke-console.log" >&2
  tail -30 /tmp/hsm-reflex-smoke-console.log >&2 || true
  exit 1
}

if [[ "${HSM_REFLEX_SMOKE_RESTART:-1}" == "1" ]]; then
  prov="$(health_provider || true)"
  if [[ "$prov" != "openrouter" ]]; then
    restart_console_openrouter
  else
    echo "hsm_console already on openrouter"
  fi
fi

if ! curl -sfS -m 5 "$BASE/api/company/health" >/dev/null; then
  echo "error: no API at $BASE" >&2
  exit 1
fi

echo "=== Health ==="
curl -sfS "$BASE/api/company/health" | python3 -m json.tool | head -25

export BASE FREE_MODEL ROOT HSM_COMPANY_OS_DATABASE_URL
python3 <<'PY'
import json
import os
import time
import urllib.error
import urllib.request
import uuid

base = os.environ["BASE"]
root = os.environ["ROOT"]
free_model = os.environ["FREE_MODEL"]

def req(method, path, body=None, timeout=120):
    data = None
    headers = {}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    r = urllib.request.Request(f"{base}{path}", data=data, method=method, headers=headers)
    with urllib.request.urlopen(r, timeout=timeout) as resp:
        return json.loads(resp.read().decode())

# Company
companies = req("GET", "/api/company/companies")
cid = companies["companies"][0]["id"]
print(f"company_id={cid}")

skill_slug = "reflex-smoke-bash-fail"
skill_body = """# Reflex smoke skill

Run exactly one bash command and stop:

npm run reflex-smoke-script-that-does-not-exist

Do not skip bash. Report stdout/stderr and exit code.
"""

# Upsert skill via Postgres (no public POST /skills on catalog)
db_url = os.environ.get("HSM_COMPANY_OS_DATABASE_URL", "")
if db_url:
    import subprocess

    sql = """
    INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
    VALUES (%s::uuid, %s, %s, %s, %s, %s, 'reflex-smoke')
    ON CONFLICT (company_id, slug) DO UPDATE SET
      name = EXCLUDED.name,
      description = EXCLUDED.description,
      body = EXCLUDED.body,
      updated_at = NOW();
    """
    subprocess.run(
        [
            "psql",
            db_url,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            f"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source) "
            f"VALUES ('{cid}', '{skill_slug}', 'Reflex smoke bash fail', "
            f"'Missing npm script for Reflex test', $skill${skill_body}$skill$, "
            f"'skills/{skill_slug}/', 'reflex-smoke') "
            f"ON CONFLICT (company_id, slug) DO UPDATE SET body = EXCLUDED.body, updated_at = NOW();",
        ],
        check=False,
        capture_output=True,
        text=True,
    )
    print(f"upserted skill {skill_slug} via psql")
else:
    print("warn: HSM_COMPANY_OS_DATABASE_URL unset — using skill_slug only in worker prompt")

# Create task
title = f"Reflex smoke {uuid.uuid4().hex[:8]}"
task = req(
    "POST",
    f"/api/company/companies/{cid}/tasks",
    {
        "title": title,
        "specification": (
            "Call bash ONLY once with: npm run reflex-smoke-script-that-does-not-exist. "
            "Do not use other tools. Report exit code."
        ),
        "priority": 5,
    },
)
tid = task.get("id")
if not tid and isinstance(task.get("task"), dict):
    tid = task["task"].get("id")
print(f"task_id={tid}")

# Workspace → repo root
repo = root
req(
    "PATCH",
    f"/api/company/tasks/{tid}/context",
    {"workspace_attachment_paths": [repo]},
)
print(f"workspace → {repo}")

# Execute worker
print(f"execute-worker (OpenRouter {free_model})…")
try:
    out = req(
        "POST",
        f"/api/company/tasks/{tid}/execute-worker",
        {
            "actor": "reflex-openrouter-smoke",
            "skill_slug": skill_slug,
            "prompt": (
                "You MUST call bash once with argv npm run reflex-smoke-script-that-does-not-exist. "
                "No other tools. Then summarize the failure."
            ),
            "ralph_iterations": 0,
        },
        timeout=30,
    )
    print("execute-worker accepted:", json.dumps(out)[:400])
except urllib.error.HTTPError as e:
    print("execute-worker HTTP", e.code, e.read().decode()[:500])
    raise

# Poll run
print("polling task run (max 240s)…")
final_status = None
log_tail = ""
for i in range(48):
    time.sleep(5)
    tasks = req("GET", f"/api/company/companies/{cid}/tasks")
    run = None
    for t in tasks.get("tasks", []):
        if t.get("id") == tid:
            run = t.get("run") or {}
            break
    if not run:
        print(f"  [{i+1}] no run row yet")
        continue
    st = run.get("status")
    tc = run.get("tool_calls")
    log_tail = run.get("log_tail") or ""
    print(f"  [{i+1}] status={st} tool_calls={tc}")
    if st in ("success", "error", "failed", "done"):
        final_status = st
        if st in ("success", "error", "failed") and tc not in (None, 0):
            break
        if st == "error":
            break
    if "worker timed out" in log_tail or "worker reply:" in log_tail:
        final_status = st or "unknown"
        break

print("--- log_tail (last 2500 chars) ---")
print(log_tail[-2500:])
print("--- end log_tail ---")

# Reflex queue
time.sleep(3)
queue = req("GET", f"/api/company/companies/{cid}/trace-skill-promotions/reflex-queue")
items = queue.get("reflex_queue") or []
print(f"reflex_queue count={len(items)}")
if items:
    top = items[0]
    print("top proposal:", json.dumps({
        "id": top.get("id"),
        "source_outcome": top.get("source_outcome"),
        "skill_snapshot_slug": top.get("skill_snapshot_slug"),
        "skill_snapshot_body_hash": (top.get("skill_snapshot_body_hash") or "")[:16],
        "error_taxonomy": top.get("error_taxonomy"),
        "trace_task_id": top.get("trace_task_id"),
    }, indent=2)[:2000])
else:
    print("WARN: no reflex proposals — check HSM_TRACE2SKILL_REFLEX=1 and tool/bash failures in trace")

# Summary
ok = len(items) > 0
print("\n=== REFLEX SMOKE RESULT ===")
print(f"model={free_model}")
print(f"task={tid} run_status={final_status}")
print(f"reflex_proposal={'YES' if ok else 'NO'}")
if not ok:
    raise SystemExit(2)
PY

echo "Smoke finished OK"
