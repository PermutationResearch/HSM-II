#!/usr/bin/env bash
# Exercise real panic unwinding and compiler-argument forwarding through the
# compatibility wrapper. No Cargo workspace or application cache is built.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
wrapper="${1:-$ROOT/scripts/rustc-low-memory-test-link.sh}"
rustc_bin="${HSM_WRAPPER_TEST_RUSTC:-$(rustup which --toolchain stable rustc)}"
test_dir="$(mktemp -d "${TMPDIR:-/tmp}/hsm-rustc-wrapper-test.XXXXXX")"
trap 'rm -rf "$test_dir"' EXIT

cat >"$test_dir/panic-probe.rs" <<'RS'
#[cfg(not(wrapper_forwarding_probe))]
compile_error!("the wrapper must forward the caller's --cfg argument");

#[test]
fn catches_public_panic() {
    let result = std::panic::catch_unwind(|| panic!("caught wrapper probe"));
    assert!(result.is_err(), "the public catch_unwind seam must receive the panic");
}

#[test]
#[should_panic(expected = "expected wrapper probe")]
fn harness_catches_expected_panic() {
    panic!("expected wrapper probe");
}
RS

"$rustc_bin" --version
# Match the real root-harness trigger and its resource-preserving codegen and
# strip settings. The output path contains spaces to exercise argv forwarding.
bash "$wrapper" "$rustc_bin" --crate-name hyper_stigmergy --test \
  --cfg wrapper_forwarding_probe -C codegen-units=256 -C strip=debuginfo \
  "$test_dir/panic-probe.rs" -o "$test_dir/panic harness"
"$test_dir/panic harness" --nocapture --test-threads=1
