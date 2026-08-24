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

resolved="$(HSM_COMPANY_OS_AUTH_HOME="$fixture" "$ROOT/scripts/company-os-resolve-binding.sh" "$company_b")"
[[ "$resolved" == "$fixture/company-os-tenants/$company_b.env" ]]

if HSM_COMPANY_OS_AUTH_HOME="$fixture" "$ROOT/scripts/company-os-resolve-binding.sh" "$company_a" >/dev/null 2>&1; then
  printf 'expected active-company mismatch to fail closed\n' >&2
  exit 1
fi

mv "$fixture/company-os-active-company.env" "$fixture/company-os-active-company.real"
ln -s "$fixture/company-os-active-company.real" "$fixture/company-os-active-company.env"
if HSM_COMPANY_OS_AUTH_HOME="$fixture" "$ROOT/scripts/company-os-resolve-binding.sh" >/dev/null 2>&1; then
  printf 'expected symlinked active-company pointer to fail closed\n' >&2
  exit 1
fi

printf 'company-os active binding shell contract: ok\n'
