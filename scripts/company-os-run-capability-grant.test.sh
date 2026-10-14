#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Test the production grant-validation seam directly. The typed command runner
# and provider launch matrix have their own tests; this fixture never dispatches
# a provider or builds the root workspace.
BROKER="$ROOT/scripts/provider-broker-implementation"
REAL_NODE="$(command -v node)"
TEST_TMP="$(mktemp -d)"
TEST_TMP="$(cd "$TEST_TMP" && pwd -P)"
trap 'rm -rf "$TEST_TMP"' EXIT

mkdir -p "$TEST_TMP/bin" "$TEST_TMP/home/.hsmii"

cat >"$TEST_TMP/bin/omp" <<'EOF'
#!/bin/bash
touch "${COMPANY_OS_TEST_PROVIDER_MARKER:?}"
EOF
chmod +x "$TEST_TMP/bin/omp"

company_id='00000000-0000-4000-8000-000000000001'
run_id='00000000-0000-4000-8000-000000000002'
model='openrouter/stealth/ox-alpha'

ambient=(
  "PATH=$TEST_TMP/bin:$(dirname "$REAL_NODE"):/usr/bin:/bin"
  "COMPANY_OS_BROKER_VALIDATE_ONLY=1"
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

signed_file="$TEST_TMP/signed-grant"
env -i "${ambient[@]}" \
  "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$TEST_TMP" \
  "COMPANY_OS_BROKER_TEST_SIGN_ONLY_FILE=$signed_file" \
  /bin/bash "$ROOT/scripts/company-os-provider-broker-test-signer" --provider omp --protocol acp
grant_payload="$(sed -n '1p' "$signed_file")"
grant_signature="$(sed -n '2p' "$signed_file")"
# Change the first encoded byte deterministically; replacing the final character
# could accidentally leave the original signature unchanged.
if [[ "${grant_signature:0:1}" == A ]]; then
  tampered_signature="B${grant_signature:1}"
else
  tampered_signature="A${grant_signature:1}"
fi

if env -i "${ambient[@]}" /bin/bash "$BROKER" --provider omp --protocol acp \
  >"$TEST_TMP/missing.out" 2>"$TEST_TMP/missing.err"; then
  echo 'expected ambient metadata without a signed run grant to fail closed' >&2
  exit 1
fi
grep -q 'signed run capability grant is required' "$TEST_TMP/missing.err"
[[ ! -e "$TEST_TMP/provider-launched" ]]

if env -i "${ambient[@]}" \
  "COMPANY_OS_BROKER_RUN_GRANT=$grant_payload" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$tampered_signature" \
  /bin/bash "$BROKER" --provider omp --protocol acp \
  >"$TEST_TMP/tampered.out" 2>"$TEST_TMP/tampered.err"; then
  echo 'expected a tampered run grant to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant signature is invalid or its claims are unusable' "$TEST_TMP/tampered.err"
[[ ! -e "$TEST_TMP/provider-launched" ]]

if env -i "${ambient[@]}" \
  'COMPANY_OS_BROKER_PROVIDER=codex' \
  "COMPANY_OS_BROKER_RUN_GRANT=$grant_payload" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$grant_signature" \
  /bin/bash "$BROKER" --provider codex --protocol acp \
  >"$TEST_TMP/mismatch.out" 2>"$TEST_TMP/mismatch.err"; then
  echo 'expected grant/environment contradiction to fail closed' >&2
  exit 1
fi
grep -q 'run capability grant provider contradicts the selected provider' "$TEST_TMP/mismatch.err"
[[ ! -e "$TEST_TMP/provider-launched" ]]

env -i "${ambient[@]}" \
  "COMPANY_OS_BROKER_RUN_GRANT=$grant_payload" \
  "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE=$grant_signature" \
  /bin/bash "$BROKER" --provider omp --protocol acp
[[ ! -e "$TEST_TMP/provider-launched" ]]

echo 'company-os run capability grant validation tests passed (no provider dispatched)'
