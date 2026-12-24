#!/usr/bin/env bash
# Build the in-guest exec server and run the microVM sandbox tests against
# real VMs.
#
#   HSM_VMON_BIN     vibemon binary, signed with its hvf.entitlements on macOS
#   HSM_VMON_KERNEL  vmon-kernel-<arch> from the same vibemon release
set -euo pipefail

: "${HSM_VMON_BIN:?path to a signed vmon binary}"
: "${HSM_VMON_KERNEL:?path to the guest kernel}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
arch="$(uname -m)"
[[ "$arch" == arm64 ]] && arch=aarch64
target="$arch-unknown-linux-musl"
linker_variable="CARGO_TARGET_$(tr 'a-z-' 'A-Z_' <<<"$target")_LINKER"
target_dir="${CARGO_TARGET_DIR:-$root/target}"

cd "$root"
# rust-lld ships with Rust, so the static guest binary needs no C toolchain.
env "$linker_variable=rust-lld" cargo build --locked --release --target "$target" \
  -p company-os-remote-exec --no-default-features --bin company-os-remote-execd

HSM_GUEST_EXECD="$target_dir/$target/release/company-os-remote-execd" \
  cargo test --locked -p company-os-remote-exec --no-default-features --features vm-tests --test vibemon \
  -- --ignored --test-threads=1
