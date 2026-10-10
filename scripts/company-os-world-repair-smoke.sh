#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PG_BIN="${HSM_TEST_PG_BIN:-/opt/homebrew/opt/postgresql@16/bin}"
for binary in initdb pg_ctl pg_isready; do
  [[ -x "$PG_BIN/$binary" ]] || { echo "Missing PostgreSQL binary: $PG_BIN/$binary" >&2; exit 2; }
done
WORK="$(mktemp -d /private/tmp/hsm-world-repair-pg.XXXXXX)"
DATA="$WORK/data"
SOCKETS="$WORK/sockets"
PORT="${HSM_WORLD_REPAIR_TEST_PG_PORT:-$((55000 + RANDOM % 5000))}"
mkdir -p "$SOCKETS"
cleanup() {
  "$PG_BIN/pg_ctl" -D "$DATA" -m immediate stop >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM
"$PG_BIN/initdb" -D "$DATA" --no-locale --encoding=UTF8 --auth=trust >/dev/null
"$PG_BIN/pg_ctl" -D "$DATA" -o "-p $PORT -k $SOCKETS -c listen_addresses=127.0.0.1" -w start >/dev/null
"$PG_BIN/pg_isready" -h 127.0.0.1 -p "$PORT" -d postgres >/dev/null
export DATABASE_URL="postgres://127.0.0.1:$PORT/postgres"
export HSM_COMPANY_OS_DATABASE_URL="$DATABASE_URL"
cd "$ROOT"
# Disposable real Beads ledger tests precede the public HTTP/PostgreSQL checks.
node --test scripts/world-repair-bead.test.mjs scripts/company-os-world-repair-worker.test.mjs
# Select only this integration target; cargo test otherwise links every binary.
export CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
# The emitted binary runs outside Cargo, so retain the helper's test stack floor.
export RUST_MIN_STACK="${RUST_MIN_STACK:-8388608}"
export RUSTC_WRAPPER="$ROOT/scripts/rustc-low-memory-test-link.sh"
export CARGO_BUILD_RUSTC_WRAPPER="$RUSTC_WRAPPER"
BUILD_REPORT="$WORK/build.jsonl"
if bash scripts/cargo-reliable.sh rustc --locked --offline --profile test --message-format=json --no-default-features --features living-world,beads-bridge,flywheel,external-adapters,execution-lanes --test world_grants_http >"$BUILD_REPORT"; then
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
TEST_COUNT="$("$TEST_BINARY" world_repair --list | rg -c ': test$')"
[[ "$TEST_COUNT" -ge 5 ]] || { echo "Expected at least five public repair tests, found $TEST_COUNT" >&2; exit 3; }
# Prove the new public stale-pending sequence fails with the exact prior guard.
RED_LOG="$WORK/reconciliation-red.log"
if HSM_WORLD_REPAIR_FAULT_LEGACY_TERMINAL_GUARD=1 "$TEST_BINARY" world_repairs::world_repair_stale_pending_verifier_is_cancelled_by_exact_reconciliation --exact --nocapture --test-threads=1 >"$RED_LOG" 2>&1; then
  cat "$RED_LOG"
  echo "Legacy terminal guard fault unexpectedly passed" >&2
  exit 4
fi
cat "$RED_LOG"
rg -q 'LEGACY_TERMINAL_GUARD:.*terminal run context is trigger-owned' "$RED_LOG" || { echo "Red probe failed before reaching the legacy terminal guard" >&2; exit 5; }
rg -q 'reconcile exact reopen:' "$RED_LOG" || { echo "Red probe did not fail on public reconciliation" >&2; exit 6; }
FENCE_RED_LOG="$WORK/admission-fence-red.log"
if HSM_WORLD_REPAIR_FAULT_LEGACY_ADMISSION_FENCE=1 "$TEST_BINARY" world_repairs::world_repair_admitted_builder_human_acceptance_and_canonical_verifier --exact --nocapture --test-threads=1 >"$FENCE_RED_LOG" 2>&1; then
  cat "$FENCE_RED_LOG"
  echo "Legacy admission fence unexpectedly passed" >&2
  exit 7
fi
cat "$FENCE_RED_LOG"
rg -q 'LEGACY_ADMISSION_FENCE: exact pre-fence function installed' "$FENCE_RED_LOG" || { echo "Fence red probe failed before fault installation" >&2; exit 8; }
rg -q 'committed pause must refuse canonical admission after waiting' "$FENCE_RED_LOG" || { echo "Fence red probe did not fail on the concurrent admission regression" >&2; exit 9; }
"$TEST_BINARY" world_repair --nocapture --test-threads=1

# Reuse this exact emitted binary and disposable database for the existing HTTP baseline.
"$TEST_BINARY" --nocapture --test-threads=1 --skip world_repair
