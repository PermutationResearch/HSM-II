#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-cargo-reliable.XXXXXX")"
trap 'rm -rf "${TMP_DIR}"' EXIT

cat >"${TMP_DIR}/cargo" <<'EOF'
#!/usr/bin/env bash
if [[ -n "${FAKE_CARGO_CALLS:-}" ]]; then
  printf 'args=%s\nCARGO_BUILD_JOBS=%s\nCARGO_INCREMENTAL=%s\nCARGO_PROFILE_TEST_DEBUG=%s\nCARGO_PROFILE_DEV_DEBUG=%s\n' \
    "$*" "${CARGO_BUILD_JOBS-<unset>}" "${CARGO_INCREMENTAL-<unset>}" \
    "${CARGO_PROFILE_TEST_DEBUG-<unset>}" "${CARGO_PROFILE_DEV_DEBUG-<unset>}" >> "$FAKE_CARGO_CALLS"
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
