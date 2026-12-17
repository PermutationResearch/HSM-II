#!/usr/bin/env bash
# Install scripts/rustc-queue-wrapper.sh as the user-wide cargo rustc wrapper,
# so every cargo build on this machine waits its turn in scripts/build-queue.sh,
# including builds started by ad hoc scripts that never call cargo-reliable.sh.
#
#   bash scripts/install-rustc-queue-wrapper.sh --check      # report, change nothing
#   bash scripts/install-rustc-queue-wrapper.sh --apply      # install or refresh
#   bash scripts/install-rustc-queue-wrapper.sh --uninstall  # restore the old wrapper
#
# The wrapper, build-queue.sh and build-queue-make-room.sh are copied to
# HSM_RUSTC_QUEUE_HOME (default ~/.hsmii/build-queue), so the config never
# points into a checkout whose branch can change. The `build.rustc-wrapper` it replaces in
# ${CARGO_HOME:-~/.cargo}/config.toml (for example sccache) is kept in
# `next-wrapper` and still runs after the queue. The config is backed up first.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="${HSM_RUSTC_QUEUE_HOME:-${HOME}/.hsmii/build-queue}"
CONFIG="${CARGO_HOME:-${HOME}/.cargo}/config.toml"
WRAPPER="${DEST}/rustc-queue-wrapper.sh"

# Prints the current build.rustc-wrapper value, or nothing.
current_wrapper() {
  [[ -f "${CONFIG}" ]] || return 0
  awk '
    /^[[:space:]]*\[/ { in_build = ($0 ~ /^[[:space:]]*\[build\][[:space:]]*$/) }
    in_build && /^[[:space:]]*rustc-wrapper[[:space:]]*=/ {
      line = $0
      sub(/^[^=]*=[[:space:]]*"/, "", line)
      sub(/".*$/, "", line)
      print line
      exit
    }' "${CONFIG}"
}

# Rewrites build.rustc-wrapper to $1 (empty removes the key), keeping every
# other line as it was.
set_wrapper() {
  local value="$1" tmp
  mkdir -p "$(dirname "${CONFIG}")"
  touch "${CONFIG}"
  tmp="$(mktemp "${CONFIG}.XXXXXX")"
  awk -v value="${value}" '
    function emit() { if (!done && value != "") print "rustc-wrapper = \"" value "\""; done = 1 }
    /^[[:space:]]*\[/ {
      if (in_build) emit()
      in_build = ($0 ~ /^[[:space:]]*\[build\][[:space:]]*$/)
      if (in_build) seen_build = 1
      print
      next
    }
    in_build && /^[[:space:]]*rustc-wrapper[[:space:]]*=/ { emit(); next }
    { print }
    END {
      if (in_build) emit()
      if (!seen_build && value != "") { print ""; print "[build]"; print "rustc-wrapper = \"" value "\"" }
    }' "${CONFIG}" >"${tmp}"
  mv "${tmp}" "${CONFIG}"
}

copies_current() {
  cmp -s "${ROOT}/scripts/rustc-queue-wrapper.sh" "${WRAPPER}" &&
    cmp -s "${ROOT}/scripts/build-queue.sh" "${DEST}/build-queue.sh" &&
    cmp -s "${ROOT}/scripts/build-queue-make-room.sh" "${DEST}/build-queue-make-room.sh"
}

case "${1:-}" in
  --check)
    configured="$(current_wrapper)"
    status=0
    if [[ "${configured}" == "${WRAPPER}" ]]; then
      echo "installed: ${CONFIG} build.rustc-wrapper = ${WRAPPER}"
      echo "chains to: $(cat "${DEST}/next-wrapper" 2>/dev/null || echo '(nothing)')"
    else
      echo "not installed: ${CONFIG} build.rustc-wrapper = ${configured:-(unset)}"
      status=1
    fi
    if [[ -f "${WRAPPER}" ]] && ! copies_current; then
      echo "stale: the installed copies differ from this checkout; rerun --apply"
      status=1
    fi
    exit "${status}"
    ;;
  --apply)
    mkdir -p "${DEST}"
    install -m 0755 "${ROOT}/scripts/rustc-queue-wrapper.sh" "${WRAPPER}"
    install -m 0644 "${ROOT}/scripts/build-queue.sh" "${DEST}/build-queue.sh"
    install -m 0644 "${ROOT}/scripts/build-queue-make-room.sh" "${DEST}/build-queue-make-room.sh"
    configured="$(current_wrapper)"
    if [[ "${configured}" != "${WRAPPER}" ]]; then
      if [[ -f "${CONFIG}" ]]; then
        cp -p "${CONFIG}" "${CONFIG}.bak-$(date +%Y%m%d%H%M%S)"
      fi
      printf '%s\n' "${configured}" >"${DEST}/next-wrapper"
      set_wrapper "${WRAPPER}"
    fi
    echo "installed: every cargo build now queues through ${WRAPPER}"
    echo "chains to: $(cat "${DEST}/next-wrapper")"
    echo "status:    bash ${DEST}/build-queue.sh status"
    ;;
  --uninstall)
    configured="$(current_wrapper)"
    if [[ "${configured}" != "${WRAPPER}" ]]; then
      echo "not installed; ${CONFIG} left unchanged"
      exit 0
    fi
    cp -p "${CONFIG}" "${CONFIG}.bak-$(date +%Y%m%d%H%M%S)"
    previous=""
    [[ -r "${DEST}/next-wrapper" ]] && IFS= read -r previous <"${DEST}/next-wrapper"
    set_wrapper "${previous}"
    echo "restored build.rustc-wrapper = ${previous:-(unset)}"
    ;;
  *)
    echo "usage: install-rustc-queue-wrapper.sh --check | --apply | --uninstall" >&2
    exit 64
    ;;
esac
