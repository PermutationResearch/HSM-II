#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${DATABASE_URL:-}" ]]; then
  echo "DATABASE_URL must point to an isolated PostgreSQL cluster" >&2
  exit 2
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export HSM_COMMITTED_MIGRATIONS_DIR="${HSM_COMMITTED_MIGRATIONS_DIR:-$repo_root/migrations}"

node --test scripts/hsm-extension-conformance.test.mjs
CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 RUSTC_WRAPPER= \
  cargo test -p hsm-extension-sdk -- --nocapture
npm --prefix sdk/javascript test
CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 RUSTC_WRAPPER= \
  cargo test -p hsm-extension-wasi-runtime -- --nocapture
CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 RUSTC_WRAPPER= \
  cargo test --test extension_lifecycle_transport -- --nocapture
CARGO_BUILD_JOBS=1 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 RUSTC_WRAPPER= \
  bash scripts/cargo-reliable.sh test --lib 'extension_' -- --nocapture --test-threads=1
