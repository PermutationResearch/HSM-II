#!/usr/bin/env bash
# Compatibility entrypoint for callers of the macOS root-test wrapper.
# Keep the platform linker's unwind tables: -no_compact_unwind makes real
# panic-catching tests abort on arm64 macOS even when __eh_frame remains.
# cargo-reliable.sh owns the build-resource settings and disk watchdog.
set -euo pipefail

rustc_bin="$1"
shift

exec "$rustc_bin" "$@"
