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
if [[ "${HSM_ADMISSION_CHAT_ONLY:-}" == 1 ]]; then
  # The memory API quarantines unreviewed agent claims. Provision the same
  # test identity as memory_review_tests.rs in the gate's disposable DB.
  db=${HSM_COMPANY_OS_DATABASE_URL##*/}
  [[ "$db" =~ ^hsm_startup_gate_[0-9]+_[0-9]+$ ]] || exit 2
  base=${HSM_STARTUP_GATE_PG_BASE:-postgres://hsm:hsm@127.0.0.1:5432}
  [[ "$base" =~ ^postgres://[^/]+@127[.]0[.]0[.]1:[0-9]+$ ]] || exit 2
  read -r company owner_token_id < <(node -e '
    const {company, bootstrap} = JSON.parse(require("node:fs").readFileSync(process.argv[1]));
    console.log(company.id, bootstrap.governance.token_id);
  ' "$auth/company.json")
  [[ "${OLLAMA_MODEL:-}" == qwen2.5:0.5b ]] || exit 2
  psql -Xq "$base/$db" -v model="$OLLAMA_MODEL" -v ON_ERROR_STOP=1 -v company="$company" -v owner="$owner_token_id" <<'SQL'
BEGIN;
SELECT company_set_tenant_context(:'company'::uuid);
-- Same baseline as http_worker/tests.rs. Native execution requires an
-- adopted model. The trigger records the initial adoption in this tenant.
INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd)
VALUES (:'company',true,false,2,1);
INSERT INTO company_active_model(company_id,model_id,adopted_by)
VALUES (:'company',:'model','agent-chat-test-owner');
INSERT INTO user_identities(company_id,provider,provider_user_id)
VALUES (:'company','test-human','agent-chat-test-owner')
RETURNING id AS identity_id,internal_user_id AS user_id \gset
INSERT INTO company_roles(company_id,role_key,display_name)
VALUES (:'company','owner','Owner') ON CONFLICT DO NOTHING;
SELECT id AS role_id FROM company_roles WHERE company_id=:'company' AND role_key='owner' \gset
INSERT INTO company_role_bindings(company_id,role_id,principal_type,principal_ref)
VALUES (:'company',:'role_id','user',:'user_id') RETURNING id AS binding_id \gset
INSERT INTO company_review_human_authorities(company_id,principal_token_id,company_agent_id,
  principal_name,principal_role,token_hash,token_expires_at,user_identity_id,
  role_binding_id,user_role_key,attested_by)
SELECT t.company_id,t.id,a.id,t.principal,lower(a.role),t.token_hash,t.expires_at,
  :'identity_id',:'binding_id','owner','test-fixture'
FROM company_principal_tokens t JOIN company_agents a
  ON a.company_id=t.company_id AND a.id=t.principal_id
WHERE t.company_id=:'company' AND t.id=:'owner' AND t.principal='owner'
  AND a.adapter_type IS NULL AND a.role='owner'
RETURNING principal_token_id AS fixture_token_id \gset
COMMIT;
SQL
  unset PGPASSWORD HSM_STARTUP_GATE_PG_BASE HSM_COMPANY_CREDENTIALS_KEY HSM_COMPANY_CREDENTIALS_KEY_ID
fi
operator=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
printf '%s' "$operator" > "$auth/operator"
unset HSM_OPERATOR_AUTH_OPEN
# Only the browser suite builds and verifies the standalone renderer.
if [[ "${HSM_ADMISSION_CHAT_ONLY:-}" != 1 ]]; then
  HSM_COMPANY_OS_AUTH_HOME="$auth" HOME="$auth" OPERATOR_SECRET="$operator" \
    HSM_CONSOLE_URL="$HSM_ADMISSION_API" HOSTNAME=127.0.0.1 PORT=3050 \
    node web/company-console/.next/standalone/server.js &
  server=$!
  export HSM_CONSOLE_URL=http://127.0.0.1:3050
  curl -fsS --retry 4 --retry-connrefused --retry-delay 1 --max-time 3 \
    "$HSM_CONSOLE_URL/vendor/openui/renderer.js" -o /dev/null
  kill -0 "$server"
fi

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
