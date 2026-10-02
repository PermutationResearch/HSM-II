#!/usr/bin/env bash
# Build Cauldron's own `mlp` guest for this manifest and run it on ../emu over the
# whole test set. The guest runs only inside the interpreter, never on the host.
#
#   devnet/check-cauldron-guest.sh <path-to-reflow-research/Cauldron-clone>
#
# config.rs is rendered by hand to match cauldron/guest.py:render_config for the
# `mlp` template, so no Cauldron Python code runs. Needs ../run.sh and
# devnet/export.py to have run first.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
TRIAL="$(dirname "$HERE")"
CAULDRON="${1:?usage: $0 <Cauldron clone>}"
TEMPLATE="$CAULDRON/cauldron/templates/guest_mlp"
MANIFEST="$HERE/out/frostbite-model.toml"
[[ -f "$TEMPLATE/src/main.rs" ]] || { echo "no mlp template at $TEMPLATE" >&2; exit 1; }
[[ -f "$MANIFEST" ]] || { echo "run devnet/export.py first" >&2; exit 1; }

scale() { awk -v k="$1" '$1 == k { print $3 }' "$MANIFEST"; }
S1="$(scale w1_scale_q16)"
S2="$(scale w2_scale_q16)"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
cp -R "$TEMPLATE/." "$WORK/"
# The template never uses frostbite-sdk; drop the path dependency so it builds standalone.
sed -i.bak '/^frostbite-sdk/d' "$WORK/Cargo.toml"
printf '\n[workspace]\n' >> "$WORK/Cargo.toml"
cat > "$WORK/src/config.rs" <<EOF
//! Auto-generated config constants (patched by Cauldron).

pub const CONTROL_OFFSET: usize = 0x0000;
pub const INPUT_MAX: usize = 4096;
pub const OUTPUT_MAX: usize = 256;

pub const SCRATCH_MIN: usize = 262144;
pub const RESERVED_TAIL: usize = 32;
pub const STACK_GUARD: usize = 0x4000;
pub const STACK_PTR: usize = 245728;

pub const INPUT_DIM: usize = 64;
pub const HIDDEN_DIM: usize = 32;
pub const OUTPUT_DIM: usize = 10;

pub const WEIGHTS_SEG: u32 = 1;
pub const WEIGHTS_OFFSET: usize = 0;
pub const WEIGHTS_DATA_OFFSET: usize = 12;

pub const W1_SCALE_Q16: i32 = $S1;
pub const W2_SCALE_Q16: i32 = $S2;

pub const HIDDEN_OFFSET: usize = 0x3000;

pub const EXPECTED_SCHEMA_HASH: u32 = 0;
pub const EXPECTED_SCHEMA_ID: u32 = 0;
EOF
(cd "$WORK" && CARGO_TARGET_DIR="$WORK/target" cargo build -q --release)
"$TRIAL/emu/target/release/fbemu" \
  "$WORK/target/riscv64imac-unknown-none-elf/release/frostbite-guest" "$HERE/out/sim" 12
