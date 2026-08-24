#!/usr/bin/env bash
# Nightly trace-router: export (if stale) → train → inert proposal per company.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
source .env 2>/dev/null || true
export HSM_TRACE_ROUTER="${HSM_TRACE_ROUTER:-1}"
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"

echo "=== trace-router nightly train/propose ==="
CID="$(curl -sfS "$BASE/api/company/companies" | python3 -c "import json,sys; c=json.load(sys.stdin).get('companies') or []; print(c[0]['id'] if c else '')")"
[[ -n "$CID" ]] || { echo "no company — skip"; exit 0; }

EXP_JSON="$(curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/export" \
  -H 'Content-Type: application/json' -d '{"window_days":30}')"
echo "$EXP_JSON" | python3 -m json.tool
EXP="$(echo "$EXP_JSON" | python3 -c "import json,sys; print(json.load(sys.stdin).get('export_path',''))")"
ROWS="$(echo "$EXP_JSON" | python3 -c "import json,sys; print(json.load(sys.stdin).get('row_count',0))")"
if [[ "$ROWS" -lt 1 ]]; then
  echo "no export rows — skip train"
  exit 0
fi

POL="$(mktemp /tmp/trace-router-nightly.XXXX.json)"
python3 "$ROOT/scripts/trace-router/train_router.py" "$EXP" -o "$POL" --threshold "${HSM_TRACE_ROUTER_CONFIDENCE:-0.72}"
python3 "$ROOT/scripts/meta-harness/company_os_promote_trace_router.py" \
  --company-id "$CID" --policy "$POL" --title "Nightly trace router" --post

echo "trace-router nightly proposal OK"
