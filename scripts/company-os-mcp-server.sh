#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
binding_file="$("$ROOT/scripts/company-os-resolve-binding.sh")"
auth_root="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-${HOME}/.hsmii}}"
bearer_file="${HSM_COMPANY_API_BEARER_FILE:-$auth_root/company-os-api.bearer}"
server_entry="${1:-$ROOT/services/company-os-mcp-server/dist/mcp-server.js}"

if [[ ! -f "$binding_file" || -L "$binding_file" ]]; then
  echo "error: canonical Company OS principal binding is missing or unsafe: $binding_file" >&2
  exit 1
fi
if [[ ! -f "$bearer_file" || -L "$bearer_file" ]]; then
  echo "error: canonical Company OS bearer file is missing or unsafe: $bearer_file" >&2
  exit 1
fi

binding_mode="$(stat -f '%Lp' "$binding_file" 2>/dev/null || stat -c '%a' "$binding_file")"
bearer_mode="$(stat -f '%Lp' "$bearer_file" 2>/dev/null || stat -c '%a' "$bearer_file")"
if [[ "$binding_mode" != "600" || "$bearer_mode" != "600" ]]; then
  echo "error: Company OS credential files must have mode 600" >&2
  exit 1
fi

company_id=""
principal_token=""
while IFS='=' read -r key value; do
  case "$key" in
    HSM_COMPANY_ID) company_id="$value" ;;
    HSM_PRINCIPAL_TOKEN) principal_token="$value" ;;
  esac
done <"$binding_file"
IFS= read -r bearer_token <"$bearer_file"

corpus_binding_file="${HSM_AI_CORPUS_BINDING_FILE:-$auth_root/private-corpus/active.env}"
if [[ -z "${HSM_AI_CORPUS_INDEX:-}" && -z "${HSM_AI_CORPUS_SHA256:-}" \
  && -e "$corpus_binding_file" ]]; then
  if [[ ! -f "$corpus_binding_file" || -L "$corpus_binding_file" ]]; then
    echo "error: private corpus binding must be a regular non-symlink file" >&2
    exit 1
  fi
  corpus_binding_mode="$(stat -f '%Lp' "$corpus_binding_file" 2>/dev/null || stat -c '%a' "$corpus_binding_file")"
  if [[ "$corpus_binding_mode" != "600" ]]; then
    echo "error: private corpus binding must have mode 600" >&2
    exit 1
  fi
  while IFS='=' read -r key value; do
    case "$key" in
      HSM_AI_CORPUS_INDEX) HSM_AI_CORPUS_INDEX="$value" ;;
      HSM_AI_CORPUS_SHA256) HSM_AI_CORPUS_SHA256="$value" ;;
    esac
  done <"$corpus_binding_file"
  if [[ "${HSM_AI_CORPUS_INDEX:-}" != /* \
    || ! "${HSM_AI_CORPUS_SHA256:-}" =~ ^[a-fA-F0-9]{64}$ ]]; then
    echo "error: private corpus binding is incomplete or malformed" >&2
    exit 1
  fi
  export HSM_AI_CORPUS_INDEX HSM_AI_CORPUS_SHA256
fi

if [[ ! "$company_id" =~ ^[0-9a-fA-F-]{36}$ || -z "$principal_token" || -z "$bearer_token" ]]; then
  echo "error: canonical Company OS bearer/principal/company binding is incomplete" >&2
  exit 1
fi

export HSM_COMPANY_ID="$company_id"
export HSM_COMPANY_PRINCIPAL_COMPANY_ID="$company_id"
export HSM_COMPANY_PRINCIPAL_TOKEN="$principal_token"
export HSM_COMPANY_API_BEARER_TOKEN="$bearer_token"

unset binding_mode bearer_mode company_id principal_token bearer_token auth_root bearer_file binding_file \
  corpus_binding_file corpus_binding_mode key value

if [[ "${HSM_COMPANY_OS_MCP_CORPUS_PROBE:-0}" == "1" ]]; then
  printf 'corpus_set=%s digest_set=%s\n' \
    "${HSM_AI_CORPUS_INDEX:+yes}" "${HSM_AI_CORPUS_SHA256:+yes}"
  exit 0
fi

if [[ "${HSM_COMPANY_OS_MCP_AUTH_PROBE:-0}" == "1" ]]; then
  printf 'bearer_set=yes principal_set=yes company_set=yes\n'
  exit 0
fi

exec node "$server_entry"
