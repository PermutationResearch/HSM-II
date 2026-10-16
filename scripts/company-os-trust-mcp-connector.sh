#!/usr/bin/env bash
# Trust a company-registered MCP connector as a person, from your own terminal.
#
# Usage:
#   bash scripts/company-os-trust-mcp-connector.sh <connector_key> [company_id]
#
# Company OS refuses trust from the principal that registered the connector and
# from any model-driven principal, so run this yourself with your own principal
# token. The script shows the connector's current launch line and descriptor
# digest, asks you to confirm, then trusts exactly that digest.
#
# Secrets never reach argv or the screen: the transport bearer is read from
# HSM_COMPANY_API_BEARER_FILE and your principal token from a hidden prompt (or
# from HSM_TRUST_PRINCIPAL_TOKEN_FILE when set).
#
# Env (optional):
#   HSM_COMPANY_API_BASE            — default http://127.0.0.1:3847
#   HSM_COMPANY_API_BEARER_FILE     — default ~/.hsmii/company-os-api.bearer
#   HSM_TRUST_PRINCIPAL_TOKEN_FILE  — file holding your principal token

set -euo pipefail

connector_key="${1:-}"
if [[ -z "$connector_key" ]]; then
  echo "usage: bash scripts/company-os-trust-mcp-connector.sh <connector_key> [company_id]" >&2
  exit 2
fi

auth_home="${HSM_COMPANY_OS_AUTH_HOME:-${HSMII_HOME:-$HOME/.hsmii}}"
company_id="${2:-}"
if [[ -z "$company_id" && -f "$auth_home/company-os-active-company.env" ]]; then
  company_id="$(sed -n 's/^HSM_COMPANY_ID=//p' "$auth_home/company-os-active-company.env" | tr -d "'\"" | head -n 1)"
fi
if [[ ! "$company_id" =~ ^[0-9a-fA-F-]{36}$ ]]; then
  echo "error: pass the company id as the second argument" >&2
  exit 2
fi

api_base="${HSM_COMPANY_API_BASE:-http://127.0.0.1:3847}"
bearer_file="${HSM_COMPANY_API_BEARER_FILE:-$auth_home/company-os-api.bearer}"
if [[ ! -r "$bearer_file" ]]; then
  echo "error: cannot read the API bearer file: $bearer_file" >&2
  exit 1
fi
bearer="$(tr -d '[:space:]' <"$bearer_file")"

if [[ -n "${HSM_TRUST_PRINCIPAL_TOKEN_FILE:-}" ]]; then
  principal="$(tr -d '[:space:]' <"$HSM_TRUST_PRINCIPAL_TOKEN_FILE")"
else
  read -r -s -p "Your Company OS principal token (hidden): " principal
  echo
fi
if [[ -z "$principal" ]]; then
  echo "error: no principal token given" >&2
  exit 1
fi

registry_url="$api_base/api/company/companies/$company_id/connectors/registry"

# Headers go through curl's config on stdin so neither token appears in argv.
api() {
  local method="$1" url="$2" body="${3:-}"
  local -a data=()
  [[ -n "$body" ]] && data=(--data "$body")
  printf 'header = "authorization: Bearer %s"\nheader = "x-hsm-principal-token: %s"\n' \
    "$bearer" "$principal" |
    curl -sS -m 60 -K - -X "$method" -H 'content-type: application/json' \
      -w '\n%{http_code}' ${data[@]+"${data[@]}"} "$url"
}

response="$(api GET "$registry_url")"
status="${response##*$'\n'}"
if [[ "$status" != "200" ]]; then
  echo "error: listing the registry returned HTTP $status" >&2
  printf '%s\n' "${response%$'\n'*}" >&2
  exit 1
fi

connector="$(printf '%s' "${response%$'\n'*}" | python3 -I -c '
import json, sys
key = sys.argv[1]
for row in json.load(sys.stdin).get("connectors", []):
    if row.get("key") == key:
        print(json.dumps(row))
        break
' "$connector_key")"
if [[ -z "$connector" ]]; then
  echo "error: no connector with key '$connector_key' in company $company_id" >&2
  exit 1
fi

field() { printf '%s' "$connector" | python3 -I -c 'import json,sys; v=json.load(sys.stdin).get(sys.argv[1]); print(" ".join(v) if isinstance(v,list) else ("" if v is None else v))' "$1"; }

digest="$(field source_digest)"
echo "Connector    : $connector_key ($(field label))"
echo "Registered by: $(field created_by)"
echo "Transport    : $(field transport)"
echo "Launch       : $(field command) $(field args)$(field endpoint_url)"
echo "Env refs     : $(field env_refs)"
echo "Trust state  : $(field trust_state)"
echo "Digest       : $digest"

if [[ "$(field trust_state)" == "trusted" ]]; then
  echo "Already trusted by $(field trusted_by) at $(field trusted_at)."
  exit 0
fi

read -r -p "Trust this exact connector? Type 'trust' to confirm: " answer
if [[ "$answer" != "trust" ]]; then
  echo "Not trusted."
  exit 1
fi

body="$(python3 -I -c 'import json,sys; print(json.dumps({"source_digest": sys.argv[1]}))' "$digest")"
response="$(api POST "$registry_url/$connector_key/trust" "$body")"
status="${response##*$'\n'}"
if [[ "$status" != "200" ]]; then
  echo "error: trust returned HTTP $status" >&2
  printf '%s\n' "${response%$'\n'*}" >&2
  exit 1
fi
printf '%s' "${response%$'\n'*}" | python3 -I -c '
import json, sys
row = json.load(sys.stdin)["connector"]
print("Trusted: {} by {} at {}".format(row["key"], row["trusted_by"], row["trusted_at"]))
'
