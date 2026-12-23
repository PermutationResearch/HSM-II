#!/usr/bin/env bash
# shellcheck disable=SC2034,SC2317  # OPERATOR_AUTH_SOURCE is read by company-os-up.sh; return||exit is the sourced-script idiom
# Sourced by company-os-up.sh right after company-os-local-auth.sh.
# Gives the Company Console operator routes a real secret instead of open mode.
#
# Order of precedence (web/company-console/app/lib/auth.ts reads OPERATOR_SECRET):
#   1. OPERATOR_SECRET already set (shell, shared env file, or Console .env*): use it.
#   2. HSM_OPERATOR_SECRET set: use it as OPERATOR_SECRET (the Rust tools and the
#      meta-harness clients already accept that alias).
#   3. HSM_OPERATOR_AUTH_OPEN=1 set by the operator: stay in open mode (local
#      development only; the Console still refuses it under NODE_ENV=production).
#   4. Otherwise: generate a 32-byte hex secret once, keep it in a mode-0600 file
#      under the Company OS auth home (the same home as company-os-api.bearer),
#      and export it so hsm_console, the agent tools, and the Console all agree.
#
# The secret is never printed and never passed on argv. Callers read
# OPERATOR_AUTH_SOURCE (file | env | open) to tell the operator where it lives.

OPERATOR_AUTH_SOURCE=""

_operator_secret_trimmed="$(printf '%s' "${OPERATOR_SECRET:-}" | tr -d '[:space:]')"

_operator_console_env_defines_secret() {
  local dir="${ROOT:-.}/web/company-console" file
  for file in .env.local .env.development.local .env.development .env; do
    if [[ -f "$dir/$file" ]] \
      && grep -Eqs '^[[:space:]]*(export[[:space:]]+)?OPERATOR_SECRET=[[:space:]]*[^[:space:]#"'"'"']' "$dir/$file"; then
      return 0
    fi
  done
  return 1
}

if [[ -n "$_operator_secret_trimmed" ]]; then
  OPERATOR_AUTH_SOURCE="env"
elif [[ -n "$(printf '%s' "${HSM_OPERATOR_SECRET:-}" | tr -d '[:space:]')" ]]; then
  export OPERATOR_SECRET="$HSM_OPERATOR_SECRET"
  OPERATOR_AUTH_SOURCE="env"
elif [[ "${HSM_OPERATOR_AUTH_OPEN:-}" == "1" ]]; then
  OPERATOR_AUTH_SOURCE="open"
elif _operator_console_env_defines_secret; then
  # Next.js loads the Console's own .env files; an exported secret would override
  # the one the operator already chose there.
  OPERATOR_AUTH_SOURCE="env"
else
  _operator_auth_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
  export HSM_OPERATOR_SECRET_FILE="${HSM_OPERATOR_SECRET_FILE:-$_operator_auth_home/company-os-operator.secret}"
  _operator_auth_dir="$(dirname "$HSM_OPERATOR_SECRET_FILE")"
  (umask 077; mkdir -p "$_operator_auth_dir")

  if [[ -L "$HSM_OPERATOR_SECRET_FILE" ]]; then
    echo "error: refusing symlink Company OS operator secret file: $HSM_OPERATOR_SECRET_FILE" >&2
    return 1 2>/dev/null || exit 1
  fi

  if [[ ! -f "$HSM_OPERATOR_SECRET_FILE" ]]; then
    _operator_auth_tmp="${HSM_OPERATOR_SECRET_FILE}.tmp.$$"
    if command -v openssl >/dev/null 2>&1; then
      (umask 077; openssl rand -hex 32 >"$_operator_auth_tmp")
    elif command -v python3 >/dev/null 2>&1; then
      (umask 077; python3 -c 'import secrets; print(secrets.token_hex(32))' >"$_operator_auth_tmp")
    else
      echo "error: cannot generate the Company Console operator secret (openssl or python3 required)." >&2
      return 1 2>/dev/null || exit 1
    fi
    chmod 600 "$_operator_auth_tmp"
    mv "$_operator_auth_tmp" "$HSM_OPERATOR_SECRET_FILE"
  fi

  chmod 600 "$HSM_OPERATOR_SECRET_FILE"
  IFS= read -r OPERATOR_SECRET <"$HSM_OPERATOR_SECRET_FILE" || true
  if (( ${#OPERATOR_SECRET} < 32 )); then
    echo "error: Company Console operator secret file must hold at least 32 characters: $HSM_OPERATOR_SECRET_FILE" >&2
    unset OPERATOR_SECRET
    return 1 2>/dev/null || exit 1
  fi
  export OPERATOR_SECRET
  OPERATOR_AUTH_SOURCE="file"
fi

unset -f _operator_console_env_defines_secret
unset _operator_secret_trimmed _operator_auth_home _operator_auth_dir _operator_auth_tmp
