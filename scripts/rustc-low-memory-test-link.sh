#!/usr/bin/env bash
# Keep the monolithic root test harness linkable on memory-constrained macOS
# builders. Apple ld's compact-unwind synthesis is optional; disabling it
# retains DWARF unwinding while avoiding that linker's largest memory spike.
set -euo pipefail

rustc_bin="$1"
shift

crate_name=""
is_test=0
expect_crate_name=0
for arg in "$@"; do
  if [[ "$expect_crate_name" == "1" ]]; then
    crate_name="$arg"
    expect_crate_name=0
    continue
  fi
  case "$arg" in
    --crate-name) expect_crate_name=1 ;;
    --test) is_test=1 ;;
  esac
done

if [[ "$(uname -s)" == "Darwin" && "$crate_name" == "hyper_stigmergy" && "$is_test" == "1" ]]; then
  exec "$rustc_bin" "$@" -C link-arg=-Wl,-no_compact_unwind
fi

exec "$rustc_bin" "$@"
