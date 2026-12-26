#!/usr/bin/env bash
set -euo pipefail
unset HSM_CARGO_ENGINE

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-cargo-reliable.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT
# Never evict real caches from a test.
export HSM_BUILD_QUEUE_MAKE_ROOM=0
# These commands use a fake Cargo; they must not occupy the real build queue.
export HSM_BUILD_QUEUE_DIR="${TMP_DIR}/build-queue"

cat >"${TMP_DIR}/cargo" <<'EOF'
#!/usr/bin/env bash
if [[ -n "${FAKE_CARGO_CALLS:-}" ]]; then
  printf 'args=%s\nCARGO_BUILD_JOBS=%s\nCARGO_INCREMENTAL=%s\nCARGO_PROFILE_TEST_DEBUG=%s\nCARGO_PROFILE_DEV_DEBUG=%s\n' \
    "$*" "${CARGO_BUILD_JOBS-<unset>}" "${CARGO_INCREMENTAL-<unset>}" \
    "${CARGO_PROFILE_TEST_DEBUG-<unset>}" "${CARGO_PROFILE_DEV_DEBUG-<unset>}" >> "$FAKE_CARGO_CALLS"
fi
[[ "${1:-}" != ra-jit ]] || shift
if [[ "${1:-}" == "test" ]]; then
  [[ -z "${FAKE_CARGO_SLEEP:-}" ]] || sleep "${FAKE_CARGO_SLEEP}"
  printf '%b' "${FAKE_LIBTEST_STDOUT:-}"
  exit "${FAKE_CARGO_STATUS:-0}"
fi
printf 'RUSTC_WRAPPER=%s\n' "${RUSTC_WRAPPER-<unset>}"
printf 'CARGO_BUILD_RUSTC_WRAPPER=%s\n' "${CARGO_BUILD_RUSTC_WRAPPER-<unset>}"
EOF
chmod +x "${TMP_DIR}/cargo"

run_wrapper() {
  PATH="${TMP_DIR}:${PATH}" \
    RUSTC_WRAPPER="/opt/homebrew/bin/sccache" \
    CARGO_BUILD_RUSTC_WRAPPER="/opt/homebrew/bin/sccache" \
    "$@" bash "${ROOT}/scripts/cargo-reliable.sh" --version
}

sandbox_output="$(run_wrapper env CODEX_SANDBOX=seatbelt)"
[[ "${sandbox_output}" == $'RUSTC_WRAPPER=\nCARGO_BUILD_RUSTC_WRAPPER=' ]] || {
  printf 'sandboxed wrapper must bypass sccache; got:\n%s\n' "${sandbox_output}" >&2
  exit 1
}

terminal_output="$(run_wrapper env -u CODEX_SANDBOX)"
[[ "${terminal_output}" == $'RUSTC_WRAPPER=/opt/homebrew/bin/sccache\nCARGO_BUILD_RUSTC_WRAPPER=/opt/homebrew/bin/sccache' ]] || {
  printf 'ordinary wrapper must preserve sccache; got:\n%s\n' "${terminal_output}" >&2
  exit 1
}

printf 'cargo-reliable sandbox contract passed\n'

run_test() {
  local status=0
  env PATH="${TMP_DIR}:${PATH}" HSM_CARGO_TARGET_DIR="${TMP_DIR}/target" "$@" \
    bash "${ROOT}/scripts/cargo-reliable.sh" test --lib some_filter \
    >"${TMP_DIR}/out" 2>&1 || status=$?
  printf '%s' "${status}"
}

expect_status() {
  local want="$1" label="$2"
  shift 2
  local got
  got="$(run_test "$@")"
  [[ "${got}" == "${want}" ]] || {
    printf '%s: expected exit %s, got %s; output:\n' "${label}" "${want}" "${got}" >&2
    cat "${TMP_DIR}/out" >&2
    exit 1
  }
}

empty=$'running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 812 filtered out; finished in 0.00s\n'
ran=$'running 2 tests\ntest a ... ok\ntest b ... ok\n\ntest result: \e[32mok\e[0m. 2 passed; 0 failed; 0 ignored; 0 measured; 810 filtered out; finished in 0.01s\n'
ignored_only=$'running 1 test\ntest a ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 811 filtered out; finished in 0.00s\n'

# Two short invocations should finish within one five-second watchdog tick,
# even when the compiler fails. A short sleep ensures the poll has started.
SECONDS=0
expect_status 0 'quick success' FAKE_CARGO_SLEEP=0.2 FAKE_LIBTEST_STDOUT="${ran}"
expect_status 101 'quick failure' FAKE_CARGO_SLEEP=0.2 FAKE_CARGO_STATUS=101
(( SECONDS < 5 )) || { echo 'build slot held until watchdog timeout' >&2; exit 1; }

expect_status 66 'empty selection must fail' FAKE_LIBTEST_STDOUT="${empty}"
expect_status 66 'ignored-only selection executed nothing' FAKE_LIBTEST_STDOUT="${ignored_only}"
expect_status 0 'colored summary with executed tests passes' FAKE_LIBTEST_STDOUT="${empty}${ran}"
expect_status 0 'no libtest summary (custom harness, --no-run) passes' FAKE_LIBTEST_STDOUT=$'Finished test profile\n'
expect_status 0 'explicit opt-out allows an empty selection' FAKE_LIBTEST_STDOUT="${empty}" HSM_CARGO_ALLOW_ZERO_TESTS=1
expect_status 101 'cargo failure status is preserved' FAKE_LIBTEST_STDOUT="${empty}" FAKE_CARGO_STATUS=101
grep -q 'executed 0 tests' "${TMP_DIR}/out" && {
  printf 'a failing cargo run must not be reported as an empty selection\n' >&2
  exit 1
}

printf 'cargo-reliable zero-test guard passed\n'

# The checkout and target can both sit on an external volume while macOS swap
# fills the system container, so the watchdog must also measure / itself.
mkdir -p "${TMP_DIR}/df-stub"
cat >"${TMP_DIR}/df-stub/df" <<'EOF'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n'
for path in "$@"; do
  [[ "${path}" == -* ]] && continue
  if [[ "${path}" == / ]]; then
    printf '/dev/system 100000000 99999000 %s 99%% /\n' "${FAKE_DF_ROOT_KIB}"
  else
    printf '/dev/external 900000000 1000 899999000 1%% /Volumes/External\n'
  fi
done
EOF
chmod +x "${TMP_DIR}/df-stub/df"

stub_df_path="${TMP_DIR}/df-stub:${TMP_DIR}:${PATH}"
expect_status 75 'a nearly full / stops cargo even when target and checkout are elsewhere' \
  PATH="${stub_df_path}" FAKE_DF_ROOT_KIB=1000 FAKE_CARGO_SLEEP=3
grep -q '1000 KiB free is below' "${TMP_DIR}/out" || {
  printf 'watchdog must report the free space measured on /; output:\n' >&2
  cat "${TMP_DIR}/out" >&2
  exit 1
}
expect_status 0 'room on / and elsewhere lets cargo finish' \
  PATH="${stub_df_path}" FAKE_DF_ROOT_KIB=800000000

printf 'cargo-reliable system-volume watchdog passed\n'

cat >"${TMP_DIR}/df" <<'EOF'
#!/usr/bin/env bash
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n'
printf 'fixture 9999999 1 %s 1%% /fixture\n' "${FAKE_DF_FREE_KIB:-2000000}"
EOF
chmod +x "${TMP_DIR}/df"

compile_wrapper() {
  PATH="${TMP_DIR}:${PATH}" \
    HSM_CARGO_TARGET_DIR="${TMP_DIR}/target" \
    FAKE_CARGO_CALLS="${TMP_DIR}/cargo-calls" \
    env -u CARGO_BUILD_JOBS -u CARGO_INCREMENTAL -u CARGO_PROFILE_TEST_DEBUG \
      -u CARGO_PROFILE_DEV_DEBUG -u HSM_CARGO_MIN_FREE_KIB -u HSM_CARGO_TEST_JOBS \
      "$@" bash "${ROOT}/scripts/cargo-reliable.sh" "$compile_command"
}

# The original watchdog started Cargo first. Every compilation entry must now
# refuse a low initial reading without touching the executable at all.
for compile_command in test check build run; do
  rm -f "${TMP_DIR}/cargo-calls"
  status=0
  compile_wrapper env FAKE_DF_FREE_KIB=1572863 >"${TMP_DIR}/output" 2>&1 || status=$?
  [[ "$status" == 75 ]] || { cat "${TMP_DIR}/output" >&2; echo "expected early refusal for $compile_command" >&2; exit 1; }
  [[ ! -e "${TMP_DIR}/cargo-calls" ]] || { echo "Cargo spawned below initial floor for $compile_command" >&2; exit 1; }
  grep -q "below 1572864 KiB" "${TMP_DIR}/output"
done

# At the unchanged default boundary a normal build succeeds and does not pick
# up the low-memory test-only build settings.
compile_command=build
compile_wrapper env FAKE_DF_FREE_KIB=1572864 >"${TMP_DIR}/output" 2>&1
for setting in CARGO_BUILD_JOBS CARGO_INCREMENTAL CARGO_PROFILE_TEST_DEBUG CARGO_PROFILE_DEV_DEBUG; do
  grep -q "^${setting}=<unset>$" "${TMP_DIR}/cargo-calls"
done

# Test compilation retains its original one-job/no-debuginfo behavior.
rm -f "${TMP_DIR}/cargo-calls"
compile_command=test
compile_wrapper env FAKE_DF_FREE_KIB=2000000 >"${TMP_DIR}/output" 2>&1
for setting in CARGO_INCREMENTAL CARGO_PROFILE_TEST_DEBUG CARGO_PROFILE_DEV_DEBUG; do
  grep -q "^${setting}=0$" "${TMP_DIR}/cargo-calls"
done
grep -q '^CARGO_BUILD_JOBS=1$' "${TMP_DIR}/cargo-calls"

# --version stays independent of compilation policy, even with invalid disk
# configuration. It must preserve normal wrapper selection exactly as before.
version_output="$(FAKE_DF_FREE_KIB=invalid HSM_CARGO_MIN_FREE_KIB=invalid run_wrapper env -u CODEX_SANDBOX)"
[[ "$version_output" == "$terminal_output" ]] || { echo "--version unexpectedly used compilation policy" >&2; exit 1; }
printf 'cargo-reliable sandbox and compilation disk contracts passed\n'

# The dev loop must actually route through the explicit JIT command, enable
# test splicing, and preserve the same disk/empty-selection/failure boundaries.
dev_wrapper() {
  env PATH="${TMP_DIR}:${PATH}" HSM_CARGO_TARGET_DIR="${TMP_DIR}/target" \
    HSM_CARGO_ENGINE=ra-jit FAKE_CARGO_CALLS="${TMP_DIR}/cargo-calls" "$@" \
    bash "${ROOT}/scripts/cargo-reliable.sh" test -p hsm-core --lib some_filter
}
rm -f "${TMP_DIR}/cargo-calls"
dev_wrapper env FAKE_LIBTEST_STDOUT="$ran" >"${TMP_DIR}/out" 2>&1
grep -q '^args=ra-jit test -p hsm-core --lib some_filter$' "${TMP_DIR}/cargo-calls"
grep -q '^CARGO_INCREMENTAL=1$' "${TMP_DIR}/cargo-calls"
grep -q '^CARGO_BUILD_JOBS=1$' "${TMP_DIR}/cargo-calls"
for setting in CARGO_PROFILE_TEST_DEBUG CARGO_PROFILE_DEV_DEBUG; do
  grep -q "^${setting}=0$" "${TMP_DIR}/cargo-calls"
done
for fixture in empty failure disk; do
  status=0
  case "$fixture" in
    empty) dev_wrapper env FAKE_LIBTEST_STDOUT="$empty" >"${TMP_DIR}/out" 2>&1 || status=$?; want=66 ;;
    failure) dev_wrapper env FAKE_LIBTEST_STDOUT="$ran" FAKE_CARGO_STATUS=101 >"${TMP_DIR}/out" 2>&1 || status=$?; want=101 ;;
    disk)
      rm -f "${TMP_DIR}/cargo-calls"
      dev_wrapper env FAKE_DF_FREE_KIB=1000 >"${TMP_DIR}/out" 2>&1 || status=$?
      want=75
      [[ ! -e "${TMP_DIR}/cargo-calls" ]] || { echo 'JIT spawned below disk floor' >&2; exit 1; } ;;
  esac
  [[ "$status" == "$want" ]] || { cat "${TMP_DIR}/out" >&2; echo "dev $fixture: wanted $want, got $status" >&2; exit 1; }
done
for selection in missing root workspace multiple; do
  case "$selection" in
    missing) selection_args=() ;;
    root) selection_args=(-p hyper-stigmergy) ;;
    workspace) selection_args=(-p hsm-core --workspace) ;;
    multiple) selection_args=(-p hyper-stigmergy -p hsm-core) ;;
  esac
  status=0
  env PATH="${TMP_DIR}:${PATH}" HSM_CARGO_ENGINE=ra-jit \
    bash "${ROOT}/scripts/cargo-reliable.sh" test ${selection_args[@]+"${selection_args[@]}"} \
    >"${TMP_DIR}/out" 2>&1 || status=$?
  [[ "$status" == 64 ]] || { cat "${TMP_DIR}/out" >&2; echo "dev $selection: wanted 64, got $status" >&2; exit 1; }
done
printf 'cargo-reliable focused ra-jit loop passed\n'
