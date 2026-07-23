---
description: Run Rust cargo check or test with the correct env setup for HSM-II. Handles .env sourcing, DATABASE_URL export, cargo profile settings, and the cargo-reliable.sh wrapper. Use when verifying builds or running tests after code changes.
agent: main
---

# Rust Check / Test

Run cargo check or test with the correct HSM-II environment setup.

## Usage

```
/rust-check check           # cargo check --lib
/rust-check test            # cargo test --lib (all)
/rust-check test <filter>   # cargo test --lib -- <filter>
/rust-check test-threads N  # cargo test --lib -- --test-threads=N
```

## Procedure

1. Source `.env` and export `DATABASE_URL`:
   ```bash
   cd /Users/cno/hyper-stigmergic-morphogenesisII
   set -a; source .env >/dev/null 2>&1; set +a
   export DATABASE_URL="$HSM_COMPANY_OS_DATABASE_URL"
   export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
   ```

2. Run the appropriate cargo-reliable.sh command:
   - **check**: `bash scripts/cargo-reliable.sh check --lib 2>&1 | grep -E "^error|error\[|Finished"`
   - **test (all)**: `bash scripts/cargo-reliable.sh test --lib 2>&1 | tail -20`
   - **test (filtered)**: `bash scripts/cargo-reliable.sh test --lib -- <FILTER> 2>&1 | tail -20`

3. Report results:
   - If `cargo check` shows 0 errors → "Build clean."
   - If `cargo test` shows failures → report the failing test names and output.
   - If env setup fails (missing .env or DATABASE_URL) → report the specific missing var.

## Notes

- Uses `scripts/cargo-reliable.sh` which handles `CARGO_TARGET_DIR` and `zstd-sys` issues.
- `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` speed up builds by skipping debug symbols.
- For full test suite, use `--test-threads=1` when tests share database state.
