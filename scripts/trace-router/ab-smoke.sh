#!/usr/bin/env bash
# A/B smoke: activate policy A vs B and compare route preview decisions.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
source .env 2>/dev/null || true
BASE="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
BASE="${BASE%/}"
export HSM_TRACE_ROUTER=1

CID="$(curl -sfS "$BASE/api/company/companies" | python3 -c "import json,sys; c=json.load(sys.stdin).get('companies') or []; print(c[0]['id'] if c else '')")"
[[ -n "$CID" ]] || { echo "no company"; exit 1; }

POL_A="$(mktemp /tmp/trace-router-a.XXXX.json)"
POL_B="$(mktemp /tmp/trace-router-b.XXXX.json)"
python3 -c "
import json
base = {'confidence_threshold': 0.72, 'heads': {'worker_path': {}}}
thin = {'bias': 2.0, 'weights': {'meta_question': 3.0}}
sub = {'bias': -1.0, 'weights': {'has_implement': 2.5}}
base['heads']['worker_path'] = {'thin_local': thin, 'substantive_rlm': sub}
open('$POL_A','w').write(json.dumps(base))
thin2 = {'bias': -2.0, 'weights': {'meta_question': -1.0}}
sub2 = {'bias': 2.0, 'weights': {'has_implement': 3.0}}
base['heads']['worker_path'] = {'thin_local': thin2, 'substantive_rlm': sub2}
open('$POL_B','w').write(json.dumps(base))
"

route_one() {
  local label="$1"
  curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/route" \
    -H 'Content-Type: application/json' \
    -d '{"operator_text":"what are your capabilities?","risk_level":"medium"}' \
    | python3 -c "import json,sys; d=json.load(sys.stdin); print(f'{label}: decision={d[\"decision\"]} conf={d[\"confidence\"]:.3f} escalate={d[\"escalate_to_frontier\"]}')"
}

curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/activate" \
  -H 'Content-Type: application/json' \
  -d "$(python3 -c "import json; print(json.dumps({'policy': json.load(open('$POL_A')), 'title': 'AB A', 'activated_by': 'ab_smoke'}))")" >/dev/null
route_one "policy_A"

curl -sfS -X POST "$BASE/api/company/companies/$CID/trace-router/activate" \
  -H 'Content-Type: application/json' \
  -d "$(python3 -c "import json; print(json.dumps({'policy': json.load(open('$POL_B')), 'title': 'AB B', 'activated_by': 'ab_smoke'}))")" >/dev/null
route_one "policy_B"

echo "trace-router A/B smoke OK"
