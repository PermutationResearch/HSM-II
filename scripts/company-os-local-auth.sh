#!/usr/bin/env bash
# Sourced by company-os-up.sh after shared env files are loaded.
# Establishes one stable local API bearer without printing it or passing it on argv.

if [[ "${HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH:-0}" == "1" ]]; then
  export HSM_COMPANY_API_ALLOW_NO_AUTH=1
  export HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN=0
  export HSM_WORK_PACKAGE_ENFORCE_DELEGATION=0
  unset HSM_COMPANY_API_BEARER_TOKEN HSM_COMPANY_API_TOKEN
  return 0 2>/dev/null || exit 0
fi

export HSM_COMPANY_API_ALLOW_NO_AUTH=0
# The transport bearer proves that a caller may reach the local API; it does
# not identify the actor. Governed mutation routes must additionally resolve a
# live, company-bound principal token so receipts cannot fall back to an
# unverified actor or unscoped bearer authority.
export HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN=1
export HSM_WORK_PACKAGE_ENFORCE_DELEGATION=1

_company_auth_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
export HSM_COMPANY_API_BEARER_FILE="${HSM_COMPANY_API_BEARER_FILE:-$_company_auth_home/company-os-api.bearer}"
_company_auth_dir="$(dirname "$HSM_COMPANY_API_BEARER_FILE")"

(umask 077; mkdir -p "$_company_auth_dir")

if [[ -L "$HSM_COMPANY_API_BEARER_FILE" ]]; then
  echo "error: refusing symlink Company OS bearer file: $HSM_COMPANY_API_BEARER_FILE" >&2
  return 1 2>/dev/null || exit 1
fi

if [[ ! -f "$HSM_COMPANY_API_BEARER_FILE" ]]; then
  _company_auth_tmp="${HSM_COMPANY_API_BEARER_FILE}.tmp.$$"
  _company_auth_seed="${HSM_COMPANY_API_BEARER_TOKEN:-${HSM_COMPANY_API_TOKEN:-}}"
  if [[ -n "$_company_auth_seed" ]]; then
    (umask 077; printf '%s\n' "$_company_auth_seed" >"$_company_auth_tmp")
  elif command -v openssl >/dev/null 2>&1; then
    (umask 077; openssl rand -hex 32 >"$_company_auth_tmp")
  elif command -v python3 >/dev/null 2>&1; then
    (umask 077; python3 -c 'import secrets; print(secrets.token_hex(32))' >"$_company_auth_tmp")
  else
    echo "error: cannot generate local Company OS bearer (openssl or python3 required)." >&2
    return 1 2>/dev/null || exit 1
  fi
  chmod 600 "$_company_auth_tmp"
  mv "$_company_auth_tmp" "$HSM_COMPANY_API_BEARER_FILE"
fi

chmod 600 "$HSM_COMPANY_API_BEARER_FILE"
IFS= read -r HSM_COMPANY_API_BEARER_TOKEN <"$HSM_COMPANY_API_BEARER_FILE"
if [[ -z "$HSM_COMPANY_API_BEARER_TOKEN" ]]; then
  echo "error: Company OS bearer file is empty: $HSM_COMPANY_API_BEARER_FILE" >&2
  return 1 2>/dev/null || exit 1
fi
export HSM_COMPANY_API_BEARER_TOKEN

# Run capabilities use a distinct asymmetric authority. The API process reads
# the private seed; Zeron/Codex/Claude receive only the public verification key.
# Never derive this key from or export it alongside the transport bearer.
export HSM_RUN_CAPABILITY_SIGNING_KEY_FILE="${HSM_RUN_CAPABILITY_SIGNING_KEY_FILE:-$_company_auth_home/company-os-run-capability-signing.key}"
export HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE="${HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE:-$_company_auth_home/company-os-run-capability-signing.pub}"
if ! command -v node >/dev/null 2>&1; then
  echo "error: node is required to initialize Company OS run-capability signing authority." >&2
  return 1 2>/dev/null || exit 1
fi
node "$ROOT/scripts/company-os-run-capability-keygen.mjs" \
  "$HSM_RUN_CAPABILITY_SIGNING_KEY_FILE" \
  "$HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE"

# Local development still uses the same AES-256-GCM credential envelopes as
# production. Production injects this key from KMS/Vault; the local launcher
# keeps one stable, private key outside the repository so provider dispatch
# checkpoints and connector credentials do not silently fall back to plaintext
# or fail after every restart.
if [[ -z "${HSM_COMPANY_CREDENTIALS_KEY:-}" ]]; then
  export HSM_COMPANY_CREDENTIALS_KEY_FILE="${HSM_COMPANY_CREDENTIALS_KEY_FILE:-$_company_auth_home/company-credentials.key}"
  _company_credentials_dir="$(dirname "$HSM_COMPANY_CREDENTIALS_KEY_FILE")"
  (umask 077; mkdir -p "$_company_credentials_dir")
  if [[ -L "$HSM_COMPANY_CREDENTIALS_KEY_FILE" ]]; then
    echo "error: refusing symlink Company OS credentials key file: $HSM_COMPANY_CREDENTIALS_KEY_FILE" >&2
    return 1 2>/dev/null || exit 1
  fi
  if [[ ! -f "$HSM_COMPANY_CREDENTIALS_KEY_FILE" ]]; then
    _company_credentials_tmp="${HSM_COMPANY_CREDENTIALS_KEY_FILE}.tmp.$$"
    if command -v openssl >/dev/null 2>&1; then
      (umask 077; { printf 'base64:'; openssl rand -base64 32 | tr -d '\n'; printf '\n'; } >"$_company_credentials_tmp")
    elif command -v python3 >/dev/null 2>&1; then
      (umask 077; python3 -c 'import base64,secrets; print("base64:" + base64.b64encode(secrets.token_bytes(32)).decode())' >"$_company_credentials_tmp")
    else
      echo "error: cannot generate local Company OS credentials key (openssl or python3 required)." >&2
      return 1 2>/dev/null || exit 1
    fi
    chmod 600 "$_company_credentials_tmp"
    mv "$_company_credentials_tmp" "$HSM_COMPANY_CREDENTIALS_KEY_FILE"
  fi
  chmod 600 "$HSM_COMPANY_CREDENTIALS_KEY_FILE"
  IFS= read -r HSM_COMPANY_CREDENTIALS_KEY <"$HSM_COMPANY_CREDENTIALS_KEY_FILE"
  if [[ "$HSM_COMPANY_CREDENTIALS_KEY" != base64:* ]] || (( ${#HSM_COMPANY_CREDENTIALS_KEY} < 50 )); then
    echo "error: Company OS credentials key file is missing valid 32-byte base64 material" >&2
    return 1 2>/dev/null || exit 1
  fi
  export HSM_COMPANY_CREDENTIALS_KEY
  export HSM_COMPANY_CREDENTIALS_KEY_ID="${HSM_COMPANY_CREDENTIALS_KEY_ID:-local-v1}"
fi

# Global control-plane mutations are intentionally unavailable unless the
# operator names a separate platform principal. When enabled, keep its token
# in a second private file so tenant owner credentials never inherit global
# authority and privileged material is not placed on process arguments.
if [[ -n "${HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN:-}" && -z "${HSM_COMPANY_OS_PLATFORM_PRINCIPAL:-}" ]]; then
  echo "error: HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN requires HSM_COMPANY_OS_PLATFORM_PRINCIPAL" >&2
  return 1 2>/dev/null || exit 1
fi
if [[ -n "${HSM_COMPANY_OS_PLATFORM_PRINCIPAL:-}" ]]; then
  export HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE="${HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE:-$_company_auth_home/company-os-platform-principal.token}"
  _company_platform_auth_dir="$(dirname "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE")"
  (umask 077; mkdir -p "$_company_platform_auth_dir")

  if [[ -L "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE" ]]; then
    echo "error: refusing symlink Company OS platform principal file: $HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE" >&2
    return 1 2>/dev/null || exit 1
  fi
  if [[ ! -f "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE" ]]; then
    _company_platform_auth_tmp="${HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE}.tmp.$$"
    if [[ -n "${HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN:-}" ]]; then
      (umask 077; printf '%s\n' "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN" >"$_company_platform_auth_tmp")
    elif command -v openssl >/dev/null 2>&1; then
      (umask 077; openssl rand -hex 32 >"$_company_platform_auth_tmp")
    elif command -v python3 >/dev/null 2>&1; then
      (umask 077; python3 -c 'import secrets; print(secrets.token_hex(32))' >"$_company_platform_auth_tmp")
    else
      echo "error: cannot generate Company OS platform principal token (openssl or python3 required)." >&2
      return 1 2>/dev/null || exit 1
    fi
    chmod 600 "$_company_platform_auth_tmp"
    mv "$_company_platform_auth_tmp" "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE"
  fi

  chmod 600 "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE"
  IFS= read -r HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN <"$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE"
  if [[ -z "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN" ]]; then
    echo "error: Company OS platform principal file is empty: $HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE" >&2
    return 1 2>/dev/null || exit 1
  fi
  if (( ${#HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN} < 32 )); then
    echo "error: Company OS platform principal token must contain at least 32 characters" >&2
    return 1 2>/dev/null || exit 1
  fi
  if [[ "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN" == "$HSM_COMPANY_API_BEARER_TOKEN" ]]; then
    echo "error: Company OS platform principal token must differ from the transport bearer" >&2
    return 1 2>/dev/null || exit 1
  fi
  export HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN
fi

unset _company_auth_dir _company_auth_home _company_auth_seed _company_auth_tmp
unset _company_credentials_dir _company_credentials_tmp
unset _company_platform_auth_dir _company_platform_auth_tmp
