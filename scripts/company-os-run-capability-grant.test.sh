#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BROKER="$ROOT/scripts/company-os-provider-broker"
TEST_TMP="$(mktemp -d)"
trap 'rm -rf "$TEST_TMP"' EXIT

mkdir -p "$TEST_TMP/bin" "$TEST_TMP/home/.hsmii"
printf '%s\n' 'grant-signing-test-secret' >"$TEST_TMP/home/.hsmii/company-os-api.bearer"
chmod 600 "$TEST_TMP/home/.hsmii/company-os-api.bearer"

cat >"$TEST_TMP/bin/omp" <<'EOF'
#!/bin/bash
touch "${COMPANY_OS_TEST_PROVIDER_MARKER:?}"
EOF
chmod +x "$TEST_TMP/bin/omp"

company_id='00000000-0000-4000-8000-000000000001'
run_id='00000000-0000-4000-8000-000000000002'
model='openrouter/stealth/ox-alpha'

signed_file="$TEST_TMP/signed-grant"
/usr/bin/python3 - \
  "$TEST_TMP/home/.hsmii/company-os-api.bearer" "$company_id" "$run_id" "$model" \
  >"$signed_file" <<'PY'
import base64
import hashlib
import hmac
import json
import pathlib
import sys
import time

key_path, company_id, run_id, model = sys.argv[1:]
claims = {
    "schema": "hsm.company_os.run_capability_grant.v1",
    "grant_id": "00000000-0000-4000-8000-000000000003",
    "company_id": company_id,
    "principal": "test-owner",
    "role": "owner",
    "run_id": run_id,
    "task_id": None,
    "provider": "omp",
    "model": model,
    "scopes": ["company_os:tasks"],
    "mcp_tools": ["company_os_health", "company_os_dashboard"],
    "workspace_roots": ["/private/tmp/company-os-grant-test"],
    "command_prefixes": ["git status", "git diff"],
    "egress_domains": ["127.0.0.1", "localhost"],
    "allow_subagents": False,
    "risk_ceiling": 0.65,
    "policy_version": "policy-test-v1",
    "issued_at_unix": int(time.time()) - 1,
    "expires_at_unix": int(time.time()) + 300,
    "delegable": False,
}
payload = json.dumps(claims, separators=(",", ":"), ensure_ascii=True).encode()
encoded = base64.urlsafe_b64encode(payload).rstrip(b"=").decode()
secret = pathlib.Path(key_path).read_text(encoding="utf-8").strip().encode()
signature = hmac.new(secret, b"hsm.company_os.run_capability_grant.v1\0" + payload, hashlib.sha256).hexdigest()
print(encoded)
print(signature)
PY
grant_payload="$(sed -n '1p' "$signed_file")"
grant_signature="$(sed -n '2p' "$signed_file")"

ambient=(
  "PATH=$TEST_TMP/bin:/usr/bin:/bin"
  "HOME=$TEST_TMP/home"
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp"
  'COMPANY_OS_BROKER_PROVIDER=omp'
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id"
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner'
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks'
  "COMPANY_OS_BROKER_RUN_ID=$run_id"
  "COMPANY_OS_BROKER_MODEL=$model"
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=omp'
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=$model"
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=grant-test'
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny'
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=$model"
  "COMPANY_OS_TEST_PROVIDER_MARKER=$TEST_TMP/provider-launched"
)

if env -i "${ambient[@]}" "$BROKER" --provider omp --protocol acp \
  >"$TEST_TMP/missing.out" 2>"$TEST_TMP/missing.err"; then
  echo 'expected ambient metadata without a signed run grant to fail closed' >&2
  exit 1
fi
grep -q 'signed run capability grant is required' "$TEST_TMP/missing.err"
[[ ! -e "$TEST_TMP/provider-launched" ]]

if env -i "${ambient[@]}" \
  "COMPANY_OS_BROKER_RUN_GRANT=$grant_payload" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=${grant_signature%?}0" \
  "$BROKER" --provider omp --protocol acp \
  >"$TEST_TMP/tampered.out" 2>"$TEST_TMP/tampered.err"; then
  echo 'expected a tampered run grant to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant signature is invalid' "$TEST_TMP/tampered.err"
[[ ! -e "$TEST_TMP/provider-launched" ]]

if env -i "${ambient[@]}" \
  'COMPANY_OS_BROKER_PROVIDER=codex' \
  "COMPANY_OS_BROKER_RUN_GRANT=$grant_payload" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$grant_signature" \
  "$BROKER" --provider codex --protocol acp \
  >"$TEST_TMP/mismatch.out" 2>"$TEST_TMP/mismatch.err"; then
  echo 'expected grant/environment contradiction to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant provider contradicts the selected provider' "$TEST_TMP/mismatch.err"
[[ ! -e "$TEST_TMP/provider-launched" ]]

env -i "${ambient[@]}" \
  "COMPANY_OS_BROKER_RUN_GRANT=$grant_payload" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$grant_signature" \
  "$BROKER" --provider omp --protocol acp
[[ -e "$TEST_TMP/provider-launched" ]]

echo 'company-os run capability grant tests passed'
