# Governed compiler verification

This pure library supports recorded orders and asserted property evidence; the CLI emits recorded-order draft registry candidates. The property API and its closed questions are documented in [docs/property-adapter.md](docs/property-adapter.md). These compilers do not connect to a database, approve definitions, certify source facts or grant execution authority. The runtime owns authenticated policy admission, human review, current query-instance certification and publication gates.

Run the commands below from the repository root. Ordinary Cargo is the verification engine. Explicitly clear all four compiler-wrapper variables for every build/check command, because a globally configured workspace wrapper can otherwise remain active even when the outer wrapper is disabled. These command-scoped overrides leave the user's global configuration unchanged.

Use a fresh dedicated target when establishing build provenance or comparing a source mutant. An external target can be selected if the internal disk is constrained; the standard queue and disk guards still apply.

```bash
compiler_target_dir="$(mktemp -d "${TMPDIR:-/tmp}/governed-compiler-aot.XXXXXX")"

RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
HSM_CARGO_ENGINE=cargo HSM_CARGO_TARGET_DIR="$compiler_target_dir" \
HSM_PROPERTY_TEST_FIXTURE_PATH="$compiler_target_dir/property-synthetic-fixture.json" \
  bash scripts/cargo-reliable.sh test -p company-os-governed-compiler --locked --offline --tests

RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
HSM_CARGO_ENGINE=cargo HSM_CARGO_TARGET_DIR="$compiler_target_dir" \
  bash scripts/cargo-reliable.sh build -p company-os-governed-compiler --locked --offline --bin company-os-governed-compiler

HSM_GOVERNED_COMPILER_BIN="$compiler_target_dir/debug/company-os-governed-compiler" \
  python3 crates/company-os-governed-compiler/tests/postgres_correctness.py

HSM_PROPERTY_SQL_FIXTURE="$compiler_target_dir/property-synthetic-fixture.json" \
HSM_GOVERNED_COMPILER_BIN="$compiler_target_dir/debug/company-os-governed-compiler" \
  python3 crates/company-os-governed-compiler/tests/property_postgres.py

RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
HSM_CARGO_ENGINE=cargo HSM_CARGO_TARGET_DIR="$compiler_target_dir" \
  bash scripts/cargo-reliable.sh clippy -p company-os-governed-compiler --locked --offline --all-targets -- -D warnings

RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
HSM_CARGO_ENGINE=cargo HSM_CARGO_TARGET_DIR="$compiler_target_dir" RUSTDOCFLAGS='-D warnings' \
  bash scripts/cargo-reliable.sh doc -p company-os-governed-compiler --locked --offline --no-deps
```

The PostgreSQL runner never builds the CLI. Without `HSM_GOVERNED_COMPILER_BIN`, it defaults to `target/debug/company-os-governed-compiler` under the repository root. Always supply the explicit executable path after using a separate target directory. It creates and cleans its own PostgreSQL cluster, listens only on a private Unix socket, and does not read ambient connection strings. `HSM_TEST_PG_BIN` can select a PostgreSQL 16+ installation.

For a mutation proof, keep original and mutant source copies and fresh target directories separate. Before running the selected test, inspect the actual CLI output: its semantic source pin must equal the intended source bytes and the changed behavior must be present. A successful build or an unexpected green test against an unchanged executable is not a regression proof. Preserve the failure/provenance evidence and restore the original source or select its verified preserved executable for the green control.

`--model` exposes the full typed semantic manifest and its digest. Candidates also carry that full snapshot in immutable `validation_policy.compiled_query`. Repository code/schema pins describe the implemented grain, units and join laws; they are not live financial source evidence or certification. All three metric results are decimal strings. Lexical normalization preserves their represented digits without financial rounding, and cannot recover precision already lost in stored float amounts.

The crate needs the repository migration and ingestion files referenced by its compile-time source pins. A standalone copy must retain those same relative paths and bytes.
