# Runtime promotion comparator: methodology defects

**Status: proposal for review. Nothing in this document has been applied to the
comparator.** Changing the gate's scenario set or thresholds is a governance
decision under program invariant 7; this is the evidence and a recommendation,
not an edit.

**Scope:** `src/bin/runtime_promotion_compare.rs` and the latency/memory
assertions it makes over `hsm.runtime_baseline_evidence.v3` artifacts.
Correctness gating, divergence gating, and same-host/same-session binding are
**not** in scope and should not change.

**Date:** 2026-08-06 · **Bead context:** hsm-3c8

---

## Summary

The comparator currently blocks candidate promotion on seven metric
regressions. On inspection, none of them is evidence about the candidate
runtime's cost:

| Blocking reason | What it actually is |
|---|---|
| cancellation_tree_propagation 1425% worse | measures the `LabRuntime` **simulator**, not a runtime |
| orphan_prevention 1254% worse | measures the simulator |
| drain 483% worse | was the adapter's own 2ms sleep; fixed in `e545cda`, now 3.3x faster |
| deadline_enforcement 166% worse | adapter-mediated; deadline monitor is a `std::thread` `recv_timeout` |
| backpressure 6% worse | inside session-to-session noise (see §3) |
| child_process_cleanup 14% worse | dominated by real process spawn/reap |
| peak resident memory 186% worse | fixed binary/link footprint, not runtime growth |

Three distinct defects produce this. Each needs a different fix.

---

## 1. Two scenarios measure the simulator, and cannot be ported

`cancellation_tree_propagation` and `orphan_prevention` exercise region-tree
cancellation. In asupersync 0.3.9 that is **only reachable through the lab
surface**:

- `Cx::cancel_with` takes `self.inner.write()`, sets that one context's
  `cancel_requested`, and wakes *that context's* cancel waker. It is
  self-cancellation of a single task's context.
- Region-wide cancellation is `RuntimeState::cancel_request`.
- `RuntimeState` is a public field on `LabRuntime`. The production `Runtime`
  has no accessor for it.

**Verified 2026-08-06:** both lanes were ported to nested `cx.spawn` task trees
on a real `Runtime`, each node parked on a cx-aware `recv(&cx)` (which returns
`RecvError::Cancelled` when woken by cancellation). After `cx.cancel_with` on
the root, **0 of 12** nodes observed cancellation within ten seconds. The port
was reverted and the constraint documented in `src/harness/runtime_candidate.rs`.

Comparing the deterministic simulator — trace recording, oracle checks,
obligation tracking, step-by-step dispatch — against production Tokio
wall-clock is a category error. It cannot be measured away.

**Proposal.** Partition the scenario set explicitly in the artifact schema:

- `latency_comparable`: deadline_enforcement, backpressure, drain,
  child_process_cleanup
- `correctness_only`: cancellation_tree_propagation, orphan_prevention

The comparator keeps asserting correctness and divergence on **all six**, and
asserts latency only on the `latency_comparable` set. The artifact should record
which runtime surface each scenario measured, so this is data rather than a
hard-coded list that silently rots.

**Risk to weigh in review:** this removes latency gating from the two scenarios
that most directly express structured concurrency. The mitigation is that their
correctness assertions — every node observes cancellation, zero live
grandchildren — remain fully gated, and those are the properties the gate
actually cares about. But it is a real reduction in what the gate blocks on,
and that is the reviewer's call, not mine.

---

## 2. One regression was the adapter's own polling — fixed

`AsupersyncWorkerRegion`'s region task polled `cleanup_rx.try_recv()` in a
`yield_now()` loop, and `drain()` slept `DRAIN_POLL = 2ms` between quiescence
checks. The observed 3.28ms p99 was roughly two sleep quanta.

Fixed in `e545cda`: the task parks on a `tokio::sync::oneshot`, the cancellation
source is announced by the canceller, and `DRAIN_POLL` is 25µs.

| | candidate drain p99 | ratio vs baseline |
|---|---|---|
| before | 3,283,541 ns | 115.7x |
| after | 1,001,750 ns | 5.8x |

No comparator change needed. Recorded here because the same class of defect —
**the harness measuring itself** — is what produced the largest single
"regression" in the blocking list, and is worth checking for in any new lane.

---

## 3. The latency assertions are not reproducible

`tokio-stable` compared against **itself**, same host, same binary, two
sessions:

| scenario | session A p99 | session B p99 | B/A |
|---|---|---|---|
| cancellation_tree_propagation | 562,000 | 10,662,041 | **19.0x** |
| orphan_prevention | 34,833 | 225,375 | **6.5x** |
| drain | 28,375 | 171,875 | **6.1x** |
| deadline_enforcement | 3,811,250 | 3,789,625 | 1.0x |
| backpressure | 19,625 | 16,416 | 0.8x |
| child_process_cleanup | 203,937,333 | 205,003,083 | 1.0x |

Artifacts: `runs/runtime-baseline-held-out-039.json` and
`runs/rerun-20260806-baseline.json`.

**The unchanged incumbent "regresses" by up to 1900% against itself.** Fed two
baseline runs, the comparator would refuse to promote Tokio to Tokio.

The split is clean: the three stable rows have large absolute values; the three
volatile rows are all sub-millisecond, where p99 measures scheduler jitter and
machine noise rather than runtime cost.

`docs/RUNTIME_BASELINE_AND_PROMOTION.md` already states the principle —
*"Correctness is asserted; latency is recorded, never asserted. Wall-clock
thresholds on shared machines produce flaky gates."* The scenario suite honors
it. The comparator does not.

**Proposal — pick one, in order of preference:**

1. **Noise floor from paired baselines.** Require two baseline runs per session.
   A candidate delta counts as a regression only if it exceeds the
   baseline-vs-baseline delta on the same scenario in the same session. Costs one
   extra baseline run; makes the gate self-calibrating.
2. **Absolute floor.** Do not assert on scenarios whose baseline p99 is below a
   threshold (1ms is where the split falls cleanly here). Cheap, but the constant
   is arbitrary and will drift with hardware.
3. **Report-only latency.** Latency becomes recorded evidence for human review;
   the comparator gates on correctness, divergence, and memory only. Simplest
   and most consistent with the stated principle, but removes automated latency
   gating entirely.

---

## 4. Peak resident memory compares two differently-sized binaries

Recorded: 8,454,144 B baseline vs 24,166,400 B candidate — 186% worse.

The candidate binary links all of asupersync. That is a fixed image cost paid at
load, not memory the runtime allocates while working. The per-scenario **growth**
samples, which the artifact already records, favour the candidate:

| | baseline growth | candidate growth |
|---|---|---|
| cancellation_tree_propagation p99 | 966,656 B | 851,968 B |

**Proposal.** Gate on `p99_growth_bytes` / `max_growth_bytes` rather than
`p99_resident_bytes`, or compare against a baseline binary built with the same
feature set so the image cost cancels. Keep recording peak resident as evidence.

---

## What should not change

- Correctness assertions on all six scenarios.
- `divergent_scenarios` disqualification.
- Same-host, same-session, same-git-head, same-config binding.
- The requirement for independent security + rollback review before any
  default-runtime flag change.

## What this proposal does not establish

It does **not** show the candidate is faster or cheaper, and nothing here is an
argument for promotion. It shows the current comparison cannot support a verdict
in either direction. A meaningful comparison still needs, at minimum: the
scenario partition from §1, a noise treatment from §3, and the memory metric
from §4 — after which the gate would be measuring four scenarios, one of which
(`backpressure`) is the only clean production-runtime-to-production-runtime
measurement in the suite.
