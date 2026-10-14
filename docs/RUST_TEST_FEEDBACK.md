# Rust test feedback

`cargo-reliable.sh clean --target <platform>` refuses to run without an explicit
`--target-dir PATH`. A platform-only clean previously removed shared native
artifacts too. Select the exact recoverable artifact subtree deliberately;
package-scoped `clean -p <package>` retains its existing behavior. The guard
does not establish ownership of an explicitly selected directory.

A full root library run was reported to take about 110 minutes. Its phase
breakdown has not yet been captured. Do not use that run as the default edit
loop or assume test execution accounts for all of it.

Use the smallest owning workspace package, with a relevant test filter:

```bash
python3 scripts/rust-test-feedback.py --package company-os-core --filter dialogue
```

For audited standard-library-only modules, skip the root dependency graph:

```bash
python3 scripts/rust-test-feedback.py --module worker_intent --full
python3 scripts/rust-test-feedback.py --module model_config --full
python3 scripts/rust-test-feedback.py --module world_guardrails --full
```

This compiles the actual `src/<module>.rs` with `rustc --test`; it does not
copy the implementation or its tests. The allowlist is deliberately narrow:
these modules have no external dependencies or crate imports. These runs
verify module behavior, not root integration or complete library coverage.
`verify-extracted-harnesses.sh` now uses this path for its worker-intent check.

For tests still in the root crate:

```bash
python3 scripts/rust-test-feedback.py --filter shared_packages
```

The runner gives compilation 10 minutes and execution 2 minutes, fails on
timeouts or empty selections, and saves build/test logs and `timing.json` in
a printed temporary directory. It builds once through `cargo-reliable.sh`
and lists the artifact Cargo reports before executing tests through Cargo.
The execution phase includes Cargo's warm freshness check, preserving each
package's runtime environment and working directory. A concurrent source
edit can cause another build during this phase. These budgets are feedback limits, not promised
build times. A timed-out run is incomplete verification.

Full coverage is explicit and has separately adjustable budgets:

```bash
python3 scripts/rust-test-feedback.py --full --build-timeout 7200 --test-timeout 1800
```

Do not run multiple root builds concurrently on the constrained laptop.
Reuse the same checkout, target directory, features, and profile to preserve
Cargo's artifact cache. Source edits still require rebuilding.

## What actually reduces the cost

- For code already extracted into `crates/`, select that package instead of
  rebuilding `hyper-stigmergy`. This is the immediately available smaller
  compilation boundary.
- A root test filter reduces execution, but still compiles/links the entire
  root test harness. Switching to `--no-default-features` is not currently
  a general fix: product feature flags gate surfaces while modules still
  compile (see the comments in `Cargo.toml`).
- If `build` dominates the measured run, move independently testable domain
  logic and its tests into owning workspace crates, following existing
  package boundaries. Changing the runner cannot remove this structural
  cost. Cut real inbound module seams before relying on feature flags.
- If `tests` dominates, inspect `tests.log` for long-running tests and
  profile those cases. Keep external-service tests explicit, and give async
  work completion seams rather than waiting on real-time sleeps.

The existing one-job build policy, disk watchdog, and macOS linker wrapper
remain in force. Increasing jobs or enabling incremental state requires
resource measurements: current policy documents prior disk/link failures.
No full-suite speedup is claimed until a complete timed run proves it.

## Local setup evidence (2026-10-09)

The default rustup invocation tried to update state outside the sandbox, and
`target/debug` pointed at an absent external volume. For this session, the
installed toolchain and a separate artifact directory allowed real probes:

```bash
RUSTUP_TOOLCHAIN=1.97.0 HSM_CARGO_TARGET_DIR="$PWD/target/rust-feedback" \
  python3 scripts/rust-test-feedback.py --package hsm-core --full
```

That first build took 20.087 seconds; the execution phase took 5.051 seconds
and all 20 tests passed. The execution phase includes the wrapper's polling
interval, while libtest reported 0.00 seconds of test execution. This is
evidence for a smaller package, not a benchmark of the full root library.
Use a toolchain installed on your machine; the version above is session
provenance rather than a repository-wide version requirement.

Standalone measurements from the same session:

| Module | Tests passed | Build + list + execution |
| --- | --- | --- |
| `worker_intent` | 8 | 1.290 s |
| `model_config` | 2 | 0.315 s |
| `world_guardrails` | 3 | 0.316 s |

These are focused runs, not equivalent to the reported 110-minute complete
library run. They remove root compilation from the selected module checks.
