# Runtime Baseline and Structured-Runtime Promotion Procedure

The structured-runtime promotion gate (Task 19 / bead `hsm-3c8`) requires
held-out evidence that a candidate runtime (e.g. asupersync) materially
improves on the incumbent stable-Tokio executor. That comparison is only
meaningful against a **recorded incumbent baseline** — this document defines
how the baseline is produced and how a candidate is measured against it.

## What is measured

`src/harness/runtime_baseline.rs` runs six scenarios over the primitives
Company OS worker dispatch actually uses:

| Scenario | Correctness assertion | Latency recorded |
|---|---|---|
| `cancellation_tree_propagation` | every node of a width×depth task tree observes cancellation | signal → fully-observed |
| `orphan_prevention` | aborting parents leaves zero live grandchildren (drop-guard counter) | abort → drained |
| `deadline_enforcement` | every timeout fires on a never-completing task | overshoot beyond deadline |
| `backpressure` | bounded channel under saturation delivers exactly once | producer send stall |
| `drain` | in-flight workers complete (not aborted) after shutdown signal | signal → drained |
| `child_process_cleanup` (unix) | a timed-out process **tree** is reaped via the production `run_owned_command` group-kill | supervise → reaped |

Two principles keep the suite honest:

- **Correctness is asserted; latency is recorded, never asserted.** Wall-clock
  thresholds on shared machines produce flaky gates; distributions are
  evidence for the comparison step, not pass/fail criteria.
- **Flakiness is quantified before comparison.** The whole set runs
  `repeats` times; any scenario whose verdict diverges across repeats lands in
  `divergent_scenarios`, and a non-empty list disqualifies the artifact
  (`all_passed = false`, non-zero exit).

## Producing a baseline artifact

```bash
cargo run --bin runtime_baseline -- --out claudedocs/runtime-baseline.json
# quick smoke: cargo run --bin runtime_baseline -- --fast
```

The artifact (`hsm.runtime_baseline_evidence.v4`) records target, package
version, git head, active feature flags, full config, per-scenario verdicts
with p50/p95/p99/max latency, resident-memory and growth distributions, and
the flakiness report — satisfying program invariant 5 (evidence is reusable
only when environment and identity match). V4 binds an opaque
`comparison_session_id` and a SHA-256 host fingerprint so a cross-session or
cross-host pair fails closed without persisting the raw hostname. Every
scenario also carries a stable `workload_identity`; the comparator rejects
missing or mismatched identities before reading performance metrics. Older
V1–V3 artifacts remain readable historical evidence, but cannot pass the
promotion comparator because they do not prove both same-host/session and
same-operation identity.

Resident memory is sampled only before and after each complete scenario and is
recorded as evidence, never as a pass threshold. macOS uses task resident-size
and Linux reads `/proc/self/statm`; unsupported platforms report explicit
unavailable samples rather than a fabricated zero.

The current recorded incumbent artifact lives at
`claudedocs/runtime-baseline.json` (full non-fast run, 3 repeats). Regenerate it
on the same host whenever the worker-dispatch primitives or config change.

## CI regression gate

The `runtime-baseline` job in `.github/workflows/ci-cognitive-infra.yml` runs
`cargo run --bin runtime_baseline -- --fast` on every push and PR. It gates
**only on correctness and flakiness**: the binary exits non-zero when any
scenario fails or a verdict diverges across repeats, so a worker-dispatch
regression (a cancellation tree that no longer fully propagates, an orphaned
grandchild, a deadline that stops firing, lost/duplicated backpressure
delivery, an aborted drain, or an un-reaped process tree) fails CI. Latency and
memory distributions are recorded evidence, not thresholds — no wall-clock
assertion runs in CI, because shared-runner timing is how flaky gates are born.

## Comparing a candidate runtime

1. **Same machine, same session.** Produce the incumbent baseline and the
   candidate run back-to-back on the same host with the same config; record
   both artifacts. Cross-machine comparisons are invalid.
2. **Candidate must first be correct.** Every scenario must pass with an empty
   `divergent_scenarios` on the candidate. A faster runtime that orphans
   grandchildren or misses deadlines is disqualified, not "promising".
3. **Material improvement, held out.** The candidate must improve at least one
   gate dimension (correctness under a scenario the incumbent fails, memory,
   tail latency p99, or cost) by a margin that survives repeats — and regress
   none. The margin threshold is set per-dimension in the promotion review,
   not tuned post hoc to fit a result.
4. **Paired review.** The comparison, both artifacts, and the margin
   justification go to independent security + rollback review per the hsm-3c8
   acceptance criteria. No default-runtime flag changes before that review
   approves; stable Tokio remains the default (program invariant 7).

Use one opaque session identifier for both runs. The production candidate has
a default admission capacity of eight, so both sides use `--workers 8` rather
than silently comparing different concurrency envelopes:

```bash
SESSION_ID="hsm-3c8-YYYYMMDD-opaque"
CARGO_PROFILE_DEV_DEBUG=0 cargo run --bin runtime_baseline -- \
  --runtime tokio-stable --workers 8 --comparison-session "$SESSION_ID" \
  --out runs/runtime-baseline-held-out.json
CARGO_PROFILE_DEV_DEBUG=0 cargo +nightly-2026-07-28 run --bin runtime_baseline \
  --features asupersync-runtime -- \
  --runtime asupersync-candidate --workers 8 --comparison-session "$SESSION_ID" \
  --out runs/runtime-candidate-held-out.json
cargo run --bin runtime_promotion_compare -- \
  runs/runtime-baseline-held-out.json runs/runtime-candidate-held-out.json
```

The comparator rejects missing/failed/divergent scenarios, wrong runtime
labels, missing candidate feature evidence, and mismatched target, package,
git head, config, comparison session, host fingerprint, or per-scenario
workload identity before considering latency or memory.

## Current status

The incumbent baseline suite exists and is green on stable Tokio. A removable
nightly-only candidate now exists behind `asupersync-runtime`: it implements
the `RegionRuntime` seam with a real upstream `Runtime`/`Cx`, and the
`HSM_ASUPERSYNC_RUNTIME=1` coding-worker path bridges parent cancellation into
that `Cx` and refuses region finalization until external process-group cleanup
and direct-child reap are confirmed. Company OS now persists the candidate's
bounded lifecycle-event replay in an append-only, tenant-scoped ledger with
per-event SHA-256 integrity, conflict detection, and restart readback. The
status surface reports this narrow capability as `durable_replay`; it does not
claim general `durable_regions` or executable cancellation replay. Stable Tokio
remains the default.

This is implementation evidence, not promotion evidence. The candidate now
has an executable six-scenario lane rather than relabelling the Tokio harness.
Its first repeated fast smoke exposed genuine nondeterminism in upstream
LabRuntime cancellation cleanup: identical runs sometimes hit the 100,000-step
limit with one `CancelRequested` descendant still live, so the artifact records
`all_passed=false` and a divergent cancellation/orphan scenario. Five direct
repeat artifacts produced three valid and two invalid results. That blocks a
full held-out promotion run until the cancellation flakiness is repaired; it
is not averaged away. Independent security/rollback approval remains
mandatory even after a clean comparison. Do not infer promotion from feature
compilation, unit tests, or the runtime status surface.

The harness follows the upstream cancellation API contract by scheduling every
task returned from `RuntimeState::cancel_request` through
`LabScheduler::schedule_cancel`. A byte-identical fixed-seed minimizer showed
that asupersync 0.3.4 stranded one `CancelRequested` task in 5/100 trials,
whereas 0.3.9 completed 1,000/1,000 trials with zero live tasks. The candidate
therefore pins 0.3.9 and the 2026-07-28 nightly needed by its dependency graph.

That dependency correction restored simulator correctness; it did **not**
produce valid promotion evidence. The earlier candidate cancellation-tree and
orphan-prevention lanes measured `LabRuntime` while the incumbent measured
production Tokio, so their wall-clock results were non-equivalent and are now
rejected by the v4 workload-identity contract. Both lanes now run the same
external task-tree operations and measure the production lifecycle supervisor
around that work. A fresh same-host/session comparison is required; stable
Tokio remains the default pending a regression-free material win and independent
security/rollback approval.
