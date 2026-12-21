#!/usr/bin/env bash
# Company OS market-readiness gate. Emits one report artifact with per-gate logs.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
REPORT_DIR="${HSM_MARKET_READINESS_REPORT_DIR:-$ROOT/runs/market-readiness/$STAMP}"
REPORT="$REPORT_DIR/report.md"
SUMMARY="$REPORT_DIR/summary.jsonl"
CONSOLE_URL="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:3050}"
API_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3847}"
EXIT_CODE=0

# The ledger-integrity gates read the operational database directly. Take the
# lane URL the stack exported when there is one; otherwise audit the same local
# bootstrap endpoint company-os-up.sh provisions, so a run from a fresh shell
# measures the ledger instead of reporting an unset variable as a gate failure.
export HSM_COMPANY_OS_DATABASE_URL="${HSM_COMPANY_OS_DATABASE_URL:-${DATABASE_URL:-postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os}}"
DATABASE_URL_REDACTED="$(printf '%s' "$HSM_COMPANY_OS_DATABASE_URL" | sed -E 's#://[^/@]*@#://***@#')"

# A default macOS shell does not put Homebrew Postgres on PATH even while the
# server is running; the psql-backed gates would fail on the client, not the data.
if ! command -v psql >/dev/null 2>&1; then
  for psql_dir in /opt/homebrew/opt/postgresql@17/bin /opt/homebrew/opt/postgresql@16/bin \
      /usr/local/opt/postgresql@17/bin /usr/local/opt/postgresql@16/bin \
      /usr/lib/postgresql/17/bin /usr/lib/postgresql/16/bin; do
    if [[ -x "$psql_dir/psql" ]]; then
      export PATH="$psql_dir:$PATH"
      break
    fi
  done
fi
PSQL_BIN="$(command -v psql 2>/dev/null || printf 'missing')"

mkdir -p "$REPORT_DIR"
: > "$SUMMARY"

cat > "$REPORT" <<EOF
# Company OS Market Readiness Report

- Generated: $STAMP
- Workspace: $ROOT
- Console: $CONSOLE_URL
- API: $API_URL
- Database: $DATABASE_URL_REDACTED
- psql: $PSQL_BIN

| Gate | Status | Log |
|---|---:|---|
EOF

slugify() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-+//; s/-+$//'
}

json_escape() {
  printf '%s' "$1" | python3 -c 'import json,sys; print(json.dumps(sys.stdin.read())[1:-1])'
}

run_step() {
  local name="$1"
  shift
  local slug
  local log
  local status
  slug="$(slugify "$name")"
  log="$REPORT_DIR/$slug.log"

  printf '==> %s\n' "$name"
  set +e
  "$@" > "$log" 2>&1
  status=$?
  set -e

  if [[ "$status" -eq 0 ]]; then
    printf '| %s | PASS | `%s` |\n' "$name" "${log#$ROOT/}" >> "$REPORT"
    printf '{"gate":"%s","status":"pass","log":"%s"}\n' "$(json_escape "$slug")" "$(json_escape "$log")" >> "$SUMMARY"
  else
    printf '| %s | FAIL | `%s` |\n' "$name" "${log#$ROOT/}" >> "$REPORT"
    printf '{"gate":"%s","status":"fail","log":"%s"}\n' "$(json_escape "$slug")" "$(json_escape "$log")" >> "$SUMMARY"
    EXIT_CODE=1
  fi
}

run_eval_release_matrix() {
  local candidate="${HSM_EVAL_RELEASE_CANDIDATE:-}"
  local baseline="${HSM_EVAL_RELEASE_BASELINE:-}"
  if [[ -z "$candidate" || -z "$baseline" ]]; then
    printf '%s\n' \
      "error: release evidence is required; set HSM_EVAL_RELEASE_CANDIDATE and HSM_EVAL_RELEASE_BASELINE to hsm.eval_release_matrix.v1 artifacts" >&2
    return 1
  fi
  . "$ROOT/scripts/meta-harness/ensure_venv.sh"
  local python
  python="$(meta_harness_python "$ROOT")"
  "$python" "$ROOT/scripts/meta-harness/eval_release_gate.py" \
    --candidate "$candidate" \
    --baseline "$baseline" \
    --json
}

run_paired_voice_release_matrix() {
  local candidate="${HSM_PAIRED_RUNTIME_RELEASE_CANDIDATE:-}"
  local baseline="${HSM_PAIRED_RUNTIME_RELEASE_BASELINE:-}"
  if [[ -z "$candidate" || -z "$baseline" ]]; then
    printf '%s\n' \
      "error: paired voice runtime evidence is required; set HSM_PAIRED_RUNTIME_RELEASE_CANDIDATE and HSM_PAIRED_RUNTIME_RELEASE_BASELINE to hsm.paired_runtime_release_bundle.v1 artifacts" >&2
    return 1
  fi
  . "$ROOT/scripts/meta-harness/ensure_venv.sh"
  local python
  python="$(meta_harness_python "$ROOT")"
  "$python" "$ROOT/scripts/meta-harness/paired_runtime_release_gate.py" \
    --candidate "$candidate" \
    --baseline "$baseline" \
    --json
}

# The Gestion Velora board-minutes lighthouse is the reference pack's
# independent evidence. The scorecard tool never infers a missing measurement,
# so this gate can only pass on operator-collected result records; pointing it
# at nothing is a failure, not a skip.
run_velora_lighthouse() {
  local results="${HSM_VELORA_LIGHTHOUSE_RESULTS:-}"
  if [[ -z "$results" || ! -d "$results" ]]; then
    printf '%s\n' \
      "error: lighthouse evidence is required; set HSM_VELORA_LIGHTHOUSE_RESULTS to the private gestion-velora-lighthouse result records directory" >&2
    return 1
  fi
  node "$ROOT/scripts/gestion-velora-lighthouse.mjs" \
    --require-ready \
    --results "$results" \
    --out "$REPORT_DIR/velora-lighthouse-scorecard.md"
}

run_step "Release manifest" \
  env \
    HSM_RELEASE_READINESS_REPORT_ID="$STAMP" \
    node "$ROOT/scripts/company-os-release-digest.mjs" \
    --write "$REPORT_DIR/release-manifest.json"

# Product maturity is broader than process health. This gate consumes
# independently produced, digest-verified evidence for the nine published
# Company OS maturity claims and binds it to this release tree. Missing, stale,
# mismatched, incomplete, or tampered evidence is a release failure.
run_step "Nine-gap maturity evidence" \
  node "$ROOT/scripts/company-os-maturity-report.mjs" \
    --release-manifest "$REPORT_DIR/release-manifest.json" \
    --write "$REPORT_DIR/maturity-report.json" \
    --strict

run_step "Canonical release spine contract" \
  node --test "$ROOT/scripts/company-os-release-spine-contract.test.mjs"

run_step "Run ledger drift" \
  "$ROOT/scripts/company-os-run-ledger-drift.sh"

run_step "Terminal settlement integrity report" \
  "$ROOT/scripts/company-os-terminal-settlement-integrity.sh" --report

run_step "Canonical write ownership contract" \
  node --test "$ROOT/scripts/company-os-write-ownership-contract.test.mjs"

run_step "Command registry" \
  "$ROOT/scripts/company-os" registry validate

run_step "Company OS status" \
  "$ROOT/scripts/company-os" --status

# Use the console's pinned TypeScript; a bare `npx tsc` from the repo root
# offers to install the unrelated npm package named `tsc` and waits forever.
run_step "Console TypeScript" \
  npm --prefix "$ROOT/web/company-console" run typecheck

run_step "Console tests" \
  npm --prefix "$ROOT/web/company-console" test

run_step "Rust library check" \
  "$ROOT/scripts/cargo-reliable.sh" check --lib

run_step "Agent red squigglies" \
  "$ROOT/scripts/agent-red-squigglies.sh"

run_step "Console lint" \
  npm --prefix "$ROOT/web/company-console" run lint

run_step "Console production build" \
  bash "$ROOT/scripts/build-queue.sh" run -- \
    npm --prefix "$ROOT/web/company-console" run build

run_step "Dependency boundaries" \
  node "$ROOT/scripts/dependency-boundaries.mjs"

# The release claim needs zero unexplained mutation-auth findings: every
# mutation route either carries central or handler-owned admission, or an
# explicit reviewed classification. CI runs the same check; the release gate
# must not be greener than CI.
run_step "Mutation-auth inventory" \
  node "$ROOT/scripts/company-os-mutation-auth-inventory.mjs" --summary --check

# The tenant-crossing and recovery proof suite seeds throwaway companies, so its
# evidence comes only from the isolated five-role release lane. The gate refuses
# a lane that resolves to any database this run already names, including the one
# the ledger gates above audit. Unset release-lane inputs are a failure, not a skip.
run_step "Sacred loops" \
  bash "$ROOT/scripts/company-os-sacred-loops-release-gate.sh"

run_step "Fixed-budget eval release matrix" \
  run_eval_release_matrix

run_step "Paired voice runtime release matrix" \
  run_paired_voice_release_matrix

run_step "Velora lighthouse evidence" \
  run_velora_lighthouse

run_step "AgentChat endpoint gate" \
  env \
    HSM_CONSOLE_URL="$API_URL" \
    HSM_COMPANY_CONSOLE_URL="$CONSOLE_URL" \
    HSM_E2E_REPORT_PATH="$REPORT_DIR/agent-chat-endpoint-check.json" \
    HSM_E2E_STREAM_TIMEOUT_SECS="${HSM_E2E_STREAM_TIMEOUT_SECS:-180}" \
    HSM_E2E_REPLY_TIMEOUT_SECS="${HSM_E2E_REPLY_TIMEOUT_SECS:-120}" \
    "$ROOT/scripts/agent-chat-endpoint-check.sh"

run_step "Workspace browser smoke" \
  "$ROOT/scripts/company-os-browser-smoke.mjs" \
    --base "$CONSOLE_URL" \
    --report "$REPORT_DIR/browser-smoke.json" \
    --width "${HSM_BROWSER_SMOKE_WIDTH:-390}" \
    --height "${HSM_BROWSER_SMOKE_HEIGHT:-900}"

if [[ "$EXIT_CODE" -eq 0 ]]; then
  printf '\nPASS: %s\n' "$REPORT"
else
  printf '\nFAIL: %s\n' "$REPORT"
fi

exit "$EXIT_CODE"
