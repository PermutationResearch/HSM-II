#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PACK="$ROOT/packs/gestion-velora-property-management"
RECEIPT_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-pack-command-receipts.XXXXXX")"
trap 'rm -rf "$RECEIPT_DIR"' EXIT
export HSM_COMMAND_RECEIPT_DIR="$RECEIPT_DIR"

validate_output="$(bash "$ROOT/scripts/company-os" pack validate "$PACK")"
typed_validate_output="$(cargo run --quiet -p company-os-pack-cli -- pack validate "$PACK")"
if [[ "$validate_output" != "$typed_validate_output" ]]; then
  echo "compatibility wrapper output differs from typed pack CLI" >&2
  exit 1
fi
printf '%s\n' "$validate_output" | rg -q '"ok": true'
printf '%s\n' "$validate_output" | rg -q 'gestion-velora\.property-management'
rg -q '"command_id": "company_os.pack.validate"' "$RECEIPT_DIR"/*.json

# Preview bundles carry an expiry timestamp and a digest over it, so byte
# parity is impossible across two invocations; compare everything else.
stable_preview() {
  python3 -c 'import json,sys; d=json.load(sys.stdin); d["bundle"].pop("digest", None); d["bundle"].pop("expiresAt", None); print(json.dumps(d, sort_keys=True))'
}
preview_output="$(bash "$ROOT/scripts/company-os" pack preview "$PACK" --task prepare_board_minutes --scope company.profile)"
typed_preview_output="$(cargo run --quiet -p company-os-pack-cli -- pack preview "$PACK" --task prepare_board_minutes --scope company.profile)"
if [[ "$(printf '%s\n' "$preview_output" | stable_preview)" != "$(printf '%s\n' "$typed_preview_output" | stable_preview)" ]]; then
  echo "compatibility wrapper preview output differs from typed pack CLI" >&2
  exit 1
fi
printf '%s\n' "$preview_output" | rg -q '"mode": "diagnostic_only"'
printf '%s\n' "$preview_output" | rg -q '"permissions_are_host_derived": true'

test_output="$(bash "$ROOT/scripts/company-os" pack test "$PACK")"
typed_test_output="$(cargo run --quiet -p company-os-pack-cli -- pack test "$PACK")"
if [[ "$test_output" != "$typed_test_output" ]]; then
  echo "compatibility wrapper test output differs from typed pack CLI" >&2
  exit 1
fi
printf '%s\n' "$test_output" | rg -q '"execution": "offline_contract_checks_only"'
printf '%s\n' "$test_output" | rg -q 'board-minutes-fr-ca\.json'

# An unredacted export fails inside the typed CLI (exit 1); the receipt records
# a `failed` command, not a policy refusal.
if bash "$ROOT/scripts/company-os" pack export "$PACK" >/dev/null 2>&1; then
  echo "unredacted pack export unexpectedly succeeded" >&2
  exit 1
fi
rg -q '"command_id": "company_os.pack.export"' "$RECEIPT_DIR"/*.json
rg -l '"status": "failed"' "$RECEIPT_DIR"/*.json | xargs rg -q '"company_os.pack.export"'

# Approval-gated operations are refused by policy from an unconfigured local
# checkout: there is no approvals authority in the file ledger and no
# idempotency key was supplied. The refusal itself is receipted.
if bash "$ROOT/scripts/company-os" pack install "$PACK" >/dev/null 2>&1; then
  echo "pack install unexpectedly ran without an approval" >&2
  exit 1
fi
rg -l '"status": "refused"' "$RECEIPT_DIR"/*.json | xargs rg -q '"company_os.pack.install"'

receipt_count="$(find "$RECEIPT_DIR" -maxdepth 1 -type f -name '*.json' | wc -l | tr -d ' ')"
if [[ "$receipt_count" -lt 5 ]]; then
  echo "expected receipts for validate, preview, test, failed export, and refused install; got $receipt_count" >&2
  exit 1
fi

echo "company-os pack contract: ok"
