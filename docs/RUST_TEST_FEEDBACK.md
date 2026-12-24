# Rust test feedback

## Prefer ra-jit for the focused edit loop

For repeated edit → compile → run/test iterations in a small owning workspace
crate, use the explicit ra-jit path through the existing resource wrapper:

```bash
HSM_CARGO_ENGINE=ra-jit bash scripts/cargo-reliable.sh test -p hsm-core --lib
HSM_CARGO_ENGINE=ra-jit bash scripts/cargo-reliable.sh build -p hsm-core
# For a package with a binary:
# HSM_CARGO_ENGINE=ra-jit bash scripts/cargo-reliable.sh run -p <owning-crate> -- <args>
```

Install ra-jit's companion binaries together on `PATH`. The currently documented
toolchain is Rust 1.99.0 with `rust-src`; use an installed matching toolchain, for
example `RUSTUP_TOOLCHAIN=stable` only when `rustc +stable --version` reports 1.99.0.
See the [upstream setup and compatibility guide](https://github.com/indexable-inc/ra-jit/blob/main/docs/cargo.md).
The wrapper does not install tools or change global Cargo configuration.

This mode requires exactly one named package under `crates/`. It enables
incremental compilation with one compiler job, optimization/debug info off, and
uses `target/ra-jit-dev` by default. `HSM_CARGO_TARGET_DIR` can select a different
artifact volume; reuse it across iterations. The machine-wide build queue,
free-disk floor/watchdog, linker compatibility wrapper, and zero-test rejection
remain active. The dev watchdog polls every 0.1 s instead of the batch path's
5 s, so wrapper overhead is still included in elapsed command time.
It requests a 2 GiB daemon-worker eviction budget (`RA_JIT_MEMORY_MAX` overrides
it). This is a startup setting for a new daemon, not a hard process RSS cap;
check an existing daemon's budget with `ra-jit status`. Workers persist after
the foreground queue slot and watchdog end. Use `ra-jit stop` when finished
with the session and account for their memory alongside other builds.

The first invocation builds through Cargo and loads the daemon in the background.
Wait for readiness with `ra-jit status`; repeat the same command and look for
`[ra-jit]` in its completion line. A Cargo fallback is valid compilation, but
does not establish a JIT speedup. A library-only `build` may not exercise an
executable: prefer actual tests or a runnable binary/example when validating it.
Keep the checkout, target directory, feature flags and profile stable so the
daemon can reuse its work.

### How it helped — the dev loop

The supplied results match the isolated Hearth OptChat executable benchmark:

| Scenario                                    |  ra-jit | Plain Cargo |               Speedup |
| ------------------------------------------- | ------: | ----------: | --------------------: |
| Warm rebuild (unchanged)                    | ~0.02 s |     ~1.41 s |                  ~70× |
| Edited crate rebuild                        | ~0.08 s |     ~0.64 s |                   ~8× |
| One-time daemon warm-up (supplied estimate) |   ~40 s |           — | Paid once per session |

The win is the inner loop a developer repeats dozens of times a day. Reducing
one iteration from 1.4 s to 0.02 s removes a noticeable pause, and it compounds.
The warm-up estimate is separate from the measured warm rebuilds; it varies by
workspace and is paid again when the daemon restarts or its build state reloads.
These figures measure executable rebuilds, not this repository's test suite or
this wrapper's end-to-end time. In the same benchmark, OptChat test commands were
6.50 s versus Cargo's 5.26 s unchanged, and 8.52 s versus 14.92 s after edits.
See the [full benchmark, resource costs and provenance](../claudedocs/2026-10-24-hearth-ra-jit-benchmark-01a16f58/README.md).

### Verification still uses ordinary rustc

The October 20 nightly also produced a reproducible Hearth runtime executable
crash after a successful warm build. That result applies to the recorded asset;
the installed `0.1.0` version is different and has not thereby been proven free
of that failure. Validate changed behavior by executing it, and verify the
owning package with ordinary rustc before treating JIT results as completion
evidence. Explicitly bypass a globally enabled workspace wrapper:

```bash
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
  bash scripts/cargo-reliable.sh test -p hsm-core --lib
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= \
  bash scripts/cargo-reliable.sh check -p hsm-core
```

Omit `HSM_CARGO_ENGINE=ra-jit` for these commands (or set it to `cargo` if exported
in your shell). Root harnesses and batch verification keep their existing
nonincremental policy. Stop using a compiler build for a workload if its warm
binary differs from Cargo's behavior; retain a reproduction.

### Local smoke evidence (2026-10-25)

Rust 1.99.0, installed ra-jit
`0.1.0-5faf3179-48a86a8-18e1af503dfec190`, package `hsm-core`, dedicated temporary
target/daemon paths, and a 2 GiB worker budget:

- `test --locked --offline -p hsm-core --lib` passed all 20 tests through the
  warm JIT. The steady unchanged invocation reported `[ra-jit]` and 0.07 s for
  its build, with 0.01 s reported by libtest. The first JIT invocation took
  14.95 s; these single samples are smoke evidence, not a paired benchmark.
- Ordinary rustc with workspace wrappers explicitly bypassed passed the same
  20 tests using a separate target. No root suite or edited-source speed
  comparison was run.
- The initial offline attempt failed because `itoa v1.0.17` was uncached;
  downloading the focused dependencies allowed compilation. Cargo builds
  emitted a nonfatal `rust-objcopy` SIGABRT warning because the installed
  toolchain could not locate `libLLVM.dylib`; the tests still ran and passed.
- Wrapper shell tests passed, including JIT routing, incremental test mode,
  package scope, disk refusal, nonzero exit propagation and empty-selection
  rejection. The new routing assertion failed against the original wrapper
  in a temporary copy, establishing the regression proof.

## Existing focused feedback runner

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
remain in force. The focused ra-jit mode above is the explicit incremental
exception, with separate default artifacts; increasing batch jobs or enabling
incremental state for the root harness still requires resource measurements.
No full-suite speedup is claimed until a complete timed run proves it.

## Database tests

Each `#[sqlx::test]` creates a database and replays every migration into it. On
a throwaway PostgreSQL server, run this once before the tests:

```bash
DATABASE_URL=postgres://... bash scripts/test-database-template.sh
```

New test databases then start with the migrations applied. On an 8-core E2B
machine on 2026-12-24 the full `--lib` run went from 1,527 s to 243 s with the
same results. The script refuses a server on which any database holds tables.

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

| Module             | Tests passed | Build + list + execution |
| ------------------ | ------------ | ------------------------ |
| `worker_intent`    | 8            | 1.290 s                  |
| `model_config`     | 2            | 0.315 s                  |
| `world_guardrails` | 3            | 0.316 s                  |

These are focused runs, not equivalent to the reported 110-minute complete
library run. They remove root compilation from the selected module checks.
