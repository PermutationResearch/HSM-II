#!/usr/bin/env bash
set -euo pipefail

# Resolve one protected Company OS principal binding without printing its
# credential. The active-company pointer is only a selection hint: this module
# verifies the selected tenant file and, when supplied, the immutable run grant
# company before returning the path used by the caller.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
expected_company_id="${1:-}"
auth_root="${HSM_COMPANY_OS_AUTH_HOME:-${HOME}/.hsmii}"
active_file="$auth_root/company-os-active-company.env"
binding_file=""

fail() {
  printf 'error: %s\n' "$1" >&2
  exit 1
}

private_mode() {
  stat -f '%Lp' "$1" 2>/dev/null || stat -c '%a' "$1"
}

read_env_value() {
  local path="$1" wanted="$2" key value
  while IFS='=' read -r key value; do
    if [[ "$key" == "$wanted" ]]; then
      printf '%s\n' "$value"
      return 0
    fi
  done <"$path"
  return 1
}

if [[ -n "${HSM_COMPANY_OS_BINDING_FILE:-}" ]]; then
  binding_file="$HSM_COMPANY_OS_BINDING_FILE"
elif [[ -f "$active_file" || -L "$active_file" ]]; then
  [[ -f "$active_file" && ! -L "$active_file" ]] \
    || fail 'active Company OS selection must be a regular non-symlink file'
  [[ "$(private_mode "$active_file")" == '600' ]] \
    || fail 'active Company OS selection must have mode 600'
  active_schema="$(read_env_value "$active_file" HSM_ACTIVE_COMPANY_SCHEMA || true)"
  active_company_id="$(read_env_value "$active_file" HSM_COMPANY_ID || true)"
  [[ "$active_schema" == 'hsm.company_os.active_company.v1' ]] \
    || fail 'active Company OS selection has an unsupported schema'
  [[ "$active_company_id" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$ ]] \
    || fail 'active Company OS selection has an invalid company id'
  binding_file="$auth_root/company-os-tenants/$active_company_id.env"
else
  binding_file="${HSM_BR_BV_BINDING_FILE:-$ROOT/.env.br-bv.local}"
fi

[[ "$binding_file" != *$'\n'* && "$binding_file" != *$'\r'* ]] \
  || fail 'Company OS binding path is malformed'
[[ -f "$binding_file" && ! -L "$binding_file" ]] \
  || fail 'Company OS principal binding is missing or unsafe'
[[ "$(private_mode "$binding_file")" == '600' ]] \
  || fail 'Company OS principal binding must have mode 600'

bound_company_id="$(read_env_value "$binding_file" HSM_COMPANY_ID || true)"
principal_token="$(read_env_value "$binding_file" HSM_PRINCIPAL_TOKEN || true)"
[[ "$bound_company_id" =~ ^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}$ ]] \
  || fail 'Company OS principal binding has an invalid company id'
[[ -n "$principal_token" && "$principal_token" != *$'\n'* && "$principal_token" != *$'\r'* ]] \
  || fail 'Company OS principal binding has no usable credential'
if [[ -n "$expected_company_id" && "$bound_company_id" != "$expected_company_id" ]]; then
  fail 'Company OS principal binding does not match the admitted company'
fi

printf '%s\n' "$binding_file"

unset expected_company_id auth_root active_file binding_file active_schema active_company_id \
  bound_company_id principal_token
