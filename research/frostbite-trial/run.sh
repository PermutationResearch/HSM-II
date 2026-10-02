#!/usr/bin/env bash
# Train + quantize, build three guest variants, run each over the full test set.
set -euo pipefail
cd "$(dirname "$0")"
PY=${PYTHON:-python3}
if [[ ! -x .venv/bin/python ]]; then "$PY" -m venv .venv && .venv/bin/pip install -q numpy scikit-learn; fi
rustup target add riscv64imac-unknown-none-elf >/dev/null
.venv/bin/python train.py
.venv/bin/python devnet/export.py >/dev/null
(cd guest && CARGO_TARGET_DIR=target-sys cargo build -q --release --features syscall \
          && CARGO_TARGET_DIR=target-soft cargo build -q --release \
          && CARGO_TARGET_DIR=target-soft3 CARGO_PROFILE_RELEASE_OPT_LEVEL=3 cargo build -q --release)
# Pin target dirs: the repo's .cargo/config.toml redirects builds to the shared root target/.
(cd emu && CARGO_TARGET_DIR=target cargo build -q --release)
for v in sys soft soft3; do
  emu/target/release/fbemu "guest/target-$v/riscv64imac-unknown-none-elf/release/digits-guest" build
  echo
done
