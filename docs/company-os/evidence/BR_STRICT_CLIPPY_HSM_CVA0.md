# `beads_rust` strict Clippy baseline — hsm-cva0

Date: 2026-08-08

Status: strict all-target Clippy baseline eliminated and committed upstream; the
installed user binary was not replaced.

## Scope

Work was isolated in `/private/tmp/beads_rust-codex-20260808` so the shared HSM
checkout and installed `br` remained untouched. The starting report contained
85 library errors and 98 all-target errors. JSON diagnostics reduced the
combined output to 98 unique source diagnostics.

The correct project toolchain is `nightly-2026-07-28`. The machine's default
`nightly-2026-02-03` cannot compile `sysinfo 0.39.6` and emits 28 unrelated
unstable `cfg_select` errors, so it is not a valid verification toolchain for
this revision.

## Result

Upstream commit: `ef7bbe03` (`fix strict clippy baseline`)

The change removes every strict diagnostic without a crate-, module-, test-,
or workspace-wide lint suppression. The principal fixes are:

- borrowed configuration and conflict-detail inputs instead of cloning or
  consuming them;
- heap-backed 64 KiB and 1 MiB scratch buffers instead of large stack arrays;
- boxed the large pending-sync receipt enum variant;
- replaced `Option<Option<GitPathIdentity>>` with an explicit parsed-state
  enum;
- reduced visibility and removed misleading underscore-prefixed names for
  locks that are intentionally retained and used;
- made mutex-guard release points explicit;
- removed dead test helpers and redundant matches, fields, borrows, clones,
  and fallible wrappers;
- added narrow, reasoned `#[expect(...)]` annotations only where long linear
  transaction, attestation, rendering, or regression-test flows are an
  intentional auditability property;
- raised declared MSRV from Rust 1.88 to 1.89 because the existing production
  code already uses `File::try_lock` and `TryLockError`, stabilized in 1.89.

`Cargo.lock` was preserved byte-for-byte; newer Cargo's removal of historical
`[[patch.unused]]` entries was excluded as unrelated churn.

## Passing verification

- `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= cargo +nightly-2026-07-28 clippy --all-targets -- -D warnings`
- `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= cargo +nightly-2026-07-28 check --all-targets`
- `cargo +nightly-2026-07-28 fmt --all -- --check`
- `git diff --check`
- `TMPDIR=/private/tmp RUSTC_WRAPPER= cargo +nightly-2026-07-28 test --lib sync_merge -- --test-threads=1`: 34 passed, 0 failed.

The complete library run with the canonical non-symlinked temp path executed
2,719 tests: 2,708 passed, 9 ignored, and 2 failed for pre-existing macOS test
portability assumptions:

- `test_fix_recovery_artifacts_aged_is_idempotent_no_op_on_second_call` invokes
  GNU-only `touch -d`, unsupported by macOS BSD `touch`;
- `non_utf8_jsonl_leaf_is_observed_without_lossy_argument_conversion` tries to
  create an invalid-UTF-8 filename that this macOS filesystem rejects with
  `Illegal byte sequence`.

An initial full-library run without `TMPDIR=/private/tmp` also failed hardened
path tests because macOS exposes the default temporary directory through the
`/var -> /private/var` symlink. Re-running the affected 34-test group with the
canonical temp path passed completely.

## Existing stale E2E assertions

Three edited E2E files received only lint annotations or dead-helper removal.
Their focused scenarios remain non-green for pre-existing contract drift, not
for the Clippy changes:

- additive reconciliation uses the removed `br create --id` CLI option;
- reviewed schema migration expects schema version 15 while the runtime emits
  current version 17;
- the post-release write-lock assertion expects
  `persistent_advisory_inode`, while the current doctor response classifies
  the fresh lock by age.

These failures are recorded here rather than hidden or described as passing.
