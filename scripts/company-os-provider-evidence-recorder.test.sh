#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
RECORDER="$ROOT/scripts/company-os-provider-evidence-recorder"
TEST_TMP="$(mktemp -d)"
server_pid=""
cleanup() {
  [[ -z "$server_pid" ]] || kill "$server_pid" 2>/dev/null || true
  rm -rf "$TEST_TMP"
}
trap cleanup EXIT
mkdir -p "$TEST_TMP/auth"

company_id='00000000-0000-4000-8000-000000000021'
run_id='00000000-0000-4000-8000-000000000022'
model='openrouter/stealth/ox-alpha'
binding_file="$TEST_TMP/auth/company.env"
bearer_file="$TEST_TMP/auth/company-os-api.bearer"
printf 'HSM_COMPANY_ID=%s\nHSM_PRINCIPAL_TOKEN=%s\n' \
  "$company_id" 'hsmp_recorder_test_secret' >"$binding_file"
printf '%s\n' 'transport-recorder-test-secret' >"$bearer_file"
chmod 600 "$binding_file" "$bearer_file"

cat >"$TEST_TMP/server.mjs" <<'JS'
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";

const [portFile, captureFile] = process.argv.slice(2);
const server = createServer((request, response) => {
  let body = "";
  request.setEncoding("utf8");
  request.on("data", (chunk) => { body += chunk; });
  request.on("end", () => {
    const parsed = JSON.parse(body);
    writeFileSync(captureFile, JSON.stringify({
      method: request.method,
      url: request.url,
      authorization: request.headers.authorization,
      principalToken: request.headers["x-hsm-principal-token"],
      principalCompany: request.headers["x-hsm-principal-company-id"],
      body: parsed,
    }));
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({
      ok: true,
      executionAuthorityCreated: false,
      record: { runId: parsed.runId },
    }));
    server.close();
  });
});
server.listen(0, "127.0.0.1", () => {
  writeFileSync(portFile, String(server.address().port));
});
JS

node "$TEST_TMP/server.mjs" "$TEST_TMP/port" "$TEST_TMP/capture.json" &
server_pid="$!"
for _ in {1..100}; do
  [[ -s "$TEST_TMP/port" ]] && break
  sleep 0.05
done
[[ -s "$TEST_TMP/port" ]] || { echo 'mock evidence server did not start' >&2; exit 1; }
port="$(<"$TEST_TMP/port")"
report='{"schema":"hsm.company_os.provider_readiness.v1","harness":"omp","model":"openrouter/stealth/ox-alpha","status":"ready","message":"OpenRouter is ready through Company OS","retryAt":null}'
printf '%s\n' "$report" | env \
  "HSM_COMPANY_OS_BINDING_FILE=$binding_file" \
  "HSM_COMPANY_API_BEARER_FILE=$bearer_file" \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_TMP/success-receipts" \
  "HSM_COMPANY_API_BASE=http://127.0.0.1:$port" \
  "$RECORDER" --company-id "$company_id" --run-id "$run_id" \
  --provider omp --model "$model"
wait "$server_pid"
server_pid=""

/usr/bin/python3 - "$TEST_TMP/capture.json" "$company_id" "$run_id" "$model" <<'PY'
import datetime
import json
import sys

capture = json.load(open(sys.argv[1], encoding="utf-8"))
company_id, run_id, model = sys.argv[2:]
assert capture["method"] == "POST"
assert capture["url"] == f"/api/company/companies/{company_id}/intelligence/resilience/provider-observations"
assert capture["authorization"] == "Bearer transport-recorder-test-secret"
assert capture["principalToken"] == "hsmp_recorder_test_secret"
assert capture["principalCompany"] == company_id
assert capture["body"]["runId"] == run_id
assert capture["body"]["report"]["model"] == model
evidence_time = datetime.datetime.fromisoformat(
    capture["body"]["evidenceAsOf"].replace("Z", "+00:00")
)
assert evidence_time.tzinfo is not None
PY

if printf '%s\n' "$report" | env \
  "HSM_COMPANY_OS_BINDING_FILE=$binding_file" \
  "HSM_COMPANY_API_BEARER_FILE=$bearer_file" \
  "HSM_COMMAND_RECEIPT_DIR=$TEST_TMP/refusal-receipts" \
  'HSM_COMPANY_API_BASE=https://127.0.0.1:3847' \
  "$RECORDER" --company-id "$company_id" --run-id "$run_id" \
  --provider omp --model "$model" >/dev/null 2>&1; then
  echo 'non-loopback-HTTP evidence origin should be refused' >&2
  exit 1
fi

# One admitted run can be observed more than once. Repeating the same report
# replays its receipt without posting a second time, while readiness that
# changed after admission is a different observation and must still reach the
# ledger rather than being masked by the earlier record. The server accepts
# exactly two requests, so a lost replay or a dropped observation fails here.
cat >"$TEST_TMP/observation-server.mjs" <<'JS'
import { appendFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";

const [portFile, captureFile, expected] = process.argv.slice(2);
let seen = 0;
// A dropped observation would otherwise leave the caller blocked on a request
// that never arrives. Fail loudly instead of hanging the suite.
const deadline = setTimeout(() => {
  console.error(
    `observation server saw ${seen} of ${expected} posts before timing out`,
  );
  process.exit(1);
}, 60000);
const server = createServer((request, response) => {
  let body = "";
  request.setEncoding("utf8");
  request.on("data", (chunk) => { body += chunk; });
  request.on("end", () => {
    const parsed = JSON.parse(body);
    appendFileSync(captureFile, `${JSON.stringify(parsed)}\n`);
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({
      ok: true,
      executionAuthorityCreated: false,
      record: { runId: parsed.runId },
    }));
    seen += 1;
    if (seen >= Number(expected)) {
      clearTimeout(deadline);
      server.close();
    }
  });
});
server.listen(0, "127.0.0.1", () => {
  writeFileSync(portFile, String(server.address().port));
});
JS

: >"$TEST_TMP/observation-capture.jsonl"
node "$TEST_TMP/observation-server.mjs" \
  "$TEST_TMP/observation-port" "$TEST_TMP/observation-capture.jsonl" 2 &
server_pid="$!"
for _ in {1..100}; do
  [[ -s "$TEST_TMP/observation-port" ]] && break
  sleep 0.05
done
[[ -s "$TEST_TMP/observation-port" ]] \
  || { echo 'mock observation server did not start' >&2; exit 1; }
observation_port="$(<"$TEST_TMP/observation-port")"
exhausted_report='{"schema":"hsm.company_os.provider_readiness.v1","harness":"omp","model":"openrouter/stealth/ox-alpha","status":"quota_exhausted","message":"OpenRouter quota became exhausted after admission","retryAt":null}'

observe_readiness() {
  printf '%s\n' "$1" | env \
    "HSM_COMPANY_OS_BINDING_FILE=$binding_file" \
    "HSM_COMPANY_API_BEARER_FILE=$bearer_file" \
    "HSM_COMMAND_RECEIPT_DIR=$TEST_TMP/observation-receipts" \
    "HSM_COMPANY_API_BASE=http://127.0.0.1:$observation_port" \
    "$RECORDER" --company-id "$company_id" --run-id "$run_id" \
    --provider omp --model "$model"
}

observe_readiness "$report"
observe_readiness "$report"
observe_readiness "$exhausted_report"
wait "$server_pid"
server_pid=""

/usr/bin/python3 - \
  "$TEST_TMP/observation-capture.jsonl" "$TEST_TMP/observation-receipts" <<'PY'
import json
import pathlib
import sys

posted = [
    json.loads(line)["report"]["status"]
    for line in pathlib.Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    if line
]
assert posted == ["ready", "quota_exhausted"], posted

statuses = sorted(
    json.loads(path.read_text(encoding="utf-8"))["status"]
    for path in pathlib.Path(sys.argv[2]).glob("*.json")
)
assert statuses == ["replayed", "succeeded", "succeeded"], statuses
PY

echo 'company-os provider evidence recorder test: PASS'
