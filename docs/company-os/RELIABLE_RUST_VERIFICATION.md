# Reliable Rust verification

Use the repository wrapper for Rust checks and tests:

```bash
bash scripts/cargo-reliable.sh check --lib
bash scripts/cargo-reliable.sh test --lib
```

The wrapper restores the repository `target/` directory, disables an
unavailable sandboxed compiler cache when necessary, and uses Homebrew
`libzstd` through `pkg-config` when available. Running bare Cargo can produce a
sandbox-specific failure that does not reproduce through the supported path.

## Choose the narrowest relevant check

Examples:

```bash
bash scripts/cargo-reliable.sh check -p <package>
bash scripts/cargo-reliable.sh test -p <package> <test-filter> -- --nocapture
bash scripts/cargo-reliable.sh test --test <integration-target> -- --nocapture
cargo fmt --all -- --check
```

A filtered `test` run that executes no tests exits 66: libtest reports
`0 passed; 0 failed` as success, so a mistyped filter would otherwise read as a
green check. Ignored-only selections count as empty. Set
`HSM_CARGO_ALLOW_ZERO_TESTS=1` only when an empty selection is intended. Runs
with no libtest summary at all (`--no-run`, `-- --list`, custom harnesses) are
not affected.

Focused verification is appropriate while iterating. Broaden it when the
change crosses package boundaries, changes shared contracts, or is entering a
release gate. Do not rerun an already-green expensive gate when no relevant
file or input changed.

## Diagnose failures faithfully

- Quote the first relevant compiler/test error and the final exit status.
- Separate assertion failures from sandbox, network, linker, database, or disk
  failures.
- If a required crate is absent from the offline cache, report that fact; do
  not claim an offline check passed.
- If `zstd-sys` cannot find system headers, install or repair `pkgconf` and
  `zstd`, then rerun through the wrapper.
- If a failure appears in untouched code, run
  `node scripts/shared-tree-doctor.mjs --attribute` before assigning cause.

## `cargo clean` is exceptional

`cargo clean` can remove a large shared build cache and slow every concurrent
session. Do not run it merely because disk is low or a build failed. First
measure the exact target, attribute disk use, and request approval for the
specific cleanup when it is genuinely required. Never present cleanup as a
successful build or test.

The Console's **Build & disk** page (`/workspace/rust-space`) reports the
current workspace target directory, Cargo registry and Git caches, and
installed Rust toolchains. Its size scans skip symlinks and nested filesystems,
count allocated bytes where available, and stop after a fixed entry limit.
Only a complete scan of this workspace's own `target/` can offer the
`CARGO_TARGET_DIR=./target cargo clean --manifest-path Cargo.toml` command. The
page checks for active Cargo/Rust compiler processes before showing it; recheck
before running because another build can start in the meantime. The page
doesn't remove files or clear Cargo/Rustup caches. Those caches may be needed
for offline builds.
