#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

target="wasm32-unknown-unknown"
features="js-fetch"

RUSTC_WRAPPER= cargo check --locked \
  -p hsm-agent-provider-http \
  --target "$target" \
  --no-default-features \
  --features "$features"

tree="$(RUSTC_WRAPPER= cargo tree --locked \
  -p hsm-agent-provider-http \
  --target "$target" \
  --no-default-features \
  --features "$features" \
  -e normal)"

for forbidden in reqwest hyper hyper-tls native-tls rustls openssl socket2; do
  if rg -q "(^|[[:space:]├└│─])${forbidden} v" <<<"$tree"; then
    echo "forbidden native HTTP/TLS dependency in hosted-WASM graph: $forbidden" >&2
    exit 1
  fi
done

for required in js-sys wasm-bindgen wasm-bindgen-futures; do
  if ! rg -q "(^|[[:space:]├└│─])${required} v" <<<"$tree"; then
    echo "missing hosted-WASM dependency: $required" >&2
    exit 1
  fi
done

echo "hosted-WASM Fetch graph: PASS (no native socket/TLS stack)"
