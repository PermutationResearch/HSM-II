#!/usr/bin/env bash
# Run Cargo with settings that work under Cursor's sandbox + libc shim quirks:
# - Cursor injects CARGO_TARGET_DIR under a temp cache; redirect artifacts into ./target.
# - mysql_common pulls zstd-sys, whose build.rs uses std::fs::copy on headers; on macOS that
#   can return EPERM in restricted environments while read/write succeeds. Using the system
#   libzstd via pkg-config skips that copy entirely when libzstd + pkg-config are present.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# The user-global Cargo config enables sccache, whose cache/daemon state lives
# outside Codex's writable sandbox. An empty environment override bypasses the
# wrapper there without disabling sccache for ordinary terminals or CI.
if [[ -n "${CODEX_SANDBOX:-}" ]]; then
  export RUSTC_WRAPPER=""
  export CARGO_BUILD_RUSTC_WRAPPER=""
fi

# Homebrew (Apple Silicon / Intel) — libzstd.pc lives here even when pkg-config is on PATH.
for brew_prefix in /opt/homebrew /usr/local; do
  pc_dir="${brew_prefix}/opt/zstd/lib/pkgconfig"
  if [[ -d "${pc_dir}" ]]; then
    export PKG_CONFIG_PATH="${pc_dir}${PKG_CONFIG_PATH:+:${PKG_CONFIG_PATH}}"
  fi
done
export PATH="/opt/homebrew/bin:/usr/local/bin:/opt/homebrew/sbin:/usr/local/sbin:${PATH}"

unset CARGO_TARGET_DIR || true
# HSM_CARGO_TARGET_DIR moves artifacts off a full internal disk (for example
# onto an external volume); the free-space watchdog follows it.
export CARGO_TARGET_DIR="${HSM_CARGO_TARGET_DIR:-${ROOT}/target}"

# The root crate's unit-test harness is a single very large macOS linker job.
# A filtered command such as `cargo test --lib shared_packages` still links the
# entire harness before it can select the test names.  That link has produced
# multi-GiB temporary growth on a nearly full disk, so test runs are built with
# one job, no incremental state or debuginfo, and a free-space watchdog.
if [[ "${1:-}" == "test" ]]; then
  export CARGO_BUILD_JOBS="${HSM_CARGO_TEST_JOBS:-1}"
  export CARGO_INCREMENTAL=0
  export CARGO_PROFILE_TEST_DEBUG=0
  export CARGO_PROFILE_DEV_DEBUG=0

  if [[ "$(uname -s)" == "Darwin" ]]; then
    # This wrapper adds -no_compact_unwind only to the root test link and
    # delegates every other rustc invocation unchanged.  It is deliberately
    # scoped to test commands so normal development/build wrapper behavior is
    # preserved.
    export RUSTC_WRAPPER="${ROOT}/scripts/rustc-low-memory-test-link.sh"
    export CARGO_BUILD_RUSTC_WRAPPER="${ROOT}/scripts/rustc-low-memory-test-link.sh"
  fi

  # Watch free space while the test build runs instead of demanding a fixed
  # budget up front: stop cargo only when the volume actually nears full, so
  # an ENOSPC can never wedge the host. HSM_CARGO_MIN_FREE_KIB sets the floor.
  min_free_kib="${HSM_CARGO_MIN_FREE_KIB:-1572864}"
  if [[ ! "${min_free_kib}" =~ ^[0-9]+$ ]]; then
    echo "cargo-reliable: HSM_CARGO_MIN_FREE_KIB must be an integer; refusing test build" >&2
    exit 78
  fi
  # Swap grows on the system container even when artifacts go elsewhere, so
  # the floor applies to both the target volume and the checkout's volume.
  free_kib() {
    mkdir -p "${CARGO_TARGET_DIR}"
    df -Pk "${CARGO_TARGET_DIR}" "${ROOT}" | awk 'NR > 1 && (min == "" || $4 < min) { min = $4 } END { print min }'
  }
  [[ "$(free_kib)" =~ ^[0-9]+$ ]] || {
    echo "cargo-reliable: cannot determine free disk space; refusing test build" >&2
    exit 78
  }
fi

# The unattended dispatch future (execute_worker_inner_for_surface_timed) is one
# large async state machine; unoptimized, its fresh-dispatch path needs more than
# the 2 MiB a libtest thread gets by default. Overflowing aborts the whole test
# process (SIGABRT), so the run blames whichever test reached it first and drops
# every test that had not finished — it reads as a flake at a random test.
# 4 MiB is the measured floor; 8 MiB leaves headroom. `.cargo/config.toml` sets
# this too, but `.cargo/` is gitignored, so CI and fresh clones only get it here.
# Production twin: hsm_console builds its tokio runtime with thread_stack_size.
export RUST_MIN_STACK="${RUST_MIN_STACK:-8388608}"

if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists libzstd 2>/dev/null; then
  export ZSTD_SYS_USE_PKG_CONFIG=1
else
  unset ZSTD_SYS_USE_PKG_CONFIG || true
fi

# One compile at a time per machine: concurrent agents each starting a
# multi-GiB rustc/link swap the host until every build crawls or dies. Heavy
# subcommands wait their turn in scripts/build-queue.sh (`bash
# scripts/build-queue.sh status` shows the line; HSM_BUILD_QUEUE=0 opts out).
# `exec cargo` keeps this pid, so the slot is held until cargo itself exits.
# shellcheck source=scripts/build-queue.sh
source "${ROOT}/scripts/build-queue.sh"
case "${1:-}" in
  build | b | check | c | clippy | test | t | bench | doc | d | rustc | rustdoc | fix | install)
    hsm_build_queue_acquire cargo "$@"
    ;;
  run | r)
    # `cargo run` may serve for hours: build under the slot, then release it
    # before the program starts. Every `run` flag before `--` is a build flag.
    hsm_build_queue_acquire cargo "$@"
    build_args=(build)
    shift_args=("${@:2}")
    for arg in ${shift_args[@]+"${shift_args[@]}"}; do
      [[ "${arg}" == "--" ]] && break
      build_args+=("${arg}")
    done
    cargo "${build_args[@]}"
    hsm_build_queue_release
    ;;
esac

if [[ "${1:-}" != "test" ]]; then
  exec cargo "$@"
fi

# Run cargo in its own process group so a stop reaches rustc behind the test
# link wrapper too; signalling only cargo orphaned a multi-GiB rustc.
set -m
cargo "$@" &
cargo_pid=$!
set +m
stop_cargo() {
  kill -TERM -- "-${cargo_pid}" 2>/dev/null || true
  wait "${cargo_pid}" 2>/dev/null || true
}
trap 'stop_cargo; exit 143' INT TERM
while kill -0 "${cargo_pid}" 2>/dev/null; do
  available_kib="$(free_kib)"
  if [[ "${available_kib}" =~ ^[0-9]+$ ]] && (( available_kib < min_free_kib )); then
    echo "cargo-reliable: stopping cargo test: ${available_kib} KiB free is below ${min_free_kib} KiB" >&2
    stop_cargo
    exit 75
  fi
  sleep 5
done
wait "${cargo_pid}"
