#!/usr/bin/env bash
# Archive meta-harness / continual-harness artifacts to Fil One + Postgres index.
#
# Use after nightly regression on any machine (laptop CI, GPU box, tenant shard).
#
# Usage:
#   source .env   # HSM_OBJECT_STORE=s3, HSM_S3_*, HSM_COMPANY_OS_DATABASE_URL optional
#   bash scripts/company-os-harness-fil-one-archive.sh
#   bash scripts/company-os-harness-fil-one-archive.sh --after-smoke
#
# Env:
#   HSM_CONSOLE_URL          default http://127.0.0.1:3847
#   HSM_HARNESS_COMPANY_ID   optional; else first company from API
#   HSM_META_HARNESS_DATA_DIR  default ~/.hsm/meta-harness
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
META_DIR="${HSM_META_HARNESS_DATA_DIR:-$HOME/.hsm/meta-harness}"
HOST_ID="${HSM_HARNESS_HOST_ID:-$(hostname -s 2>/dev/null || echo host)}"
RUN_LABEL="${HSM_HARNESS_RUN_LABEL:-nightly-$(date -u +%Y%m%dT%H%MZ)}"
AFTER_SMOKE=0
for arg in "$@"; do
  [[ "$arg" == "--after-smoke" ]] && AFTER_SMOKE=1
done

if [[ "${HSM_OBJECT_STORE:-}" != "s3" ]]; then
  echo "skip: HSM_OBJECT_STORE is not s3 (Fil One disabled)"
  exit 0
fi

if ! curl -sfS -m 5 "$BASE/api/company/health" >/dev/null; then
  echo "error: hsm_console not healthy at $BASE" >&2
  exit 1
fi

COMPANY_ID="${HSM_HARNESS_COMPANY_ID:-}"
if [[ -z "$COMPANY_ID" ]]; then
  COMPANY_ID="$(curl -sfS "$BASE/api/company/companies" | python3 -c "
import json,sys
d=json.load(sys.stdin)
c=d.get('companies') or []
print(c[0]['id'] if c else '')
")"
fi
if [[ -z "$COMPANY_ID" ]]; then
  echo "error: no company_id (set HSM_HARNESS_COMPANY_ID)" >&2
  exit 1
fi

export BASE COMPANY_ID META_DIR HOST_ID RUN_LABEL AFTER_SMOKE ROOT
python3 <<'PY'
import json
import os
import socket
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

base = os.environ["BASE"]
company_id = os.environ["COMPANY_ID"]
meta_dir = Path(os.environ["META_DIR"])
host_id = os.environ["HOST_ID"]
run_label = os.environ["RUN_LABEL"]
after_smoke = os.environ.get("AFTER_SMOKE") == "1"


def read_text(path: Path, max_bytes: int = 2_000_000) -> str | None:
    if not path.is_file():
        return None
    data = path.read_bytes()
    if len(data) > max_bytes:
        return data[:max_bytes].decode("utf-8", errors="replace") + "\n…[truncated]"
    return data.decode("utf-8", errors="replace")


def post_bundle(artifact_type: str, payload: dict) -> dict:
    body = json.dumps(payload)
    req = urllib.request.Request(
        f"{base}/api/company/blob-store",
        data=json.dumps(
            {
                "company_id": company_id,
                "artifact_type": artifact_type,
                "host_id": host_id,
                "run_label": run_label,
                "content_type": "application/json",
                "body": body,
                "metadata": {
                    "archived_at": datetime.now(timezone.utc).isoformat(),
                    "hostname": socket.gethostname(),
                    "after_smoke": after_smoke,
                },
            }
        ).encode(),
        method="POST",
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=120) as resp:
        return json.loads(resp.read().decode())


bundle = {
    "kind": "harness_regression_bundle",
    "run_label": run_label,
    "host_id": host_id,
    "meta_harness_dir": str(meta_dir),
    "active_config": None,
    "live_turns_jsonl": read_text(meta_dir / "live" / "agent_chat_turns.jsonl"),
    "candidates": [],
}

active = meta_dir / "active_config.json"
if active.is_file():
    try:
        bundle["active_config"] = json.loads(active.read_text())
    except json.JSONDecodeError:
        bundle["active_config"] = active.read_text(errors="replace")

candidates_dir = meta_dir / "candidates"
if candidates_dir.is_dir():
    for d in sorted(candidates_dir.iterdir(), reverse=True)[:5]:
        if not d.is_dir():
            continue
        cfg = d / "harness_config.json"
        metrics = d / "metrics.json"
        entry = {"id": d.name}
        if cfg.is_file():
            try:
                entry["harness_config"] = json.loads(cfg.read_text())
            except json.JSONDecodeError:
                entry["harness_config_raw"] = cfg.read_text(errors="replace")
        if metrics.is_file():
            try:
                entry["metrics"] = json.loads(metrics.read_text())
            except json.JSONDecodeError:
                entry["metrics_raw"] = metrics.read_text(errors="replace")
        bundle["candidates"].append(entry)

out = post_bundle("harness_regression", bundle)
print(json.dumps({"ok": True, "artifact_type": "harness_regression", **out}, indent=2))
PY

echo "Fil One harness archive complete (company=$COMPANY_ID run=$RUN_LABEL host=$HOST_ID)"
