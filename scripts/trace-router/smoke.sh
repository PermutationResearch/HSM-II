#!/usr/bin/env bash
# Trace router smoke: export → train → route preview
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
source .env 2>/dev/null || true
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
export HSM_TRACE_ROUTER=1

CID="$(curl -sfS "$BASE/api/company/companies" | python3 -c "import json,sys; c=json.load(sys.stdin).get('companies') or []; print(c[0]['id'] if c else '')")"
[[ -n "$CID" ]] || { echo "no company"; exit 1; }

echo "=== export ==="
EXP="$(curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/export" \
  -H 'Content-Type: application/json' -d '{"window_days":30}' | python3 -c "import json,sys; print(json.load(sys.stdin)['export_path'])")"
echo "export_path=$EXP"

echo "=== train ==="
POL="$(mktemp /tmp/trace-router-policy.XXXX.json)"
python3 "$ROOT/scripts/trace-router/train_router.py" "$EXP" -o "$POL" --threshold 0.72
curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/activate" \
  -H 'Content-Type: application/json' \
  -d "$(python3 -c "import json; print(json.dumps({'policy': json.load(open('$POL')), 'title': 'smoke train', 'activated_by': 'smoke'}))")" | python3 -m json.tool

echo "=== route preview ==="
curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/route" \
  -H 'Content-Type: application/json' \
  -d '{"operator_text":"what are your capabilities?","risk_level":"medium"}' | python3 -m json.tool

curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/route" \
  -H 'Content-Type: application/json' \
  -d '{"operator_text":"implement bash grep across src and fix failing tests","risk_level":"medium"}' | python3 -m json.tool

echo "trace-router smoke OK"
