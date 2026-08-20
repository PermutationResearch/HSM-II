#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target_dir="${HSM_AGENT_WEB_TARGET_DIR:-$repo_root/target/hsm-agent-web}"
wasm_bindgen_bin="${WASM_BINDGEN:-$(command -v wasm-bindgen || true)}"

if [[ -z "$wasm_bindgen_bin" ]]; then
  echo "wasm-bindgen CLI is required for the live browser/Node gate" >&2
  exit 2
fi

output_dir="$(mktemp -d "${TMPDIR:-/tmp}/hsm-agent-web.XXXXXX")"
trap 'rm -rf "$output_dir"' EXIT

RUSTC_WRAPPER= CARGO_TARGET_DIR="$target_dir" cargo build \
  --manifest-path "$repo_root/crates/hsm-agent-web/Cargo.toml" \
  --locked \
  --target wasm32-unknown-unknown \
  --release

"$wasm_bindgen_bin" \
  "$target_dir/wasm32-unknown-unknown/release/hsm_agent_web.wasm" \
  --target nodejs \
  --out-dir "$output_dir/node"

node "$repo_root/crates/hsm-agent-web/tests/live-fetch.mjs" \
  "$output_dir/node/hsm_agent_web.js"

"$wasm_bindgen_bin" \
  "$target_dir/wasm32-unknown-unknown/release/hsm_agent_web.wasm" \
  --target web \
  --out-dir "$output_dir/web"

test -s "$output_dir/web/hsm_agent_web.js"
test -s "$output_dir/web/hsm_agent_web_bg.wasm"
wc -c "$output_dir/web/hsm_agent_web_bg.wasm"
