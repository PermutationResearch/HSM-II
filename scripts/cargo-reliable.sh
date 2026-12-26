#!/usr/bin/env bash
# Run Cargo with settings that work under Cursor's sandbox + libc shim quirks:
# - Cursor injects CARGO_TARGET_DIR under a temp cache; redirect artifacts into ./target.
# - mysql_common pulls zstd-sys, whose build.rs uses std::fs::copy on headers; on macOS that
#   can return EPERM in restricted environments while read/write succeeds. Using the system
#   libzstd via pkg-config skips that copy entirely when libzstd + pkg-config are present.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# Explicit fast edit loop; keep root/batch compilation on its existing policy.
# See docs/RUST_TEST_FEEDBACK.md for setup, measurements and correctness limits.
cargo_command=(cargo)
dev_loop=false
case "${HSM_CARGO_ENGINE:-cargo}" in
  cargo) ;;
  ra-jit)
    case "${1:-}" in
      build|b|run|r|test|t) ;;
      *) echo 'cargo-reliable: ra-jit mode supports build, run and test; use ordinary Cargo for verification.' >&2; exit 64 ;;
    esac
    dev_package=""
    package_count=0
    package_next=false
    for argument in "${@:2}"; do
      [[ "$argument" == -- ]] && break
      if [[ "$package_next" == true ]]; then
        dev_package="$argument"
        package_next=false
      fi
      case "$argument" in
        -p|--package) package_next=true; package_count=$((package_count + 1)) ;;
        --package=*) dev_package="${argument#--package=}"; package_count=$((package_count + 1)) ;;
        -p?*) dev_package="${argument#-p}"; package_count=$((package_count + 1)) ;;
        --workspace|--all|--exclude|--exclude=*|--manifest-path|--manifest-path=*)
          echo 'cargo-reliable: ra-jit mode requires a focused workspace package (-p NAME).' >&2; exit 64 ;;
      esac
    done
    if [[ "$package_next" == true || "$package_count" != 1 || ! "$dev_package" =~ ^[a-zA-Z0-9_-]+$ || ! -f "${ROOT}/crates/${dev_package}/Cargo.toml" ]]; then
      echo 'cargo-reliable: ra-jit mode requires -p NAME for a package under crates/; use ordinary Cargo for the root harness.' >&2
      exit 64
    fi
    cargo_command+=(ra-jit)
    dev_loop=true
    ;;
  *) echo 'cargo-reliable: HSM_CARGO_ENGINE must be cargo or ra-jit.' >&2; exit 64 ;;
esac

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
if [[ "$dev_loop" == true ]]; then
  # Keep incremental/JIT artifacts separate from the ordinary batch harness.
  export CARGO_TARGET_DIR="${HSM_CARGO_TARGET_DIR:-${ROOT}/target/ra-jit-dev}"
  export CARGO_BUILD_JOBS="${HSM_CARGO_TEST_JOBS:-1}"
  export CARGO_INCREMENTAL=1
  export CARGO_PROFILE_DEV_DEBUG=0
  export CARGO_PROFILE_TEST_DEBUG=0
  export CARGO_PROFILE_DEV_OPT_LEVEL=0
  export CARGO_PROFILE_TEST_OPT_LEVEL=0
  export RA_JIT_MEMORY_MAX="${RA_JIT_MEMORY_MAX:-2G}"
fi

# A platform name alone has previously cleared the shared native cache too.
# Require an explicit artifact directory before forwarding that cleanup shape.
# Package-scoped cleanup and ordinary Cargo commands retain their behavior.
if [[ "${1:-}" == clean ]]; then
  clean_platform_requested=false
  clean_directory_explicit=false
  clean_directory_next=false
  for clean_argument in "$@"; do
    if [[ "$clean_directory_next" == true ]]; then
      [[ -n "$clean_argument" && "$clean_argument" != -* ]] && clean_directory_explicit=true
      clean_directory_next=false
    fi
    case "$clean_argument" in
      --target|--target=*) clean_platform_requested=true ;;
      --target-dir) clean_directory_next=true ;;
      --target-dir=?*) clean_directory_explicit=true ;;
    esac
  done
  if [[ "$clean_platform_requested" == true && "$clean_directory_explicit" != true ]]; then
    echo 'cargo-reliable: refusing platform-only clean; select the exact artifact subtree with --target-dir PATH to protect the shared native cache.' >&2
    exit 64
  fi
fi

# The root crate's unit-test harness is a single very large macOS linker job.
# A filtered command such as `cargo test --lib shared_packages` still links the
# entire harness before it can select the test names.  That link has produced
# multi-GiB temporary growth on a nearly full disk, so test runs are built with
# one job, no incremental state or debuginfo, and a free-space watchdog.
if [[ "${1:-}" == "test" || "${1:-}" == "t" ]]; then
  export CARGO_BUILD_JOBS="${HSM_CARGO_TEST_JOBS:-1}"
  if [[ "$dev_loop" != true ]]; then
    export CARGO_INCREMENTAL=0
  fi
  export CARGO_PROFILE_TEST_DEBUG=0
  export CARGO_PROFILE_DEV_DEBUG=0

  if [[ "$(uname -s)" == "Darwin" ]]; then
    # Retain the compatibility wrapper entrypoint without altering platform
    # unwind tables. Resource settings above and the watchdog below remain
    # responsible for bounded test builds.
    export RUSTC_WRAPPER="${ROOT}/scripts/rustc-low-memory-test-link.sh"
    export CARGO_BUILD_RUSTC_WRAPPER="${ROOT}/scripts/rustc-low-memory-test-link.sh"
  fi
fi

# Compilation can fill the artifact volume during check/build/run as well as
# tests. Keep test tuning above separate from the shared disk safety boundary;
# read-only commands such as --version do not probe or create an artifact dir.
disk_guard=false
case "${1:-}" in
  test|t|check|c|build|b|run|r|bench|rustc|rustdoc|clippy|doc|d|fix|install) disk_guard=true ;;
esac
if [[ "$disk_guard" == true ]]; then
  min_free_kib="${HSM_CARGO_MIN_FREE_KIB:-1572864}"
  if [[ ! "${min_free_kib}" =~ ^[0-9]+$ ]]; then
    echo "cargo-reliable: HSM_CARGO_MIN_FREE_KIB must be an integer; refusing ${1}" >&2
    exit 78
  fi
  # Swap grows on the system container even when artifacts go elsewhere, so
  # the floor applies to the target volume, the checkout's volume, and / itself:
  # a worktree whose target also lives on an external volume touches neither.
  free_kib() {
    mkdir -p "${CARGO_TARGET_DIR}"
    df -Pk "${CARGO_TARGET_DIR}" "${ROOT}" / | awk 'NR > 1 && (min == "" || $4 < min) { min = $4 } END { print min }'
  }
  available_kib="$(free_kib)"
  [[ "${available_kib}" =~ ^[0-9]+$ ]] || {
    echo "cargo-reliable: cannot determine free disk space; refusing ${1}" >&2
    exit 78
  }
  if (( available_kib < min_free_kib )); then
    echo "cargo-reliable: refusing cargo ${1}: ${available_kib} KiB free is below ${min_free_kib} KiB" >&2
    exit 75
  fi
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

if [[ "$disk_guard" != true ]]; then
  exec cargo "$@"
fi

# Keep the watchdog around every compilation, including the build phase of run.
run_guarded_cargo() {
  # libtest's stdout is kept so a run whose filter selected nothing can be refused
  # below; a mistyped filter otherwise reports success with zero tests executed.
  test_log="$(mktemp "${TMPDIR:-/tmp}/cargo-reliable-test.XXXXXX")"

  # Wake the disk watchdog on completion instead of holding the shared build
  # slot until the next poll. Open both ends before forking, then drop the name.
  mkfifo -m 600 "${test_log}.done"
  exec 9<>"${test_log}.done"
  rm -f "${test_log}.done"

  # Run cargo in its own process group so a stop reaches rustc behind the test
  # link wrapper too; signalling only cargo orphaned a multi-GiB rustc.
  set -m
  {
    status=0
    "${cargo_command[@]}" "$@" 9>&- | tee "${test_log}" 9>&- || status="${PIPESTATUS[0]}"
    printf '\n' >&9
    exit "$status"
  } &
  cargo_pid=$!
  set +m
  stop_cargo() {
    kill -TERM -- "-${cargo_pid}" 2>/dev/null || true
    wait "${cargo_pid}" 2>/dev/null || true
  }
  trap 'stop_cargo; rm -f "${test_log}"; exit 143' INT TERM
  while kill -0 "${cargo_pid}" 2>/dev/null; do
    available_kib="$(free_kib)"
    if [[ "${available_kib}" =~ ^[0-9]+$ ]] && (( available_kib < min_free_kib )); then
      echo "cargo-reliable: stopping cargo ${1}: ${available_kib} KiB free is below ${min_free_kib} KiB" >&2
      stop_cargo
      rm -f "${test_log}"
      exit 75
    fi
    # The batch interval would hide the millisecond-scale warm JIT turnaround.
    if [[ "$dev_loop" == true ]]; then
      sleep 0.1
    elif IFS= read -r -t 5 -u 9; then
      break
    fi
  done
  exec 9>&-
  cargo_status=0
  wait "${cargo_pid}" || cargo_status=$?

  # Sum "N passed; M failed" over every libtest summary. No summaries at all
  # (--no-run, --list, custom harnesses) is not evidence of an empty selection.
  executed="$(sed $'s/\x1b\\[[0-9;]*m//g' "${test_log}" | awk '
    /^test result: / {
      seen = 1
      for (i = 1; i < NF; i++) {
        if ($(i + 1) ~ /^(passed|failed);$/) total += $i
      }
    }
    END { if (seen) print total + 0; else print "none" }')"
  rm -f "${test_log}"

  if (( cargo_status != 0 )); then
    exit "${cargo_status}"
  fi
  if [[ "${executed}" == "0" && "${HSM_CARGO_ALLOW_ZERO_TESTS:-}" != "1" ]]; then
    echo "cargo-reliable: cargo test executed 0 tests; check the test filter (set HSM_CARGO_ALLOW_ZERO_TESTS=1 if an empty selection is intended)" >&2
    exit 66
  fi

  trap - INT TERM
}

# Queue compilation across agents; the run process releases its build slot.
# shellcheck source=scripts/build-queue.sh
source "${ROOT}/scripts/build-queue.sh"
hsm_build_queue_acquire cargo "$@"
case "${1:-}" in
  run | r)
    build_args=(build)
    shift_args=("${@:2}")
    for arg in ${shift_args[@]+"${shift_args[@]}"}; do
      [[ "${arg}" == "--" ]] && break
      build_args+=("${arg}")
    done
    run_guarded_cargo "${build_args[@]}"
    hsm_build_queue_release
    exec "${cargo_command[@]}" "$@"
    ;;
  *) run_guarded_cargo "$@" ;;
esac
