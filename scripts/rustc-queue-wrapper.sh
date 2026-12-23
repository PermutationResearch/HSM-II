#!/usr/bin/env bash
# rustc wrapper that puts every cargo build on this machine through the build
# queue (scripts/build-queue.sh), whatever script, PATH, or checkout started it.
#
# cargo runs `<wrapper> <rustc> <args...>` for each compilation. The first
# real compilation of a cargo run takes a queue ticket owned by that cargo
# process (this wrapper's parent), so the run holds the machine's build slot
# until cargo exits and every later rustc of the same run passes straight
# through. Builds started through scripts/cargo-reliable.sh already hold the
# slot, and so does any cargo nested under a slot holder; both pass through.
# Compiler probes (`-vV`, `--print ...`) never wait.
#
# Installed by scripts/install-rustc-queue-wrapper.sh as
# ~/.cargo/config.toml `build.rustc-wrapper`. The wrapper it replaces (for
# example sccache) is chained through HSM_RUSTC_QUEUE_NEXT, or through the
# `next-wrapper` file the installer writes beside this script.
# HSM_BUILD_QUEUE=0 disables queueing, as for scripts/build-queue.sh.

set -u
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

next="${HSM_RUSTC_QUEUE_NEXT-}"
if [[ -z "${next}" && -r "${here}/next-wrapper" ]]; then
  IFS= read -r next <"${here}/next-wrapper" || true
fi

run_next() {
  if [[ -n "${next}" && -x "${next}" ]]; then
    exec "${next}" "$@"
  fi
  exec "$@"
}

if [[ $# -lt 1 ]]; then
  echo "usage: rustc-queue-wrapper.sh RUSTC [ARGS...] (set as cargo build.rustc-wrapper)" >&2
  exit 64
fi

for arg in "${@:2}"; do
  case "${arg}" in
    -V | -vV | --version | --print | --print=*) run_next "$@" ;;
  esac
done

# shellcheck source=scripts/build-queue.sh
source "${here}/build-queue.sh"
cargo_command="$(ps -o command= -p "${PPID}" 2>/dev/null | cut -c1-200)"
HSM_BQ_OWNER_PID="${PPID}" hsm_build_queue_acquire "${cargo_command:-cargo pid ${PPID}}"
run_next "$@"
