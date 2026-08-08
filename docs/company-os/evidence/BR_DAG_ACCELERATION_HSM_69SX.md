# Raw `br` dependency DAG acceleration — hsm-69sx

Date: 2026-08-08

Status: upstream patch committed and verified; installed user binary not replaced.

## Scope and discovery

The installed binary was `br 0.2.16` at commit
`2498339168b8e88d641e8ae1664843fc69740012`. The implementation review used
upstream `beads_rust` v0.2.22 from
`https://github.com/Dicklesworthstone/beads_rust`.

The original gap statement was partly stale. Raw `br` already contains:

- a persistent SQLite `blocked_issues_cache`;
- affected-component cache refresh after dependency/status mutations;
- warm/cold and synthetic storage benchmarks;
- SCC condensation and Kahn-style topological processing in graph paths.

The measured correctness and latency defect was cycle reachability. The old
implementation queried SQLite once per expanded node and stopped after 500
levels, so a sufficiently deep blocking cycle could be accepted silently.

## Implemented change

Upstream commit: `8fa2ad59` (`perf(deps): harden and accelerate DAG traversal`)

Patch artifact:
`0001-perf-deps-harden-and-accelerate-DAG-traversal.patch.gz`

Patch SHA-256:
`0aee55b93256290d4b5ce27fef65735472e6282ef97ce531ba0ae9bed2ddb7f2`

The patch:

- removes the unsafe 500-level traversal cap;
- retains cheap per-node SQL probes for local paths;
- after 64 expanded nodes, loads the relevant dependency graph once and
  completes reachability in memory;
- preserves blocking-only, all-edge, and reversed parent-child semantics;
- rejects a >500-edge back-edge without mutating the dependency ledger;
- adds exact 250/2,000/10,000-node readiness, blocked, and positive/negative
  cycle benchmarks;
- updates stale cycle-report tests to use genuine imported blocking cycles,
  matching the documented GitHub #391 blocking-only report contract;
- canonicalizes existing external workspace paths before routed lock/open so
  macOS `/var` aliases do not make `br ready` silently skip external JSONL
  refresh under database-family authority.

## Benchmark evidence

Criterion mean latency:

| Operation | 250 nodes | 2,000 nodes | 10,000 nodes |
|---|---:|---:|---:|
| Positive cycle check, baseline | ~448 ms | ~828 ms | ~1.901 s |
| Positive cycle check, adaptive | 65.50 ms | 110.44 ms | 257.50 ms |
| Improvement | ~85.4% | ~86.7% | ~86.5% |
| Negative cycle check, adaptive | 1.06 ms | 2.60 ms | 4.79 ms |
| Ready query | 4.43 ms | 19.43 ms | 93.88 ms |
| Blocked query | 4.07 ms | 14.21 ms | 60.19 ms |

The measurements do not justify a persisted all-pairs bitset closure. Readiness
is already durably cached, and the cycle bottleneck was repeated SQLite probes.
A persisted closure would add O(V²) storage plus deletion/invalidation
complexity. No new reusable topological subsystem was added because current
graph paths already perform linear SCC/Kahn processing.

## Verification

- TDD RED: the >500-edge regression failed against the capped traversal.
- TDD GREEN: the focused deep-cycle and adaptive edge-semantics regressions
  passed.
- `storage_deps`: 198 passed, 0 failed.
- Nine dependency/readiness/cache/e2e targets: 1,208 passed, 0 failed.
- `cargo fmt --check`: passed.
- `git diff --check`: passed.
- The compressed format-patch passed `git apply --check --reverse` against the
  committed upstream tree, confirming that it represents the landed diff.
- `cargo check --all-targets`: passed. It emitted three existing dead-code
  warnings in `e2e_sync_status_health.rs` and `e2e_doctor_chokepoint.rs`.
- `cargo clippy --all-targets -- -D warnings`: failed on the upstream baseline
  with 85 library / 98 test-target errors across sync, doctor, VCS, config,
  and existing tests. No reported error was introduced by the cycle traversal,
  benchmark, or repaired fixtures.
- UBS was unavailable on this machine.
- A committed release build with `--locked` failed while writing an
  `asupersync` rmeta: `No space left on device (os error 28)`. The data volume
  had 264 MiB free.
- The already-built patched debug binary passed an isolated CLI smoke: a
  blocking edge was accepted, its reverse was rejected with exit 5, `ready`
  returned the blocker, and `dep cycles` remained empty. The first smoke
  attempt exited 2 because it tried the unsupported `create --id` flag; the
  corrected smoke passed.
- HSM ranking consistency returned `ok: true`, 14 memoized upstream
  evaluations, and zero dependency cycles.
- The `bv` drift gate passed with zero critical findings, one warning, and
  three informational findings.
- `agent-red-squigglies` exited 0 with one unrelated onboarding/public-front-
  door browser-smoke warning.
- `shared-tree-doctor --attribute` exited 0 with no fatal findings and two
  unrelated warnings: an untracked worker-dispatch migration and a workflow
  not yet present on the default branch.

## Integration boundary

The install attempt was rejected by the safety reviewer because replacing the
user-facing executable was not explicitly authorized after the release-build
failure. `/Users/cno/.local/bin/br` therefore remains `br 0.2.16`; no backup or
overwrite occurred.

To reproduce upstream source integration:

```bash
gzip -dc /path/to/0001-perf-deps-harden-and-accelerate-DAG-traversal.patch.gz | git am
RUSTC_WRAPPER= cargo +nightly-2026-07-28 test --test storage_deps
RUSTC_WRAPPER= cargo +nightly-2026-07-28 build --release --locked
```

Installing a rebuilt binary remains an explicit operator action after disk
space is available, or an explicit approval to install the verified debug
binary while preserving the current executable as
`br.pre-hsm-69sx-20260808`.
