#!/usr/bin/env bash
# Exercise the actual dependency-light dialogue modules without linking the
# monolithic Company OS test binary. Never substitutes mocks for store I/O.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROOF_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-dialogue-proof.XXXXXX")"
trap 'rm -rf "$PROOF_DIR"' EXIT
python3 - "$ROOT" "$PROOF_DIR" <<'PY'
import json, pathlib, sys
root, proof = map(pathlib.Path, sys.argv[1:])
(proof / 'Cargo.toml').write_text('''[package]
name = "hsm-dialogue-storage-proof"
version = "0.0.0"
edition = "2021"
[workspace]
[lib]
path = "lib.rs"
[dependencies]
hsm-core = { path = ''' + json.dumps(str(root / 'crates/hsm-core')) + ''' }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
sha2 = "0.10"
uuid = { version = "1.6", features = ["serde", "v4"] }
tempfile = "3.27.0"
fs2 = "0.4"
''')
(proof / 'lib.rs').write_text('#[path = ' + json.dumps(str(root / 'src/company_os/dialogue_store.rs')) + ']\npub mod dialogue_store;\n#[path = ' + json.dumps(str(root / 'src/company_os/dialogue_ingest.rs')) + ']\npub mod dialogue_ingest;\n')
PY
RUSTC_WRAPPER="" CARGO_BUILD_RUSTC_WRAPPER="" CARGO_INCREMENTAL=0 \
  CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 \
  CARGO_TARGET_DIR="$ROOT/target/dialogue-storage-proof" \
  cargo test --offline --manifest-path "$PROOF_DIR/Cargo.toml" "$@"
