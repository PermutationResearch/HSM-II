#!/usr/bin/env bash
# Enforce Aithy-style line budget on http_api.rs (router orchestrator only).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FILE="$ROOT/src/company_os/http_api.rs"
CAP="${HSM_HTTP_API_LINE_BUDGET:-500}"
LINES="$(wc -l < "$FILE" | tr -d ' ')"
echo "http_api.rs: $LINES lines (budget $CAP)"
if [[ "$LINES" -le "$CAP" ]]; then
  echo "OK: within budget"
  exit 0
fi
echo "FAIL: exceeds line budget — see docs/company-os/HTTP_API_LINE_BUDGET.md"
exit 1
