#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-cargo-reliable.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

cat >"${TMP_DIR}/cargo" <<'EOF'
#!/usr/bin/env bash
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
