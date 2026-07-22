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

```
cargo run --bin runtime_baseline -- --out claudedocs/runtime-baseline.json
# quick smoke: cargo run --bin runtime_baseline -- --fast
```

The artifact (`hsm.runtime_baseline_evidence.v2`) records target, package
version, git head, active feature flags, full config, per-scenario verdicts
with p50/p95/p99/max latency, resident-memory and growth distributions, and
the flakiness report — satisfying program invariant 5 (evidence is reusable
only when environment and identity match). Current artifacts use
`hsm.runtime_baseline_evidence.v2`; readers accept older v1 artifacts that
pre-date the additive `scenario_memory` field.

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

## Current status

The incumbent baseline suite exists and is green on stable Tokio. No candidate
adapter exists yet: `asupersync_region.rs` remains a capability probe, and the
`asupersync-runtime` feature only links the crate. Building the candidate
adapter is gated on this baseline being recorded — not the other way around.
