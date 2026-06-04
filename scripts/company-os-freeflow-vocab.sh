#!/usr/bin/env bash
# Export Company OS dictation vocabulary for macOS FreeFlow custom vocabulary.
# Usage: bash scripts/company-os-freeflow-vocab.sh [company_id]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

CONSOLE_URL="${HSM_CONSOLE_NEXT_URL:-http://127.0.0.1:3050}"
HSM_URL="${HSM_CONSOLE_URL:-${HSM_URL:-http://127.0.0.1:3847}}"

company_id="${1:-}"
if [[ -z "$company_id" ]]; then
  company_id="$(curl -sfS "${HSM_URL}/api/company/companies" 2>/dev/null | python3 -c "
import json,sys
try:
  d=json.load(sys.stdin)
  cos=d.get('companies') or d if isinstance(d,list) else []
  if isinstance(cos, dict): cos=cos.get('companies') or []
  print((cos[0] or {}).get('id','') if cos else '')
except Exception:
  print('')
" 2>/dev/null || true)"
fi

if [[ -z "$company_id" ]]; then
  echo "error: pass company_id or ensure hsm_console lists companies at ${HSM_URL}" >&2
  exit 1
fi

url="${CONSOLE_URL}/api/operator-dictation/vocabulary?companyId=${company_id}&format=text"
echo "# Company OS vocabulary for FreeFlow (company=${company_id})" >&2
echo "# Paste below into FreeFlow Settings → Custom vocabulary (one term per line)" >&2
echo "# Source: ${url}" >&2
echo "" >&2

if ! curl -sfS "$url"; then
  echo "error: fetch failed — is Company Console up? bash scripts/company-os-up.sh" >&2
  exit 1
fi

echo "" >&2
