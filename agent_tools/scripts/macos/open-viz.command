#!/bin/bash
# Compatibility launcher for the retired HSM-II Studio.
# Company Console is the only supported operator UI.

set -euo pipefail

CONSOLE_URL="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:3050}/workspace/graph"

echo "HSM-II Studio was retired on 2026-08-31."
echo "Opening the canonical Company Console graph instead: ${CONSOLE_URL}"

if ! curl -fsS --max-time 2 "${CONSOLE_URL}" >/dev/null 2>&1; then
  echo "Company Console is not reachable. Start it from the repository root with:"
  echo "  bash scripts/company-os-up.sh"
  exit 1
fi

open "${CONSOLE_URL}"
