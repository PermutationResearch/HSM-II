#!/usr/bin/env bash
# Contract for scripts/rustc-queue-wrapper.sh and its installer: a cargo run
# holds the machine build slot for its whole life, its own parallel rustc and
# nested cargo never wait on themselves, probes never wait, a killed cargo
# frees the slot, and the replaced wrapper still runs.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-rustc-queue-test.XXXXXX")"
pids=()
cleanup() {
  for pid in ${pids[@]+"${pids[@]}"}; do kill "${pid}" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

export HSM_BUILD_QUEUE_DIR="${TMP_DIR}/queue"
export HSM_BUILD_QUEUE_POLL_SECS=0.1
# Never evict real build caches from a test run.
export HSM_BUILD_QUEUE_MAKE_ROOM=0
unset HSM_BUILD_QUEUE HSM_BUILD_QUEUE_TICKET HSM_BUILD_QUEUE_TIMEOUT_SECS HSM_RUSTC_QUEUE_NEXT
QUEUE="${ROOT}/scripts/build-queue.sh"
export WRAPPER="${ROOT}/scripts/rustc-queue-wrapper.sh"
export FAKE_LOG="${TMP_DIR}/events.log"
export FAKE_RELEASE_DIR="${TMP_DIR}/release"
mkdir -p "${FAKE_RELEASE_DIR}"
: >"${FAKE_LOG}"

fail() {
  printf 'rustc-queue-wrapper contract failed: %s\n' "$*" >&2
  printf -- '--- events ---\n' >&2
  cat "${FAKE_LOG}" >&2
  printf -- '--- status ---\n' >&2
  bash "${QUEUE}" status >&2 || true
  exit 1
}

# Process start-up is slow on a loaded macOS host (security scanning of each
# exec), so positive waits get a generous budget; negative checks use fixed
# sleeps and still fail fast.
WAIT_TICKS=$((${HSM_QUEUE_TEST_WAIT_SECS:-60} * 10))
wait_for() { # wait_for <description> <command...>
  local description="$1"
  shift
  for _ in $(seq 1 "${WAIT_TICKS}"); do
    "$@" && return 0
    sleep 0.1
  done
  fail "timed out waiting for ${description}"
}

logged() { grep -qx "$1" "${FAKE_LOG}"; }
both_logged() { logged "$1" && logged "$2"; }
waiting_is() { [[ "$(bash "${QUEUE}" status | grep -c '^  #' || true)" == "$1" ]]; }
release() { touch "${FAKE_RELEASE_DIR}/$1"; }

# rustc stand-in: logs its crate, then waits for that crate's release file.
# Compiler probes (no crate name) return at once.
export FAKE_RUSTC="${TMP_DIR}/fake-rustc"
cat >"${FAKE_RUSTC}" <<'EOF'
#!/usr/bin/env bash
label=probe previous=""
for arg in "$@"; do
  [[ "${previous}" == "--crate-name" ]] && label="${arg}"
  previous="${arg}"
done
for arg in "$@"; do
  case "${arg}" in -vV | --print*) label=probe ;; esac
done
printf 'start %s\n' "${label}" >>"${FAKE_LOG}"
if [[ "${label}" != probe ]]; then
  while [[ ! -e "${FAKE_RELEASE_DIR}/${label}" ]]; do sleep 0.05; done
fi
printf 'end %s\n' "${label}" >>"${FAKE_LOG}"
EOF
chmod +x "${FAKE_RUSTC}"

# cargo stand-in: compiles its crates in parallel through the wrapper, then
# stays alive (as cargo does while it links and runs tests) until released.
export FAKE_CARGO="${TMP_DIR}/fake-cargo"
cat >"${FAKE_CARGO}" <<'EOF'
#!/usr/bin/env bash
name="$1"
shift
for crate in "$@"; do
  if [[ "${crate}" == nested:* ]]; then
    "${FAKE_CARGO}" "${crate#nested:}" "${crate#nested:}-crate" &
  else
    "${WRAPPER}" "${FAKE_RUSTC}" --crate-name "${crate}" --edition=2021 &
  fi
done
wait
while [[ ! -e "${FAKE_RELEASE_DIR}/cargo-${name}" ]]; do sleep 0.05; done
EOF
chmod +x "${FAKE_CARGO}"

# 1. A's two parallel compilations both run: cargo never waits on itself.
"${FAKE_CARGO}" A a1 a2 &
pids+=($!)
wait_for "a1 and a2 to start together" both_logged 'start a1' 'start a2'

# 2. B waits for the slot while cargo A lives, even after A's compiles end.
"${FAKE_CARGO}" B b1 &
pids+=($!)
wait_for "B to queue" waiting_is 1
release a1
release a2
wait_for "A's compiles to end" both_logged 'end a1' 'end a2'
sleep 0.5
logged 'start b1' && fail "B compiled while cargo A still held the slot"

# 3. Probes never queue, even while the machine is busy.
"${WRAPPER}" "${FAKE_RUSTC}" -vV
"${WRAPPER}" "${FAKE_RUSTC}" - --crate-name ___ --print=file-names
[[ "$(grep -c '^end probe$' "${FAKE_LOG}")" == 2 ]] || fail "compiler probes must pass while the slot is held"

# 4. B gets the slot once cargo A exits.
release cargo-A
wait_for "b1 to start after A exits" logged 'start b1'
release b1

# 5. A cargo nested under the slot holder (C) compiles without waiting.
"${FAKE_CARGO}" C c1 nested:inner &
pids+=($!)
release cargo-B
wait_for "c1 to start" logged 'start c1'
wait_for "the nested cargo's crate to start" logged 'start inner-crate'
release c1
release inner-crate
release cargo-inner

# 6. A SIGKILLed holder frees the slot for the next cargo.
"${FAKE_CARGO}" D d1 &
pids+=($!)
wait_for "D to queue" waiting_is 1
kill -9 "${pids[${#pids[@]} - 2]}"
wait_for "d1 to start after C is killed" logged 'start d1'
release d1
release cargo-D

# 7. A holder that queued through build-queue.sh (as cargo-reliable.sh does)
# lets its cargo's compilations through.
bash "${QUEUE}" run -- "${FAKE_CARGO}" E e1 2>/dev/null &
pids+=($!)
wait_for "e1 to start under a build-queue.sh holder" logged 'start e1'
release e1
release cargo-E

# 8. The replaced wrapper (sccache in practice) still runs after the queue.
cat >"${TMP_DIR}/next" <<'EOF'
#!/usr/bin/env bash
printf 'next %s\n' "$*" >>"${FAKE_LOG}"
exec "$@"
EOF
chmod +x "${TMP_DIR}/next"
HSM_RUSTC_QUEUE_NEXT="${TMP_DIR}/next" "${WRAPPER}" "${FAKE_RUSTC}" -vV
grep -q "^next ${FAKE_RUSTC} -vV$" "${FAKE_LOG}" || fail "the chained wrapper must run with rustc and its arguments"

# 9. The installer swaps the configured wrapper in and out, keeping the rest.
export CARGO_HOME="${TMP_DIR}/cargo-home"
export HSM_RUSTC_QUEUE_HOME="${TMP_DIR}/install"
mkdir -p "${CARGO_HOME}"
cat >"${CARGO_HOME}/config.toml" <<'EOF'
# shared cache
[build]
rustc-wrapper = "/opt/homebrew/bin/sccache"

[env]
SCCACHE_CACHE_SIZE = "2G"
EOF
INSTALL="${ROOT}/scripts/install-rustc-queue-wrapper.sh"
bash "${INSTALL}" --check >/dev/null && fail "--check must report a missing install"
bash "${INSTALL}" --apply >/dev/null
bash "${INSTALL}" --apply >/dev/null
grep -qx "rustc-wrapper = \"${HSM_RUSTC_QUEUE_HOME}/rustc-queue-wrapper.sh\"" "${CARGO_HOME}/config.toml" ||
  fail "--apply must point build.rustc-wrapper at the installed wrapper"
[[ "$(cat "${HSM_RUSTC_QUEUE_HOME}/next-wrapper")" == /opt/homebrew/bin/sccache ]] ||
  fail "a second --apply must keep sccache as the chained wrapper, not the queue wrapper"
grep -qx 'SCCACHE_CACHE_SIZE = "2G"' "${CARGO_HOME}/config.toml" || fail "--apply must keep other settings"
ls "${CARGO_HOME}"/config.toml.bak-* >/dev/null 2>&1 || fail "--apply must back up the config"
bash "${INSTALL}" --check >/dev/null || fail "--check must report the install"
bash "${INSTALL}" --uninstall >/dev/null
grep -qx 'rustc-wrapper = "/opt/homebrew/bin/sccache"' "${CARGO_HOME}/config.toml" ||
  fail "--uninstall must restore the previous wrapper"

echo "rustc-queue-wrapper contract: ok"
