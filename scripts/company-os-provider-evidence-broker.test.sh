#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
BROKER="$ROOT/scripts/company-os-provider-broker-test-signer"
TEST_TMP="$(mktemp -d)"
trap 'rm -rf "$TEST_TMP"' EXIT
mkdir -p "$TEST_TMP/bin" "$TEST_TMP/home/.hsmii" "$TEST_TMP/workspace"
REAL_NODE="$(command -v node 2>/dev/null || true)"
[[ -n "$REAL_NODE" ]] || { echo 'Node.js is required' >&2; exit 1; }
ln -s "$REAL_NODE" "$TEST_TMP/bin/node"

cat >"$TEST_TMP/bin/omp" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == "--version" ]]; then
  printf 'omp 1.0.0\n'
  exit 0
fi
touch "${COMPANY_OS_TEST_PROVIDER_LAUNCHED:?}"
SH
chmod 755 "$TEST_TMP/bin/omp"

cat >"$TEST_TMP/bin/company-os-provider-evidence-recorder" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
IFS= read -r report
printf '%s\n' "$report" >"${COMPANY_OS_TEST_EVIDENCE_REPORT:?}"
printf '%s\n' "$@" >"${COMPANY_OS_TEST_EVIDENCE_ARGS:?}"
SH
chmod 755 "$TEST_TMP/bin/company-os-provider-evidence-recorder"

company_id='00000000-0000-4000-8000-000000000011'
run_id='00000000-0000-4000-8000-000000000012'
model='openrouter/stealth/ox-alpha'
env -i \
  "PATH=$TEST_TMP/bin:/usr/bin:/bin" \
  "HOME=$TEST_TMP/home" \
  "COMPANY_OS_TEST_EXPECTED_WORKSPACE=$TEST_TMP/workspace" \
  "COMPANY_OS_TEST_PROVIDER_LAUNCHED=$TEST_TMP/provider-launched" \
  "COMPANY_OS_TEST_EVIDENCE_REPORT=$TEST_TMP/evidence.json" \
  "COMPANY_OS_TEST_EVIDENCE_ARGS=$TEST_TMP/evidence.args" \
  'COMPANY_OS_TEST_EXTRA_SCOPES=company_os:provider_evidence' \
  "COMPANY_OS_BROKER_PROVIDER_EVIDENCE_RECORDER=$TEST_TMP/bin/company-os-provider-evidence-recorder" \
  "COMPANY_OS_BROKER_OMP_EXECUTABLE=$TEST_TMP/bin/omp" \
  'OPENROUTER_API_KEY=test-only-provider-key' \
  'COMPANY_OS_BROKER_PROVIDER=omp' \
  "COMPANY_OS_BROKER_COMPANY_ID=$company_id" \
  'COMPANY_OS_BROKER_PRINCIPAL=test-owner' \
  'COMPANY_OS_BROKER_SCOPES=company_os:tasks' \
  "COMPANY_OS_BROKER_RUN_ID=$run_id" \
  "COMPANY_OS_BROKER_MODEL=$model" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA=hsm.company_os.host_model_binding.v1' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER=omp' \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=$model" \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE=zeron_selected' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY=zeron' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE=provider-evidence-test' \
  'COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY=deny' \
  "COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL=$model" \
  "$BROKER" --provider omp --protocol acp

[[ -e "$TEST_TMP/provider-launched" ]]
/usr/bin/python3 - "$TEST_TMP/evidence.json" "$TEST_TMP/evidence.args" \
  "$company_id" "$run_id" "$model" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
args = open(sys.argv[2], encoding="utf-8").read().splitlines()
company_id, run_id, model = sys.argv[3:]
assert report == {
    "schema": "hsm.company_os.provider_readiness.v1",
    "harness": "omp",
    "model": model,
    "status": "ready",
    "message": "OpenRouter is ready through Company OS",
    "retryAt": None,
}
assert args == [
    "--company-id", company_id,
    "--run-id", run_id,
    "--provider", "omp",
    "--model", model,
]
PY

echo 'company-os provider grant-bound evidence broker test: PASS'
