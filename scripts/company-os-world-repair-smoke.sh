#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready psql; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "Missing PostgreSQL binary: $PG_BIN/$binary" >&2; exit 2; }
done
COMMON_GIT_DIR="$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)"
EVIDENCE_BASE="${HSM_WORLD_REPAIR_EVIDENCE_DIR:-$(dirname "$COMMON_GIT_DIR")/runs/world-repair-smoke}"
mkdir -p "$EVIDENCE_BASE"
EVIDENCE="$(mktemp -d "$EVIDENCE_BASE/run.XXXXXX")"
WORK="$(mktemp -d /private/tmp/hsm-world-repair-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
PORT="${HSM_WORLD_REPAIR_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
CHILD_PID=""
PG_PID=""
mkdir -p "$SOCKETS"
printf '%s\n' "Evidence: $EVIDENCE" "Owned work directory: $WORK"
run_owned() {
  local status=0
  "$@" &
  CHILD_PID=$!
  wait "$CHILD_PID" || status=$?
  CHILD_PID=""
  return "$status"
}
cleanup() {
  local status=$? failed=0
  trap - EXIT INT TERM
  if [[ -n "$CHILD_PID" ]]; then
    kill -TERM "$CHILD_PID" 2>/dev/null || true
    for ((attempt=0; attempt<30; attempt++)); do
      kill -0 "$CHILD_PID" 2>/dev/null || break
      sleep 1
    done
    if kill -0 "$CHILD_PID" 2>/dev/null; then
      kill -KILL "$CHILD_PID" 2>/dev/null || failed=1
    fi
    wait "$CHILD_PID" 2>/dev/null || true
  fi
  if [[ -f "$DATA/postmaster.pid" && -z "$PG_PID" ]]; then
    read -r PG_PID < "$DATA/postmaster.pid"
  fi
  if [[ -n "$PG_PID" ]] || "$PG_BIN/pg_ctl" -D "$DATA" status >/dev/null 2>&1; then
    "$PG_BIN/pg_ctl" -D "$DATA" -m fast -t 30 -w stop >"$EVIDENCE/postgres-stop.log" 2>&1 || failed=1
    if "$PG_BIN/pg_ctl" -D "$DATA" status >>"$EVIDENCE/postgres-stop.log" 2>&1; then
      failed=1
    fi
    if [[ -n "$PG_PID" ]] && kill -0 "$PG_PID" 2>/dev/null; then
      failed=1
    fi
  fi
  [[ ! -f "$WORK/postgres.log" ]] || cp "$WORK/postgres.log" "$EVIDENCE/postgres.log" || failed=1
  printf 'command_status=%s\ncleanup_failed=%s\nwork=%s\n' "$status" "$failed" "$WORK" >"$EVIDENCE/exit.txt" || failed=1
  if [[ "$failed" == 0 ]]; then
    rm -rf "$WORK" || failed=1
  fi
  if [[ "$failed" != 0 ]]; then
    echo "Cleanup failed; retained owned PostgreSQL work at $WORK; evidence at $EVIDENCE" >&2
    [[ "$status" != 0 ]] || status=70
  fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
cd "$ROOT"
# Disposable real Beads ledger tests precede the public HTTP/PostgreSQL checks.
run_owned node --test scripts/world-repair-bead.test.mjs scripts/company-os-world-repair-worker.test.mjs >"$EVIDENCE/node-tests.log" 2>&1
# Select only this integration target; cargo test otherwise links every binary.
export CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
# The emitted binary runs outside Cargo, so retain the helper's test stack floor.
export RUST_MIN_STACK="${RUST_MIN_STACK:-8388608}"
export RUSTC_WRAPPER="$ROOT/scripts/rustc-low-memory-test-link.sh"
export CARGO_BUILD_RUSTC_WRAPPER="$RUSTC_WRAPPER"
BUILD_REPORT="$EVIDENCE/build.jsonl"
if run_owned bash scripts/cargo-reliable.sh rustc --locked --offline --profile test --message-format=json --no-default-features --features living-world,beads-bridge,flywheel,external-adapters,execution-lanes --test world_grants_http >"$BUILD_REPORT" 2>"$EVIDENCE/build.stderr.log"; then
  TEST_BINARY="$(node --input-type=module - "$BUILD_REPORT" <<'JS'
import { readFileSync } from "node:fs";
const artifacts = readFileSync(process.argv[2], "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
const artifact = artifacts.findLast((item) => item.reason === "compiler-artifact" && item.target.name === "world_grants_http" && item.executable);
if (!artifact) throw new Error("Compiler did not emit the required integration test binary");
process.stdout.write(artifact.executable);
JS
)"
else
  build_status=$?
  node --input-type=module - "$BUILD_REPORT" <<'JS'
import { readFileSync } from "node:fs";
for (const line of readFileSync(process.argv[2], "utf8").split("\n").filter(Boolean)) {
  const item = JSON.parse(line);
  if (item.reason === "compiler-message" && item.message.level === "error") process.stderr.write(item.message.rendered || item.message.message);
}
JS
  exit "$build_status"
fi
run_owned "$TEST_BINARY" world_repair --list >"$EVIDENCE/test-list.log" 2>&1
TEST_COUNT="$(rg -c ': test$' "$EVIDENCE/test-list.log")"
[[ "$TEST_COUNT" -ge 12 ]] || { echo "Expected at least twelve public repair tests, found $TEST_COUNT" >&2; exit 3; }
rg -q '^world_repairs::world_repair_duplicate_intake_preserves_historical_reopen_authority: test$' "$EVIDENCE/test-list.log" || { echo "Missing duplicate-intake regression" >&2; exit 3; }
REFUSAL_COUNT="$(rg -c '^world_repairs::refusals::.*: test$' "$EVIDENCE/test-list.log" || true)"
[[ "${REFUSAL_COUNT:-0}" -ge 5 ]] || { echo "Expected five refusal-receipt tests" >&2; exit 3; }
# Compile before starting the isolated cluster. A busy random/configured port
# fails startup; readiness from another process never counts as our database.
run_owned "$PG_BIN/initdb" -D "$DATA" --no-locale --encoding=UTF8 --auth=trust >"$EVIDENCE/initdb.log" 2>&1
run_owned "$PG_BIN/pg_ctl" -D "$DATA" -l "$WORK/postgres.log" -o "-p $PORT -k $SOCKETS -c listen_addresses=127.0.0.1" -w start >"$EVIDENCE/postgres-start.log" 2>&1
read -r PG_PID < "$DATA/postmaster.pid"
[[ "$PG_PID" =~ ^[0-9]+$ ]] || { echo "Invalid owned postmaster PID" >&2; exit 3; }
"$PG_BIN/pg_isready" -h "$SOCKETS" -p "$PORT" -d postgres >"$EVIDENCE/postgres-ready.log"
ACTUAL_DATA="$("$PG_BIN/psql" -XAt -h "$SOCKETS" -p "$PORT" -d postgres -c "SELECT current_setting('data_directory')")"
TCP_DATA="$("$PG_BIN/psql" -XAt -h 127.0.0.1 -p "$PORT" -d postgres -c "SELECT current_setting('data_directory')")"
[[ "$ACTUAL_DATA" == "$DATA" && "$TCP_DATA" == "$DATA" ]] || { echo "PostgreSQL data-directory ownership mismatch; refusing tests" >&2; exit 3; }
export DATABASE_URL="postgres://127.0.0.1:$PORT/postgres"
export HSM_COMPANY_OS_DATABASE_URL="$DATABASE_URL"
printf 'data_directory=%s\nport=%s\npostmaster_pid=%s\n' "$ACTUAL_DATA" "$PORT" "$PG_PID" >"$EVIDENCE/postgres-ownership.txt"
# Prove the new public stale-pending sequence fails with the exact prior guard.
RED_LOG="$EVIDENCE/reconciliation-red.log"
if HSM_WORLD_REPAIR_FAULT_LEGACY_TERMINAL_GUARD=1 run_owned "$TEST_BINARY" world_repairs::world_repair_stale_pending_verifier_is_cancelled_by_exact_reconciliation --exact --nocapture --test-threads=1 >"$RED_LOG" 2>&1; then
  cat "$RED_LOG"
  echo "Legacy terminal guard fault unexpectedly passed" >&2
  exit 4
fi
cat "$RED_LOG"
rg -q 'LEGACY_TERMINAL_GUARD:.*terminal run context is trigger-owned' "$RED_LOG" || { echo "Red probe failed before reaching the legacy terminal guard" >&2; exit 5; }
rg -q 'test result: FAILED. 0 passed; 1 failed;' "$RED_LOG" || { echo "Red probe must execute exactly one failing test" >&2; exit 6; }
rg -q 'reconcile exact reopen:' "$RED_LOG" || { echo "Red probe did not fail on public reconciliation" >&2; exit 6; }
FENCE_RED_LOG="$EVIDENCE/admission-fence-red.log"
if HSM_WORLD_REPAIR_FAULT_LEGACY_ADMISSION_FENCE=1 run_owned "$TEST_BINARY" world_repairs::world_repair_admitted_builder_human_acceptance_and_canonical_verifier --exact --nocapture --test-threads=1 >"$FENCE_RED_LOG" 2>&1; then
  cat "$FENCE_RED_LOG"
  echo "Legacy admission fence unexpectedly passed" >&2
  exit 7
fi
cat "$FENCE_RED_LOG"
rg -q 'LEGACY_ADMISSION_FENCE: exact pre-fence function installed' "$FENCE_RED_LOG" || { echo "Fence red probe failed before fault installation" >&2; exit 8; }
rg -q 'test result: FAILED. 0 passed; 1 failed;' "$FENCE_RED_LOG" || { echo "Fence red probe must execute exactly one failing test" >&2; exit 9; }
rg -q 'committed pause must refuse canonical admission after waiting' "$FENCE_RED_LOG" || { echo "Fence red probe did not fail on the concurrent admission regression" >&2; exit 9; }
# Remove only the P1 predicate correction in a disposable SQLx fixture. The
# subsequent green run creates fresh fixtures using the repaired migration.
DUPLICATE_RED_LOG="$EVIDENCE/duplicate-reopen-binding-red.log"
# Record the PostgreSQL byte boundary immediately before this named probe.
DUPLICATE_PG_LOG="$EVIDENCE/duplicate-reopen-binding-postgres.log"
DUPLICATE_PG_RECEIPT="$EVIDENCE/duplicate-reopen-binding-postgres-window.json"
/usr/bin/python3 - "$WORK/postgres.log" "$DUPLICATE_PG_RECEIPT" <<'PYPG'
import hashlib, json, pathlib, sys
raw = pathlib.Path(sys.argv[1]).read_bytes()
pathlib.Path(sys.argv[2]).write_text(json.dumps({'start_byte': len(raw), 'prefix_sha256': hashlib.sha256(raw).hexdigest()}, indent=2) + '\n')
PYPG
if HSM_WORLD_REPAIR_FAULT_LEGACY_DUPLICATE_REOPEN_BINDING=1 run_owned "$TEST_BINARY" world_repairs::world_repair_duplicate_intake_preserves_historical_reopen_authority --exact --nocapture --test-threads=1 >"$DUPLICATE_RED_LOG" 2>&1; then
  cat "$DUPLICATE_RED_LOG"
  echo "Legacy duplicate-intake reopen predicate unexpectedly passed" >&2
  exit 10
fi
/usr/bin/python3 - "$WORK/postgres.log" "$DUPLICATE_PG_LOG" "$DUPLICATE_PG_RECEIPT" <<'PYPG'
import hashlib, json, pathlib, re, sys
raw = pathlib.Path(sys.argv[1]).read_bytes()
receipt_path = pathlib.Path(sys.argv[3])
receipt = json.loads(receipt_path.read_text())
start = receipt['start_byte']
assert len(raw) >= start and hashlib.sha256(raw[:start]).hexdigest() == receipt['prefix_sha256'], 'PostgreSQL log rotated/replaced during duplicate probe'
window = raw[start:]
pathlib.Path(sys.argv[2]).write_bytes(window)
# Bind ERROR, context and exact SQL statement to one backend in this test window.
pattern = r'^([^\n]*\[(\d+)\]) ERROR:  observed reopen and non-success receipt binding required\n[^\n]*\[\2\] CONTEXT:  PL/pgSQL function company_world_repair_apply_reconciliation\(uuid,uuid\) line \d+ at RAISE\n[^\n]*\[\2\] STATEMENT:  SELECT company_world_repair_apply_reconciliation\(\$1,\$2\)\s*$'
assert len(re.findall(pattern, window.decode(), re.M)) == 1, 'Duplicate probe lacks exact scoped PostgreSQL reconciliation refusal'
receipt.update({'end_byte': len(raw), 'window_bytes': len(window), 'window_sha256': hashlib.sha256(window).hexdigest(), 'validated_exact_reconciliation_refusal': True})
receipt_path.write_text(json.dumps(receipt, indent=2) + '\n')
PYPG
cat "$DUPLICATE_RED_LOG"
rg -q 'LEGACY_DUPLICATE_REOPEN_BINDING: exact original predicate installed' "$DUPLICATE_RED_LOG" || { echo "Duplicate red probe did not verify the original predicate" >&2; exit 11; }
rg -q 'world_repairs::world_repair_duplicate_intake_preserves_historical_reopen_authority' "$DUPLICATE_RED_LOG" || { echo "Duplicate red probe did not select its named regression" >&2; exit 12; }
rg -q 'test result: FAILED. 0 passed; 1 failed;' "$DUPLICATE_RED_LOG" || { echo "Duplicate red probe must execute exactly one failing test" >&2; exit 13; }
rg -q 'reconcile exact reopen:' "$DUPLICATE_RED_LOG" || { echo "Duplicate red probe failed before public reconciliation" >&2; exit 14; }
rg -q 'reconcile exact reopen:.*Internal database error' "$DUPLICATE_RED_LOG" || { echo "Duplicate red probe lacked the sanitized public database failure" >&2; exit 15; }
run_owned "$TEST_BINARY" world_repair --nocapture --test-threads=1 >"$EVIDENCE/repair-tests.log" 2>&1

# Reuse this exact emitted binary and disposable database for the existing HTTP baseline.
run_owned "$TEST_BINARY" --nocapture --test-threads=1 --skip world_repair >"$EVIDENCE/http-baseline.log" 2>&1
