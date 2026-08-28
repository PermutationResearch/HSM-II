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
export CARGO_TARGET_DIR="${ROOT}/target"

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

exec cargo "$@"
