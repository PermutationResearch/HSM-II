#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target_dir="${HSM_AGENT_WASI_TARGET_DIR:-$repo_root/target/hsm-agent-wasi-http}"
component="$target_dir/wasm32-wasip2/release/examples/wasi_http_probe.wasm"

RUSTC_WRAPPER= CARGO_TARGET_DIR="$target_dir" cargo build \
  --manifest-path "$repo_root/crates/hsm-agent-provider-http/Cargo.toml" \
  --locked \
  --example wasi_http_probe \
  --target wasm32-wasip2 \
  --no-default-features \
  --features wasi-http \
  --release

node "$repo_root/crates/hsm-agent-provider-http/tests/wasi-http-live.mjs" "$component"

RUSTC_WRAPPER= cargo tree \
  --manifest-path "$repo_root/crates/hsm-agent-provider-http/Cargo.toml" \
  --locked \
  --target wasm32-wasip2 \
  --no-default-features \
  --features wasi-http \
  | tee /dev/stderr \
  | if rg -q '^[│ ]*[├└]── (reqwest|hyper|rustls|native-tls|openssl|socket2) v'; then
      echo "native HTTP/TLS dependency leaked into WASI HTTP graph" >&2
      exit 1
    fi

wc -c "$component"
