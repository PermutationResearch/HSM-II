#!/usr/bin/env bash
# Smoke: PATCH task workspace → repo root, POST execute-worker with a read-tool prompt, then print run telemetry.
# Requires: hsm_console up, Postgres, worker LLM (Ollama and/or OpenRouter — `OllamaClient::chat` falls back to
# OpenRouter when `OPENROUTER_API_KEY` is set even if `OLLAMA_MODEL` is a local name).
#
#   HSM_CONSOLE_URL=http://127.0.0.1:3847 bash scripts/company-os-worker-read-smoke.sh
# Optional: HSM_E2E_TASK_ID=<uuid>  HSM_E2E_COMPANY_ID=<uuid>
# Optional: HSM_TASK_WORKSPACE_DEFAULT=/abs/path/to/repo (if you skip the auto PATCH below)
set -euo pipefail
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"

if ! curl -sfS -m 3 "$BASE/api/company/health" >/dev/null; then
  echo "error: no API at $BASE (start: bash scripts/company-os-up.sh)" >&2
  exit 1
fi

CID="${HSM_E2E_COMPANY_ID:-}"
TID="${HSM_E2E_TASK_ID:-}"
if [[ -z "$CID" ]]; then
  CID="$(curl -sfS "$BASE/api/company/companies" | python3 -c "import json,sys; d=json.load(sys.stdin); print(d['companies'][0]['id'])")"
fi
if [[ -z "$TID" ]]; then
  TID="$(curl -sfS "$BASE/api/company/companies/$CID/tasks" | python3 -c "import json,sys; d=json.load(sys.stdin); print(d['tasks'][0]['id'])")"
fi

echo "Using company=$CID task=$TID"

# Point the task at this git checkout so execute-worker resolves Cargo.toml inside the repo (not empty thread sandbox).
REPO_ROOT="${HSM_TASK_WORKSPACE_DEFAULT:-}"
if [[ -z "$REPO_ROOT" ]]; then
  if git rev-parse --show-toplevel >/dev/null 2>&1; then
    REPO_ROOT="$(git rev-parse --show-toplevel)"
  else
    echo "warn: not a git repo; set HSM_TASK_WORKSPACE_DEFAULT to an absolute directory containing Cargo.toml" >&2
  fi
fi
if [[ -n "$REPO_ROOT" ]]; then
  export REPO_ROOT
  BODY="$(python3 -c 'import json,os; print(json.dumps({"workspace_attachment_paths": [os.environ["REPO_ROOT"]]}))')"
  curl -sfS -X PATCH "$BASE/api/company/tasks/$TID/context" \
    -H "Content-Type: application/json" \
    -d "$BODY" >/dev/null
  echo "Patched task workspace_attachment_paths → $REPO_ROOT"
fi

export BASE CID TID
python3 <<'PY'
import json, os, urllib.request, time
base, tid = os.environ["BASE"], os.environ["TID"]
prompt = (
    "You must use tools (not plain text only). Step 1: call the read tool with path Cargo.toml. "
    "If read returns file not found, call bash with argv [\"ls\",\"-la\",\".\"] then read one file that exists. "
    "In your final answer, quote the first 25 lines you successfully read."
)
body = json.dumps({"actor": "worker-read-smoke", "prompt": prompt}).encode()
req = urllib.request.Request(
    f"{base}/api/company/tasks/{tid}/execute-worker",
    data=body,
    method="POST",
    headers={"Content-Type": "application/json"},
)
with urllib.request.urlopen(req, timeout=120) as r:
    print("execute-worker:", r.read().decode()[:500])
PY

echo "Waiting for worker (25s)…"
sleep 25

TASKS_JSON_FILE="$(mktemp "${TMPDIR:-/tmp}/hsm-company-tasks.XXXXXX.json")"
trap 'rm -f "$TASKS_JSON_FILE"' EXIT

if ! curl -sfS "$BASE/api/company/companies/$CID/tasks" -o "$TASKS_JSON_FILE"; then
  echo "error: failed to fetch tasks payload from $BASE/api/company/companies/$CID/tasks" >&2
  exit 1
fi

python3 - "$TASKS_JSON_FILE" <<'PY'
import json
import os
import re
import sys

tid = os.environ["TID"]
path = sys.argv[1]
try:
    with open(path, "r", encoding="utf-8") as f:
        d = json.load(f)
except Exception as exc:
    print(f"error: invalid JSON payload in {path}: {exc}", file=sys.stderr)
    try:
        with open(path, "r", encoding="utf-8") as f:
            preview = f.read(800)
        print("--- payload preview ---", file=sys.stderr)
        print(preview, file=sys.stderr)
        print("--- end preview ---", file=sys.stderr)
    except Exception:
        pass
    sys.exit(1)

found = False
for t in d.get("tasks", []):
    if t.get("id") != tid:
        continue
    found = True
    r = t.get("run") or {}
    lt = r.get("log_tail") or ""
    print("run_status:", r.get("status"))
    print("tool_calls field:", r.get("tool_calls"))
    print("--- log_tail (search read|grep|bash|tool) ---")
    print(lt[-4000:] if len(lt) > 4000 else lt)
    if re.search(r"\bread\b|\bgrep\b|read tool|Tool", lt, re.I):
        print("--- heuristic: log mentions read/grep/tool ---")
    else:
        print("--- heuristic: no obvious read/grep in log_tail (check UI SSE or configure LLM) ---")
    break
if not found:
    print(f"warning: task id {tid} not found in tasks payload", file=sys.stderr)
PY
