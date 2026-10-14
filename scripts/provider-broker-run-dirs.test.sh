#!/usr/bin/env bash
set -euo pipefail

# A broker killed with SIGKILL leaves its run directories (some hold copied
# provider logins) behind. Check that a later broker removes exactly the
# directories whose owner is gone, using the broker's own functions.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
TEST_TMP="$(mktemp -d)"
TEST_TMP="$(cd "$TEST_TMP" && pwd -P)"
live_pid=""
trap '[[ -n "$live_pid" ]] && kill "$live_pid" 2>/dev/null; rm -rf "$TEST_TMP"' EXIT

eval "$(sed -n -e '/^sweep_orphaned_run_dirs() {/,/^}/p' -e '/^new_run_dir() {/,/^}/p' \
  "$ROOT/scripts/provider-broker-implementation")"
declare -F sweep_orphaned_run_dirs >/dev/null && declare -F new_run_dir >/dev/null \
  || { echo "FAIL: broker run-dir functions not found" >&2; exit 1; }

fail() { echo "FAIL: $*" >&2; exit 1; }

# A pid that has certainly exited.
( exit 0 ) & dead_pid=$!; wait "$dead_pid"
sleep 60 & live_pid=$!

mkdir "$TEST_TMP/company-os-omp-codex.dead" "$TEST_TMP/company-os-native-guard.live" \
  "$TEST_TMP/company-os-pi-mcp.legacyold" "$TEST_TMP/company-os-omp-mcp.legacyfresh" \
  "$TEST_TMP/unrelated.dir"
printf '%s\n' "$dead_pid" >"$TEST_TMP/company-os-omp-codex.dead/.owner-pid"
printf '%s\n' '{"refresh_token":"copied"}' >"$TEST_TMP/company-os-omp-codex.dead/auth.json"
printf '%s\n' "$live_pid" >"$TEST_TMP/company-os-native-guard.live/.owner-pid"
touch -t 202001010000 "$TEST_TMP/company-os-pi-mcp.legacyold"

sweep_orphaned_run_dirs "$TEST_TMP"

[[ ! -e "$TEST_TMP/company-os-omp-codex.dead" ]] || fail "dead owner's directory survived"
[[ ! -e "$TEST_TMP/company-os-pi-mcp.legacyold" ]] || fail "abandoned unmarked directory survived"
[[ -d "$TEST_TMP/company-os-native-guard.live" ]] || fail "live owner's directory was removed"
[[ -d "$TEST_TMP/company-os-omp-mcp.legacyfresh" ]] || fail "fresh unmarked directory was removed"
[[ -d "$TEST_TMP/unrelated.dir" ]] || fail "unrelated directory was removed"

dir="$(new_run_dir "$TEST_TMP" company-os-omp-codex)"
[[ -d "$dir" && "$dir" == "$TEST_TMP"/company-os-omp-codex.* ]] || fail "new_run_dir did not create a run directory"
[[ "$(cat "$dir/.owner-pid")" == "$$" ]] || fail "run directory does not record the broker pid"

echo "provider-broker run-dir sweep: PASS"
