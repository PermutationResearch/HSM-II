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

## Installed integration

The operator explicitly approved installing the already-verified debug binary.
The previous executable was preserved before replacement:

- installed: `/Users/cno/.local/bin/br`, `br 0.2.22`, SHA-256
  `1def16cd011c30df40a1e0db3ddaf6a9d56aa7c6a4e641ce32ae2e88a9d48648`;
- backup: `/Users/cno/.local/bin/br.pre-hsm-69sx-20260808`, `br 0.2.16`,
  SHA-256
  `970c99824c384d6b6f12f9b35c4153ce189ce747b624875927eb7049404d1310`.

The installed binary passed an isolated end-to-end dependency smoke. It
accepted a blocking edge, rejected the reverse edge with exit 5, returned only
the open blocker from `ready`, and reported zero dependency cycles. Two harness
corrections were required and are not product failures: explicit initialization
against a nonexistent `--db` is intentionally refused by the database-family
authority check, and `dep cycles --json` now returns a structured zero-count
object instead of a bare array.

The repository database was schema 13, so ordinary `br 0.2.22` commands
correctly refused to auto-migrate it. After explicit operator approval, the
reviewed `doctor migrate-schema` plan was applied from schema 13 to 17. Run
`20260808T195425.818712Z-52825-0` attested successfully with `integrity_check:
ok`, rebuilt 236 content hashes, created gate-result history, and completed
post-migration maintenance. The generated recovery command is:

```bash
br doctor migrate-schema undo 20260808T195425.818712Z-52825-0
```

After migration, live ranking consistency passed with 235 issues, 14 memoized
upstream evaluations, and zero dependency cycles. Direct `bv -check-drift
-robot-drift` returned its documented warning exit 2 with zero critical, one
warning, and three informational findings, which is a passing drift verdict by
the repository rule.

The old `beads-verification-gates.mjs` recording step did not record a fresh
`bv_drift` result. Schema 17 deliberately preserves the repository's 509
pre-v15 ad-hoc gate results as audit-visible legacy results, while new `br gate
report` writes must name a gate required by a configured
`.beads/policy.yaml` transition. This repository has no such workflow policy,
so `br` refused the old wrapper's unscoped report rather than manufacturing a
transition authorization. The previously recorded passing drift result remains
visible under `legacy_results`; the current direct drift output above is the
fresh verification evidence. Migrating the repository's ad-hoc evidence model
to policy-scoped transition gates is separate governance work, not part of the
dependency DAG acceleration.

To reproduce upstream source integration:

```bash
gzip -dc /path/to/0001-perf-deps-harden-and-accelerate-DAG-traversal.patch.gz | git am
RUSTC_WRAPPER= cargo +nightly-2026-07-28 test --test storage_deps
RUSTC_WRAPPER= cargo +nightly-2026-07-28 build --release --locked
```

For a production-sized executable, free sufficient disk space and rebuild the
same committed upstream source with `--release --locked`; the installed debug
binary is functionally verified but intentionally larger and unoptimized.
