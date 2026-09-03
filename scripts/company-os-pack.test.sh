#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PACK="$ROOT/packs/gestion-velora-property-management"

validate_output="$(bash "$ROOT/scripts/company-os" pack validate "$PACK")"
printf '%s\n' "$validate_output" | rg -q '"ok": true'
printf '%s\n' "$validate_output" | rg -q 'gestion-velora\.property-management'

preview_output="$(bash "$ROOT/scripts/company-os" pack preview "$PACK" --task prepare_board_minutes --scope company.profile)"
printf '%s\n' "$preview_output" | rg -q '"mode": "diagnostic_only"'
printf '%s\n' "$preview_output" | rg -q '"permissions_are_host_derived": true'

test_output="$(bash "$ROOT/scripts/company-os" pack test "$PACK")"
printf '%s\n' "$test_output" | rg -q '"execution": "offline_contract_checks_only"'
printf '%s\n' "$test_output" | rg -q 'board-minutes-fr-ca\.json'

if bash "$ROOT/scripts/company-os" pack export "$PACK" >/dev/null 2>&1; then
  echo "unredacted pack export unexpectedly succeeded" >&2
  exit 1
fi

echo "company-os pack contract: ok"
