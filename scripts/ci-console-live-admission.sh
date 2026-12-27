#!/usr/bin/env bash
# Run inside check-committed-tree-starts.sh after the refusal and positive
# authentication probes. The browser gets a fresh owner for this scratch DB.
set -euo pipefail
umask 077
[[ $# -gt 0 && ${HSM_ADMISSION_API:-} =~ ^http://127[.]0[.]0[.]1:[0-9]+$ ]] || exit 2
: "${HSMII_HOME:?}" "${HSM_COMPANY_API_BEARER_TOKEN:?}" "${HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN:?}"
mkdir -p "$HSMII_HOME"
auth=$(mktemp -d "$HSMII_HOME/admission.XXXXXXXX")
server=""
live=""
cleanup() {
  if [[ -n "$live" ]]; then
    kill "$live" 2>/dev/null || true
    wait "$live" 2>/dev/null || true
  fi
  if [[ -n "$server" ]]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  fi
  rm -rf "$auth"
}
trap cleanup EXIT

# Bootstrap the owner via the normal company creation API. Keep its response
# and the random operator secret in private files outside the checkout.
curl -fsS -m 15 -H "Authorization: Bearer $HSM_COMPANY_API_BEARER_TOKEN" \
  -H "x-hsm-principal-token: $HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN" \
  -H 'Content-Type: application/json' \
  --data '{"slug":"admission-ci","display_name":"Admission CI"}' \
  "$HSM_ADMISSION_API/api/company/companies" > "$auth/company.json"
operator=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
printf '%s' "$operator" > "$auth/operator"
unset HSM_OPERATOR_AUTH_OPEN
HSM_COMPANY_OS_AUTH_HOME="$auth" HOME="$auth" OPERATOR_SECRET="$operator" \
  HSM_CONSOLE_URL="$HSM_ADMISSION_API" HOSTNAME=127.0.0.1 PORT=3050 \
  node web/company-console/.next/standalone/server.js &
server=$!
export HSM_CONSOLE_URL=http://127.0.0.1:3050
curl -fsS --retry 4 --retry-connrefused --retry-delay 1 --max-time 3 \
  "$HSM_CONSOLE_URL/vendor/openui/renderer.js" -o /dev/null
kill -0 "$server"

# The production device identity backend requires macOS Keychain. Keep the
# standalone production renderer for the full suite, and exercise the live
# signed-device flow on Linux with the supported private development store.
(
  cd web/company-console
  export HSM_COMPANY_OS_AUTH_HOME="$auth" HOME="$auth" OPERATOR_SECRET="$operator"
  export HSM_CONSOLE_URL="$HSM_ADMISSION_API" HSM_DEVICE_IDENTITY_BACKEND=file
  export NODE_ENV=development NEXT_TELEMETRY_DISABLED=1
  exec node node_modules/next/dist/bin/next dev --hostname 127.0.0.1 --port 3051
) &
live=$!
export HSM_ADMISSION_URL=http://127.0.0.1:3051
curl -fsS --retry 4 --retry-connrefused --retry-delay 1 \
  "$HSM_ADMISSION_URL/workspace/mission-control" -o /dev/null
kill -0 "$live"
unset HSM_COMPANY_API_BEARER_TOKEN HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN
unset HSM_COMPANY_OS_MIGRATION_DATABASE_URL HSM_COMPANY_OS_EXECUTOR_DATABASE_URL
unset HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL HSM_COMPANY_OS_READ_ONLY_DATABASE_URL
unset HSM_COMPANY_OS_DATABASE_URL HSMII_HOME
HSM_ADMISSION_LIVE=1 HSM_ADMISSION_AUTH_DIR="$auth" "$@"
