#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/company-os-active-binding.XXXXXX")"
trap 'rm -rf -- "$fixture"' EXIT

company_a='11111111-1111-4111-8111-111111111111'
company_b='22222222-2222-4222-8222-222222222222'
mkdir -m 700 "$fixture/company-os-tenants"
printf 'HSM_COMPANY_ID=%s\nHSM_PRINCIPAL_TOKEN=principal-a\n' "$company_a" >"$fixture/company-os-tenants/$company_a.env"
printf 'HSM_COMPANY_ID=%s\nHSM_PRINCIPAL_TOKEN=principal-b\n' "$company_b" >"$fixture/company-os-tenants/$company_b.env"
printf 'HSM_ACTIVE_COMPANY_SCHEMA=hsm.company_os.active_company.v1\nHSM_COMPANY_ID=%s\n' "$company_b" >"$fixture/company-os-active-company.env"
chmod 600 "$fixture/company-os-tenants/$company_a.env" \
  "$fixture/company-os-tenants/$company_b.env" \
  "$fixture/company-os-active-company.env"

resolved="$(HSM_COMPANY_OS_AUTH_HOME="$fixture" \
  HSM_COMMAND_RECEIPT_DIR="$fixture/receipts" \
  "$ROOT/scripts/company-os-resolve-binding.sh" "$company_b")"
[[ "$resolved" == "$fixture/company-os-tenants/$company_b.env" ]]
receipt="$(find "$fixture/receipts" -type f -name '*.json' -print -quit)"
[[ -n "$receipt" && -s "$receipt" ]] || {
  printf 'expected typed resolver receipt\n' >&2
  exit 1
}
/usr/bin/python3 - "$receipt" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
assert document["command_id"] == "company_os.credentials.resolve_binding"
assert document["legacy_path"] == "scripts/company-os-resolve-binding.sh"
assert document["status"] == "succeeded"
PY

if HSM_COMPANY_OS_AUTH_HOME="$fixture" \
  HSM_COMMAND_RECEIPT_DIR="$fixture/receipts" \
  "$ROOT/scripts/company-os-resolve-binding.sh" "$company_a" >/dev/null 2>&1; then
  printf 'expected active-company mismatch to fail closed\n' >&2
  exit 1
fi

mv "$fixture/company-os-active-company.env" "$fixture/company-os-active-company.real"
ln -s "$fixture/company-os-active-company.real" "$fixture/company-os-active-company.env"
if HSM_COMPANY_OS_AUTH_HOME="$fixture" \
  HSM_COMMAND_RECEIPT_DIR="$fixture/receipts" \
  "$ROOT/scripts/company-os-resolve-binding.sh" >/dev/null 2>&1; then
  printf 'expected symlinked active-company pointer to fail closed\n' >&2
  exit 1
fi

/usr/bin/python3 - "$fixture/receipts" <<'PY'
import json
import pathlib
import sys

statuses = sorted(
    json.loads(path.read_text(encoding="utf-8"))["status"]
    for path in pathlib.Path(sys.argv[1]).glob("*.json")
)
assert statuses == ["failed", "failed", "succeeded"], statuses
PY

printf 'company-os active binding shell contract: ok\n'
